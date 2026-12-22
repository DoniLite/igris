//! The memory index: SQLite FTS5 over session records and documents. It is
//! derived data, rebuilt from its sources, never synchronized.

use rusqlite::{Connection, params, params_from_iter};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;
use std::time::Duration;

const SCHEMA_VERSION: i64 = 1;

/// One indexed source file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub path: String,
    pub kind: &'static str,
    pub scope: String,
    pub project: Option<String>,
    pub title: String,
    pub body: String,
    pub updated: String,
    pub stamp: Stamp,
}

/// What tells a changed file from an unchanged one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Stamp {
    pub modified: i64,
    pub size: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Hit {
    pub title: String,
    pub path: String,
    pub kind: String,
    pub scope: String,
    pub project: Option<String>,
    pub updated: String,
    pub snippet: String,
}

pub struct Index {
    connection: Connection,
}

impl Index {
    /// Opens the index at `path`, creating it when missing. A file from
    /// another schema version is rebuilt: it holds only derived data.
    pub fn open(path: &Path) -> Result<Self, String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
        }
        let connection = Connection::open(path).map_err(|error| failure(path, error))?;
        connection
            .busy_timeout(Duration::from_secs(5))
            .map_err(|error| failure(path, error))?;
        let version: i64 = connection
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .map_err(|error| failure(path, error))?;
        if version != SCHEMA_VERSION {
            connection
                .execute_batch(&format!(
                    "DROP TABLE IF EXISTS entries;
                     DROP TABLE IF EXISTS entries_text;
                     CREATE TABLE entries (
                         id INTEGER PRIMARY KEY,
                         path TEXT NOT NULL UNIQUE,
                         kind TEXT NOT NULL,
                         scope TEXT NOT NULL,
                         project TEXT,
                         title TEXT NOT NULL,
                         updated TEXT NOT NULL,
                         modified INTEGER NOT NULL,
                         size INTEGER NOT NULL
                     );
                     CREATE VIRTUAL TABLE entries_text USING fts5(
                         title, body, tokenize = 'unicode61 remove_diacritics 2'
                     );
                     PRAGMA user_version = {SCHEMA_VERSION};"
                ))
                .map_err(|error| failure(path, error))?;
        }
        Ok(Index { connection })
    }

    /// The stamp of every indexed file, by path.
    pub fn stamps(&self) -> Result<HashMap<String, Stamp>, String> {
        let mut statement = self
            .connection
            .prepare("SELECT path, modified, size FROM entries")
            .map_err(sql)?;
        let rows = statement
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    Stamp {
                        modified: row.get(1)?,
                        size: row.get(2)?,
                    },
                ))
            })
            .map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }

    /// Adds or replaces `upserts` and drops `removals`, in one transaction.
    pub fn apply(&mut self, upserts: &[Entry], removals: &[String]) -> Result<(), String> {
        let transaction = self.connection.transaction().map_err(sql)?;
        for path in removals {
            transaction
                .execute(
                    "DELETE FROM entries_text WHERE rowid = (SELECT id FROM entries WHERE path = ?1)",
                    [path],
                )
                .map_err(sql)?;
            transaction
                .execute("DELETE FROM entries WHERE path = ?1", [path])
                .map_err(sql)?;
        }
        for entry in upserts {
            transaction
                .execute(
                    "INSERT INTO entries (path, kind, scope, project, title, updated, modified, size)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
                     ON CONFLICT(path) DO UPDATE SET kind = ?2, scope = ?3, project = ?4,
                         title = ?5, updated = ?6, modified = ?7, size = ?8",
                    params![
                        entry.path,
                        entry.kind,
                        entry.scope,
                        entry.project,
                        entry.title,
                        entry.updated,
                        entry.stamp.modified,
                        entry.stamp.size
                    ],
                )
                .map_err(sql)?;
            let id: i64 = transaction
                .query_row(
                    "SELECT id FROM entries WHERE path = ?1",
                    [&entry.path],
                    |row| row.get(0),
                )
                .map_err(sql)?;
            transaction
                .execute("DELETE FROM entries_text WHERE rowid = ?1", [id])
                .map_err(sql)?;
            transaction
                .execute(
                    "INSERT INTO entries_text (rowid, title, body) VALUES (?1, ?2, ?3)",
                    params![id, entry.title, entry.body],
                )
                .map_err(sql)?;
        }
        transaction.commit().map_err(sql)
    }

    /// Best matches for every word of `query`, from the given scopes only
    /// (all scopes when `None`).
    pub fn search(
        &self,
        query: &str,
        scopes: Option<&[String]>,
        limit: usize,
    ) -> Result<Vec<Hit>, String> {
        let Some(expression) = match_expression(query) else {
            return Ok(Vec::new());
        };
        let mut values = vec![expression];
        let mut filter = String::new();
        if let Some(scopes) = scopes {
            if scopes.is_empty() {
                return Ok(Vec::new());
            }
            let marks = vec!["?"; scopes.len()].join(", ");
            filter = format!(" AND e.scope IN ({marks})");
            values.extend(scopes.iter().cloned());
        }
        let sql_text = format!(
            "SELECT e.title, e.path, e.kind, e.scope, e.project, e.updated,
                    snippet(entries_text, 1, '[', ']', '...', 16)
             FROM entries_text JOIN entries e ON e.id = entries_text.rowid
             WHERE entries_text MATCH ?{filter}
             ORDER BY bm25(entries_text, 5.0, 1.0)
             LIMIT {limit}"
        );
        let mut statement = self.connection.prepare(&sql_text).map_err(sql)?;
        let rows = statement
            .query_map(params_from_iter(values.iter()), |row| {
                Ok(Hit {
                    title: row.get(0)?,
                    path: row.get(1)?,
                    kind: row.get(2)?,
                    scope: row.get(3)?,
                    project: row.get(4)?,
                    updated: row.get(5)?,
                    snippet: row.get(6)?,
                })
            })
            .map_err(sql)?;
        rows.collect::<Result<_, _>>().map_err(sql)
    }
}

