//! The memory index over session records and declared document folders:
//! incremental reindexing and scoped search.

use crate::adapters::clock;
pub use crate::adapters::memory_index::Hit;
use crate::adapters::memory_index::{Entry, Index, Stamp};
use crate::adapters::session_store;
use crate::application::session::memory_root;
use crate::domain::registry::Registry;
use crate::domain::session::{SessionRecord, looks_like_secret};
use serde::Serialize;
use std::collections::HashSet;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Files a document folder is read by, after the documentation convention.
pub const DOC_FILES: &[&str] = &["README.md", "CONTENT.md", "DECISION.md", "INDEX.md"];
/// Text indexed per document; the rest of a larger file is left out.
const TEXT_LIMIT: u64 = 1024 * 1024;
pub const DEFAULT_LIMIT: usize = 10;
pub const MAX_LIMIT: usize = 50;

/// `index/memory.sqlite` next to the registry.
pub fn index_path(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .map(|config| config.join("index"))
        .unwrap_or_else(|| PathBuf::from("index"))
        .join("memory.sqlite")
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Summary {
    pub added: usize,
    pub updated: usize,
    pub removed: usize,
    pub unchanged: usize,
    /// Files left out, with why.
    pub skipped: Vec<String>,
    pub cancelled: bool,
}

/// A source file found on disk, not read yet.
struct Source {
    path: PathBuf,
    key: String,
    stamp: Stamp,
    origin: Origin,
}

enum Origin {
    Session {
        organization: String,
        project: String,
        id: String,
        root: PathBuf,
    },
    Doc {
        scope: String,
    },
}

/// Brings the index up to date: reads only files whose modification time
/// or size changed, and drops files that are gone. Stops early, keeping
/// what is done, when `cancelled` turns true.
pub fn reindex(
    registry: &Registry,
    registry_path: &Path,
    cancelled: &dyn Fn() -> bool,
    log: &mut dyn FnMut(&str),
) -> Result<Summary, String> {
    let mut index = Index::open(&index_path(registry_path))?;
    let known = index.stamps()?;
    let mut summary = Summary::default();
    let sources = sources(registry, registry_path, &mut summary.skipped);
    log(&format!("{} source file(s) found", sources.len()));
    let mut seen = HashSet::new();
    let mut upserts = Vec::new();
    for source in sources {
        if cancelled() {
            summary.cancelled = true;
            log("cancelled");
            break;
        }
        seen.insert(source.key.clone());
        let previous = known.get(&source.key);
        if previous == Some(&source.stamp) {
            summary.unchanged += 1;
            continue;
        }
        match read(&source) {
            Ok(entry) => {
                if previous.is_some() {
                    summary.updated += 1;
                } else {
                    summary.added += 1;
                }
                log(&format!("indexed {}", source.key));
                upserts.push(entry);
            }
            Err(reason) => {
                seen.remove(&source.key);
                log(&format!("skipped {}: {reason}", source.key));
                summary.skipped.push(format!("{}: {reason}", source.key));
            }
        }
    }
    let removals: Vec<String> = if summary.cancelled {
        Vec::new()
    } else {
        known
            .keys()
            .filter(|key| !seen.contains(*key))
            .cloned()
            .collect()
    };
    summary.removed = removals.len();
    index.apply(&upserts, &removals)?;
    log(&format!(
        "{} added, {} updated, {} removed, {} unchanged",
        summary.added, summary.updated, summary.removed, summary.unchanged
    ));
    Ok(summary)
}

/// Refreshes the index, then returns the best hits for `query` from
/// `scopes` (every scope when `None`), at most `limit` of them.
pub fn search(
    registry: &Registry,
    registry_path: &Path,
    query: &str,
    scopes: Option<&[String]>,
    limit: usize,
) -> Result<Vec<Hit>, String> {
    reindex(registry, registry_path, &|| false, &mut |_| {})?;
    let index = Index::open(&index_path(registry_path))?;
    index.search(query, scopes, limit.clamp(1, MAX_LIMIT))
}

fn sources(registry: &Registry, registry_path: &Path, skipped: &mut Vec<String>) -> Vec<Source> {
    let root = memory_root(registry, registry_path);
    let sessions =
        session_folders(&root)
            .into_iter()
            .filter_map(|(organization, project, id, folder)| {
                let origin = Origin::Session {
                    organization,
                    project,
                    id,
                    root: root.clone(),
                };
                source(&folder.join("README.md"), origin)
            });
    let mut documents = Vec::new();
    for docs in registry.memory.iter().flat_map(|memory| &memory.docs) {
        let mut files = Vec::new();
        walk(Path::new(&docs.path), &mut files, skipped);
        documents.extend(files.iter().filter_map(|file| {
            source(
                file,
                Origin::Doc {
                    scope: docs.scope.clone(),
                },
            )
        }));
    }
    // A file reachable twice (a document folder holding the memory root)
    // is indexed once, as a session record when it is one.
    let mut keys = HashSet::new();
    sessions
        .chain(documents)
        .filter(|source| keys.insert(source.key.clone()))
        .collect()
}

/// `<root>/sessions/<organization>/<project>/<id>/`, without following links.
fn session_folders(root: &Path) -> Vec<(String, String, String, PathBuf)> {
    let mut folders = Vec::new();
    for (organization, organization_dir) in subfolders(&root.join("sessions")) {
        for (project, project_dir) in subfolders(&organization_dir) {
            for (id, folder) in subfolders(&project_dir) {
                folders.push((organization.clone(), project.clone(), id, folder));
            }
        }
    }
    folders
}

fn subfolders(dir: &Path) -> Vec<(String, PathBuf)> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut folders: Vec<(String, PathBuf)> = entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            (!name.starts_with('.')).then(|| (name, entry.path()))
        })
        .collect();
    folders.sort();
    folders
}

