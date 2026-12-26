//! Reading the workspace on demand (spec 0025 R0): a machine holds only
//! the essential files, so an agent finds the others through the catalog
//! and reads one, fetched from the remote first when it is not here. Reads
//! are bounded; nothing follows a link or leaves the workspace.

use crate::application::{space, space_sync, workspace::is_secret_like};
use crate::domain::space::Entry;
use std::io::{BufRead, BufReader};
use std::path::{Component, Path};

/// The most results one search returns.
pub const SEARCH_LIMIT: usize = 50;
/// The most lines and bytes one read returns.
pub const READ_LINES: usize = 400;
const READ_BYTES: usize = 64 * 1024;

/// One file a search found.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Hit {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Held on this machine; otherwise on the remote until read.
    pub here: bool,
    /// The first line holding the query, for a file held here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<(usize, String)>,
}

/// Files of the catalog that `applies` keeps and whose path, title or
/// description holds every word of `query` (case ignored); a file held
/// here also matches on its text. `true` when results were left out.
pub fn search(
    root: &Path,
    applies: &dyn Fn(&Entry) -> bool,
    query: &str,
    limit: usize,
) -> Result<(Vec<Hit>, bool), String> {
    let words: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
    if words.is_empty() {
        return Err("give a word to search for".to_owned());
    }
    let limit = limit.clamp(1, SEARCH_LIMIT);
    let has_all = |text: &str| {
        let text = text.to_lowercase();
        words.iter().all(|word| text.contains(word.as_str()))
    };
    let mut hits = Vec::new();
    let mut more = false;
    for entry in space::entries(root)? {
        if !applies(&entry) || !safe(&entry.path) {
            continue;
        }
        let here = held(root, &entry.path);
        let about = format!(
            "{} {} {}",
            entry.path,
            entry.title.as_deref().unwrap_or_default(),
            entry.description.as_deref().unwrap_or_default()
        );
        let line = if here {
            first_line(&root.join(&entry.path), &has_all)
        } else {
            None
        };
        if !has_all(&about) && line.is_none() {
            continue;
        }
        if hits.len() == limit {
            more = true;
            break;
        }
        hits.push(Hit {
            path: entry.path,
            title: entry.title,
            here,
            line,
        });
    }
    Ok((hits, more))
}

/// Lines of one workspace file read on demand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Lines {
    pub text: String,
    pub count: usize,
    /// The file goes on after these lines.
    pub more: bool,
    /// It was on the remote and is now held here.
    pub fetched: bool,
}

/// Reads up to `lines` lines of `path` from line `offset` (counted from 1),
/// fetching the file first when the catalog lists it but this machine does
/// not hold it.
pub fn read(root: &Path, path: &str, offset: usize, lines: usize) -> Result<Lines, String> {
    if !safe(path) {
        return Err(format!("`{path}` is not a path inside the workspace"));
    }
    let name = path.rsplit('/').next().unwrap_or(path);
    if is_secret_like(name) {
        return Err(format!(
            "`{path}` looks like a secret file: Igris does not read it"
        ));
    }
    let mut fetched = false;
    if !held(root, path) {
        if !space_sync::lazy_paths(root).contains(path) {
            return Err(format!("`{path}` is not in the workspace"));
        }
        space_sync::fetch(root, &[path.to_owned()])?;
        fetched = true;
        if !held(root, path) {
            return Err(format!("`{path}` could not be fetched from the remote"));
        }
    }
    space_sync::note_reads(root, &[path.to_owned()], crate::adapters::clock::unix_now())?;
    let file = std::fs::File::open(root.join(path))
        .map_err(|error| format!("cannot read `{path}`: {error}"))?;
    let (offset, lines) = (offset.max(1), lines.clamp(1, READ_LINES));
    let mut text = String::new();
    let mut count = 0;
    let mut more = false;
    for (index, line) in BufReader::new(file).lines().enumerate() {
        let line = line.map_err(|error| format!("cannot read `{path}`: {error}"))?;
        if index + 1 < offset {
            continue;
        }
        if count == lines || text.len() + line.len() > READ_BYTES {
            more = true;
            break;
        }
        text.push_str(&line);
        text.push('\n');
        count += 1;
    }
    Ok(Lines {
        text,
        count,
        more,
        fetched,
    })
}

/// A relative path that stays inside the workspace.
fn safe(path: &str) -> bool {
    !path.is_empty()
        && Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
}