/// Every word quoted, so no input is read as FTS5 syntax; each also
/// matches as a prefix.
fn match_expression(query: &str) -> Option<String> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(|term| format!("\"{}\"*", term.replace('"', "\"\"")))
        .collect();
    (!terms.is_empty()).then(|| terms.join(" "))
}

fn failure(path: &Path, error: rusqlite::Error) -> String {
    format!("memory index {}: {error}", path.display())
}

fn sql(error: rusqlite::Error) -> String {
    format!("memory index: {error}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, scope: &str, title: &str, body: &str) -> Entry {
        Entry {
            path: path.to_owned(),
            kind: "doc",
            scope: scope.to_owned(),
            project: None,
            title: title.to_owned(),
            body: body.to_owned(),
            updated: "2026-12-22T00:00:00Z".to_owned(),
            stamp: Stamp {
                modified: 1,
                size: body.len() as i64,
            },
        }
    }

    fn index(name: &str) -> (Index, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("igris-index-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        (Index::open(&dir.join("memory.sqlite")).expect("open"), dir)
    }

    #[test]
    fn entries_are_found_by_word_and_prefix_within_scopes() {
        let (mut index, dir) = index("search");
        index
            .apply(
                &[
                    entry(
                        "a/README.md",
                        "Gurren",
                        "Daemon decision",
                        "We serve HTTP on loopback only.",
                    ),
                    entry(
                        "b/README.md",
                        "OBAAS",
                        "Other org",
                        "Loopback secrets of another client.",
                    ),
                ],
                &[],
            )
            .expect("apply");
        let all = index.search("loopback", None, 10).expect("search");
        assert_eq!(all.len(), 2);
        let gurren = index
            .search(
                "loop",
                Some(&["Gurren".to_owned(), "shared".to_owned()]),
                10,
            )
            .expect("search");
        assert_eq!(gurren.len(), 1);
        assert_eq!(gurren[0].path, "a/README.md");
        assert!(
            gurren[0].snippet.contains("[loopback]"),
            "{}",
            gurren[0].snippet
        );
        assert!(index.search("\"(", None, 10).expect("quoted").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn replacing_and_removing_keep_one_row_per_path() {
        let (mut index, dir) = index("replace");
        index
            .apply(&[entry("a/README.md", "Gurren", "Old", "first text")], &[])
            .expect("add");
        index
            .apply(&[entry("a/README.md", "Gurren", "New", "second text")], &[])
            .expect("replace");
        assert!(index.search("first", None, 10).expect("search").is_empty());
        assert_eq!(
            index.search("second", None, 10).expect("search")[0].title,
            "New"
        );
        assert_eq!(index.stamps().expect("stamps").len(), 1);
        index
            .apply(&[], &["a/README.md".to_owned()])
            .expect("remove");
        assert!(index.stamps().expect("stamps").is_empty());
        assert!(index.search("second", None, 10).expect("search").is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}