/// Convention files under `dir`. Hidden entries and symbolic links are
/// skipped.
fn walk(dir: &Path, files: &mut Vec<PathBuf>, skipped: &mut Vec<String>) {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(error) => {
            skipped.push(format!("{}: {error}", key(dir)));
            return;
        }
    };
    let mut entries: Vec<_> = entries.flatten().collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if name.starts_with('.') || kind.is_symlink() {
            continue;
        }
        if kind.is_dir() {
            walk(&entry.path(), files, skipped);
        } else if kind.is_file() && DOC_FILES.contains(&name.as_str()) {
            files.push(entry.path());
        }
    }
}

fn source(path: &Path, origin: Origin) -> Option<Source> {
    let metadata = fs::symlink_metadata(path).ok()?;
    if !metadata.is_file() {
        return None;
    }
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_nanos() as i64)
        .unwrap_or_default();
    Some(Source {
        path: path.to_path_buf(),
        key: key(path),
        stamp: Stamp {
            modified,
            size: metadata.len() as i64,
        },
        origin,
    })
}

fn key(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

fn read(source: &Source) -> Result<Entry, String> {
    match &source.origin {
        Origin::Session {
            organization,
            project,
            id,
            root,
        } => {
            let record = session_store::read(root, organization, project, id)?
                .ok_or_else(|| "the record is gone".to_owned())?;
            Ok(Entry {
                path: source.key.clone(),
                kind: "session",
                scope: organization.clone(),
                project: Some(project.clone()),
                title: record.title.clone(),
                body: session_text(&record),
                updated: record.updated.clone(),
                stamp: source.stamp,
            })
        }
        Origin::Doc { scope } => {
            let mut text = String::new();
            fs::File::open(&source.path)
                .and_then(|file| file.take(TEXT_LIMIT).read_to_string(&mut text))
                .map_err(|error| error.to_string())?;
            if looks_like_secret(&text) {
                return Err("it looks like it holds a credential".to_owned());
            }
            let folder = source
                .path
                .parent()
                .and_then(Path::file_name)
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default();
            let title = text
                .lines()
                .find_map(|line| line.strip_prefix("# "))
                .map(|heading| heading.trim().to_owned())
                .unwrap_or(folder);
            Ok(Entry {
                path: source.key.clone(),
                kind: "doc",
                scope: scope.clone(),
                project: None,
                title,
                body: text,
                updated: clock::format_utc((source.stamp.modified / 1_000_000_000).max(0) as u64),
                stamp: source.stamp,
            })
        }
    }
}

fn session_text(record: &SessionRecord) -> String {
    let mut lines = vec![record.goal.clone()];
    lines.extend(record.done.iter().cloned());
    lines.extend(record.decisions.iter().cloned());
    lines.extend(record.next_steps.iter().cloned());
    lines.extend(record.open_questions.iter().cloned());
    lines.push(record.notes.clone());
    lines.retain(|line| !line.is_empty());
    lines.join("\n")
}

/// Scopes an agent working for `organization` may search.
pub fn scopes_for(organization: &str) -> Vec<String> {
    vec![
        organization.to_owned(),
        crate::domain::registry::SHARED_SCOPE.to_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::session::ActiveSession;
    use crate::domain::registry::Project;
    use crate::domain::session::SessionUpdate;

    struct Fixture {
        dir: PathBuf,
        registry: Registry,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("igris-memory-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            let docs = dir.join("docs");
            fs::create_dir_all(docs.join("decisions/0001-loopback")).expect("docs");
            fs::create_dir_all(docs.join("obaas")).expect("docs");
            fs::write(
                docs.join("decisions/0001-loopback/DECISION.md"),
                "# Serve on loopback\n\nThe daemon listens on 127.0.0.1 behind a bearer token.\n",
            )
            .expect("decision");
            fs::write(
                docs.join("obaas/README.md"),
                "# Client notes\n\nloopback tuning for OBAAS\n",
            )
            .expect("obaas");
            let text = |path: &Path| path.display().to_string().replace('\\', "/");
            let registry: Registry = toml::from_str(&format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[memory]\npath = \"{}\"\n[[memory.docs]]\npath = \"{}\"\nscope = \"shared\"\n[[memory.docs]]\npath = \"{}\"\nscope = \"OBAAS\"\n",
                text(&dir.join("memory")),
                text(&docs.join("decisions")),
                text(&docs.join("obaas")),
            ))
            .expect("registry");
            Fixture { dir, registry }
        }

        fn registry_path(&self) -> PathBuf {
            self.dir.join("registry.toml")
        }

        fn save_session(&self, title: &str) -> String {
            let project = Project {
                id: "app".to_owned(),
                organization: "Gurren".to_owned(),
                remote: "r".to_owned(),
                revision: "main".to_owned(),
                path: self.dir.join("app").display().to_string(),
                active: false,
            };
            let session = ActiveSession::new(&self.dir.join("memory"), &project, "codex", None);
            session
                .save(&SessionUpdate {
                    title: Some(title.to_owned()),
                    decisions: vec!["Keep the index derived and local".to_owned()],
                    ..SessionUpdate::default()
                })
                .expect("save")
                .id
        }

        fn reindex(&self) -> Summary {
            reindex(
                &self.registry,
                &self.registry_path(),
                &|| false,
                &mut |_| {},
            )
            .expect("reindex")
        }

        fn search(&self, query: &str, scopes: Option<&[String]>) -> Vec<Hit> {
            search(
                &self.registry,
                &self.registry_path(),
                query,
                scopes,
                DEFAULT_LIMIT,
            )
            .expect("search")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn a_reindex_finds_a_session_record_and_a_decision() {
        let fixture = Fixture::new("finds");
        fixture.save_session("Memory index slice");
        let summary = fixture.reindex();
        assert_eq!(summary.added, 3, "{summary:?}");
        let session = fixture.search("derived", None);
        assert_eq!(session.len(), 1);
        assert_eq!(session[0].kind, "session");
        assert_eq!(session[0].title, "Memory index slice");
        assert_eq!(session[0].scope, "Gurren");
        assert_eq!(session[0].project.as_deref(), Some("app"));
        let decision = fixture.search("bearer token", None);
        assert_eq!(decision[0].title, "Serve on loopback");
        assert_eq!(decision[0].scope, "shared");
    }

    #[test]
    fn an_organization_sees_only_its_scope_and_shared() {
        let fixture = Fixture::new("scopes");
        let hits = fixture.search("loopback", Some(&scopes_for("Gurren")));
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].scope, "shared");
        assert_eq!(fixture.search("loopback", None).len(), 2);
    }

    #[test]
    fn reindexing_reads_only_changes_and_drops_removed_files() {
        let fixture = Fixture::new("incremental");
        fixture.reindex();
        let again = fixture.reindex();
        assert_eq!(
            (again.added, again.updated, again.unchanged),
            (0, 0, 2),
            "{again:?}"
        );
        let decision = fixture.dir.join("docs/decisions/0001-loopback/DECISION.md");
        fs::write(
            &decision,
            "# Serve on loopback\n\nAlso check the Host header.\n",
        )
        .expect("edit");
        assert_eq!(fixture.reindex().updated, 1);
        assert_eq!(fixture.search("host header", None).len(), 1);
        fs::remove_file(&decision).expect("remove");
        assert_eq!(fixture.reindex().removed, 1);
        assert!(fixture.search("host header", None).is_empty());
    }

    #[test]
    fn documents_that_look_like_credentials_are_not_indexed() {
        let fixture = Fixture::new("secrets");
        fs::write(
            fixture.dir.join("docs/decisions/INDEX.md"),
            "# Keys\n\nghp_abcdefghijklmnopqrstuvwxyz0123456789\n",
        )
        .expect("secret doc");
        fs::create_dir_all(fixture.dir.join("docs/decisions/.private")).expect("hidden");
        fs::write(
            fixture.dir.join("docs/decisions/.private/README.md"),
            "# Hidden\n",
        )
        .expect("hidden");
        let summary = fixture.reindex();
        assert_eq!(summary.added, 2, "{summary:?}");
        assert!(
            summary
                .skipped
                .iter()
                .any(|reason| reason.contains("credential"))
        );
        assert!(fixture.search("keys", None).is_empty());
        assert!(fixture.search("hidden", None).is_empty());
    }

    #[test]
    fn a_cancelled_reindex_keeps_existing_entries() {
        let fixture = Fixture::new("cancel");
        fixture.reindex();
        let summary = reindex(
            &fixture.registry,
            &fixture.registry_path(),
            &|| true,
            &mut |_| {},
        )
        .expect("reindex");
        assert!(summary.cancelled);
        assert_eq!(summary.removed, 0);
        assert_eq!(fixture.search("loopback", None).len(), 2);
    }
}