/// Held here as a regular file; a link is never followed.
fn held(root: &Path, path: &str) -> bool {
    std::fs::symlink_metadata(root.join(path)).is_ok_and(|metadata| metadata.file_type().is_file())
}

/// The first line of `file` that `matches`, bounded like a read.
fn first_line(file: &Path, matches: &dyn Fn(&str) -> bool) -> Option<(usize, String)> {
    let reader = BufReader::new(std::fs::File::open(file).ok()?);
    let mut read = 0;
    for (index, line) in reader.lines().enumerate() {
        let line = line.ok()?;
        read += line.len();
        if read > READ_BYTES * 16 {
            return None;
        }
        if matches(&line) {
            let shown: String = line.trim().chars().take(200).collect();
            return Some((index + 1, shown));
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::space::WorkspaceKind;
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A workspace with two documents committed, one left on the remote.
    fn workspace(name: &str) -> (TempDir, String, String) {
        let dir =
            std::env::temp_dir().join(format!("igris-space-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        space::init(&dir, WorkspaceKind::Personal, "Doni").expect("init");
        let put = |path: &str, text: &str| {
            let file = dir.join(path);
            fs::create_dir_all(file.parent().expect("parent")).expect("folder");
            fs::write(file, text).expect("write");
        };
        let far = "contexts/personal/documents/deploy.md".to_owned();
        let body: String = (1..=10).map(|i| format!("step {i}\n")).collect();
        put(
            &far,
            &format!(
                "---\ntype: document\nschema: 1\ndescription: How Coolify deploys run\n---\n# Deploy runbook\n{body}"
            ),
        );
        let near = "me/notes/stalwart.md".to_owned();
        put(
            &near,
            "---\ntype: document\nschema: 1\n---\n# Mail server\nRotate the DKIM key every year.\n",
        );
        space_sync::sync(&dir, "laptop").expect("commit");
        space_sync::slim(&dir).expect("slim");
        // The machine read one of them since.
        space_sync::fetch(&dir, std::slice::from_ref(&near)).expect("fetch");
        (TempDir(dir), far, near)
    }

    #[test]
    fn a_search_finds_files_left_on_the_remote_by_their_catalog_entry() {
        let (dir, far, near) = workspace("search");
        let all = |_: &Entry| true;
        let (hits, more) = search(&dir.0, &all, "coolify DEPLOYS", 10).expect("search");
        assert!(!more);
        assert_eq!(
            hits,
            [Hit {
                path: far.clone(),
                title: Some("Deploy runbook".to_owned()),
                here: false,
                line: None,
            }]
        );
        // A file held here also matches on its text.
        let (hits, _) = search(&dir.0, &all, "dkim", 10).expect("search");
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].path, near);
        assert!(hits[0].here);
        assert_eq!(
            hits[0].line,
            Some((6, "Rotate the DKIM key every year.".to_owned()))
        );
        // The caller's scope filter applies, and the limit says it cut.
        let none = |_: &Entry| false;
        assert!(
            search(&dir.0, &none, "deploy", 10)
                .expect("search")
                .0
                .is_empty()
        );
        let (hits, more) = search(&dir.0, &all, "md", 1).expect("search");
        assert_eq!(hits.len(), 1);
        assert!(more);
        assert!(search(&dir.0, &all, "  ", 10).is_err());
    }

    #[test]
    fn reading_a_file_left_on_the_remote_fetches_it_first_and_stays_bounded() {
        let (dir, far, _) = workspace("read");
        assert!(!dir.0.join(&far).exists());
        let first = read(&dir.0, &far, 1, 3).expect("read");
        assert!(first.fetched);
        assert_eq!(first.count, 3);
        assert!(first.more);
        assert!(first.text.starts_with("---\n"), "{}", first.text);
        assert!(dir.0.join(&far).is_file(), "held here now");
        let rest = read(&dir.0, &far, 8, 100).expect("again");
        assert!(!rest.fetched && !rest.more);
        assert!(rest.text.starts_with("step 2\n"), "{}", rest.text);
        assert!(read(&dir.0, "../outside.md", 1, 10).is_err());
        assert!(read(&dir.0, "me/missing.md", 1, 10).is_err());
        fs::write(dir.0.join(".env"), "TOKEN=x").expect("env");
        assert!(read(&dir.0, ".env", 1, 10).is_err());
    }
}
