//! Ideas (spec 0011, decision 0001 §12): leads kept out of the current
//! work, as typed `idea` files in the workspace, for later review. An idea
//! is not a task: it is captured, reviewed, ripened, then promoted into a
//! spec or dropped.

use crate::application::space;
use crate::domain::registry::Project;
use crate::domain::session::looks_like_secret;
use crate::domain::space::{Entry, FileType, IDEA_STATUSES, Scope, body};
use std::fs;
use std::io::Read;
use std::path::Path;

/// Bytes an idea's text may hold.
pub const IDEA_LIMIT: usize = 4096;
const TITLE_LIMIT: usize = 120;
/// Bytes read from an idea file to know its status and title.
const READ_LIMIT: u64 = 16 * 1024;

/// An idea as lists show it: never its text.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct Idea {
    pub id: String,
    pub title: String,
    pub status: String,
    pub scope: Scope,
    /// Relative to the workspace root, with `/`.
    pub path: String,
}

/// Where an idea goes next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Review,
    Ripe,
    /// Promoted into the spec or objective named.
    Promoted(String),
    /// Dropped, and why.
    Dropped(String),
}

/// Captures an idea with status `review`, in an `ideas/` folder next to
/// its scope's file, or at the workspace root for `all`.
pub fn add(
    root: &Path,
    title: &str,
    text: &str,
    scope: &Scope,
    from: &str,
    today: &str,
) -> Result<Idea, String> {
    let title = title.trim();
    if title.is_empty() || title.len() > TITLE_LIMIT || title.contains(['\n', '\r']) {
        return Err(format!(
            "an idea needs a title of one line, at most {TITLE_LIMIT} bytes"
        ));
    }
    if text.len() > IDEA_LIMIT {
        return Err(format!(
            "an idea holds at most {IDEA_LIMIT} bytes; keep the rest for its spec"
        ));
    }
    let controls = |value: &str| {
        value
            .chars()
            .any(|c| c.is_control() && !matches!(c, '\n' | '\t' | '\r'))
    };
    if controls(title) || controls(text) {
        return Err("an idea holds no control characters".to_owned());
    }
    if looks_like_secret(title) || looks_like_secret(text) {
        return Err("the idea looks like it holds a secret; it was not saved".to_owned());
    }
    let entries = space::entries(root)?;
    let folder = match scope.target() {
        None => String::new(),
        Some((file_type, id)) => {
            let target = entries
                .iter()
                .find(|entry| entry.file_type == file_type && entry.id.as_deref() == Some(id))
                .ok_or_else(|| {
                    format!(
                        "scope `{}`: no {} `{id}` in the workspace",
                        String::from(scope.clone()),
                        file_type.name()
                    )
                })?;
            target
                .path
                .rsplit_once('/')
                .map(|(folder, _)| format!("{folder}/"))
                .unwrap_or_default()
        }
    };
    let base = space::slug(title)
        .chars()
        .take(48)
        .collect::<String>()
        .trim_end_matches('-')
        .to_owned();
    let taken = |id: &str| {
        entries
            .iter()
            .any(|entry| entry.file_type == FileType::Idea && entry.id.as_deref() == Some(id))
            || root.join(format!("{folder}ideas/{id}.md")).exists()
    };
    let mut id = base.clone();
    let mut n = 2;
    while taken(&id) {
        id = format!("{base}-{n}");
        n += 1;
    }
    let path = format!("{folder}ideas/{id}.md");
    let from: String = from.chars().filter(|c| !c.is_control()).take(80).collect();
    let mut content = format!(
        "---\ntype: idea\nschema: 1\nid: {id}\nstatus: review\nscope: {}\ncaptured: {today}\nfrom: {from}\n---\n# {title}\n",
        String::from(scope.clone())
    );
    if !text.trim().is_empty() {
        content.push('\n');
        content.push_str(text.trim_end());
        content.push('\n');
    }
    write(&root.join(&path), &content)?;
    space::check(root)?;
    Ok(Idea {
        id,
        title: title.to_owned(),
        status: "review".to_owned(),
        scope: scope.clone(),
        path,
    })
}

/// Every idea of the workspace, by status then id.
pub fn list(root: &Path) -> Result<Vec<Idea>, String> {
    let mut ideas: Vec<Idea> = space::entries(root)?
        .into_iter()
        .filter_map(|entry| summary(root, entry))
        .collect();
    ideas.sort_by(|a, b| {
        let rank = |status: &str| IDEA_STATUSES.iter().position(|known| *known == status);
        rank(&a.status).cmp(&rank(&b.status)).then(a.id.cmp(&b.id))
    });
    Ok(ideas)
}

/// An idea and its whole file.
pub fn find(root: &Path, id: &str) -> Result<(Idea, String), String> {
    let idea = list(root)?
        .into_iter()
        .find(|idea| idea.id == id)
        .ok_or_else(|| format!("no idea `{id}` in the workspace"))?;
    // An idea left on the remote (spec 0025 R0) comes back to be read.
    if !root.join(&idea.path).is_file() {
        crate::application::space_sync::fetch(root, std::slice::from_ref(&idea.path))?;
    }
    let text = read_bounded(&root.join(&idea.path)).unwrap_or_default();
    Ok((idea, text))
}

/// Moves an idea to `status`, recording where it went or why it stopped.
pub fn set_status(root: &Path, id: &str, status: Status) -> Result<Idea, String> {
    let (idea, text) = find(root, id)?;
    let (name, extra) = match &status {
        Status::Review => ("review", None),
        Status::Ripe => ("ripe", None),
        Status::Promoted(target) => ("promoted", Some(("promoted_to", target.as_str()))),
        Status::Dropped(reason) => ("dropped", Some(("reason", reason.as_str()))),
    };
    if let Some((key, value)) = extra {
        let value = value.trim();
        if value.is_empty()
            || value.contains(['\n', '\r'])
            || value.len() > 200
            || looks_like_secret(value)
        {
            return Err(format!(
                "`{key}` is one line of at most 200 bytes, without secrets"
            ));
        }
    }
    let updated = rewrite_front_matter(&text, name, extra)
        .ok_or_else(|| format!("{}: its front matter could not be read", idea.path))?;
    write(&root.join(&idea.path), &updated)?;
    space::check(root)?;
    Ok(Idea {
        status: name.to_owned(),
        ..idea
    })
}

/// The scope a new idea gets for `project`: the project when the workspace
/// defines it, else its context or organization, else `all`.
pub fn default_scope(root: &Path, project: Option<&Project>) -> Scope {
    let Some(project) = project else {
        return Scope::All;
    };
    let entries = space::entries(root).unwrap_or_default();
    let has = |file_type: FileType, id: &str| {
        entries
            .iter()
            .any(|entry| entry.file_type == file_type && entry.id.as_deref() == Some(id))
    };
    if has(FileType::Project, &project.id) {
        Scope::Project(project.id.clone())
    } else if has(FileType::Context, &project.organization) {
        Scope::Context(project.organization.clone())
    } else if has(FileType::Organization, &project.organization) {
        Scope::Organization(project.organization.clone())
    } else {
        Scope::All
    }
}

/// The status a front matter gives, if any.
pub fn status_of(text: &str) -> Option<String> {
    front_value(text, "status")
}

fn summary(root: &Path, entry: Entry) -> Option<Idea> {
    if entry.file_type != FileType::Idea {
        return None;
    }
    let Some(text) = read_bounded(&root.join(&entry.path)) else {
        // Left on the remote: what the catalog knows of it.
        return Some(Idea {
            id: entry.id?,
            title: entry.title.unwrap_or_else(|| "(untitled)".to_owned()),
            status: entry.status?,
            scope: entry.scope.unwrap_or(Scope::All),
            path: entry.path,
        });
    };
    Some(Idea {
        id: entry.id?,
        title: body(&text)
            .lines()
            .find_map(|line| line.strip_prefix("# "))
            .map_or_else(|| "(untitled)".to_owned(), |title| title.trim().to_owned()),
        status: status_of(&text)?,
        scope: entry.scope.unwrap_or(Scope::All),
        path: entry.path,
    })
}

fn front_value(text: &str, key: &str) -> Option<String> {
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    for line in lines {
        if line.trim_end() == "---" {
            return None;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.trim() == key
        {
            return Some(value.trim().trim_matches('"').to_owned());
        }
    }
    None
}

/// `text` with `status` set and `extra` added or replaced in its front
/// matter; `None` without a closed front matter.
fn rewrite_front_matter(text: &str, status: &str, extra: Option<(&str, &str)>) -> Option<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    if lines.first()?.trim_end() != "---" {
        return None;
    }
    let end = lines
        .iter()
        .skip(1)
        .position(|line| line.trim_end() == "---")?
        + 1;
    let set = |key: &str, value: &str, lines: &mut Vec<String>, end: &mut usize| {
        let field = format!("{key}: {value}");
        match lines[1..*end].iter().position(|line| {
            line.split_once(':')
                .is_some_and(|(name, _)| name.trim() == key)
        }) {
            Some(index) => lines[index + 1] = field,
            None => {
                lines.insert(*end, field);
                *end += 1;
            }
        }
    };
    let mut end = end;
    set("status", status, &mut lines, &mut end);
    if let Some((key, value)) = extra {
        set(key, value.trim(), &mut lines, &mut end);
    }
    let mut out = lines.join("\n");
    out.push('\n');
    Some(out)
}

fn read_bounded(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(READ_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn write(path: &Path, content: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let partial = path.with_extension("md.partial");
    fs::write(&partial, content)
        .and_then(|()| fs::rename(&partial, path))
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::space;
    use crate::domain::space::{Scope, WorkspaceKind};
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn workspace(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("igris-ideas-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        space::init(&dir, WorkspaceKind::Personal, "Doni").expect("init");
        TempDir(dir)
    }

    #[test]
    fn an_idea_left_on_the_remote_is_listed_and_fetched_when_moved() {
        let dir = workspace("lazy");
        let scope = Scope::All;
        let idea = add(
            &dir.0,
            "Calendary as a kit",
            "Sync boards.",
            &scope,
            "codex",
            "2026-12-26",
        )
        .expect("add");
        crate::application::space_sync::sync(&dir.0, "laptop").expect("commit");
        let removed = crate::application::space_sync::slim(&dir.0).expect("slim");
        assert!(removed.contains(&idea.path), "{removed:?}");
        let listed = list(&dir.0).expect("list");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].title, "Calendary as a kit");
        assert_eq!(listed[0].status, "review");
        let moved = set_status(&dir.0, &idea.id, Status::Ripe).expect("fetched, then moved");
        assert_eq!(moved.status, "ripe");
        let text = fs::read_to_string(dir.0.join(&idea.path)).expect("here again");
        assert!(text.contains("status: ripe"), "{text}");
    }

    #[test]
    fn an_idea_is_captured_next_to_its_context_and_waits_for_review() {
        let dir = workspace("add");
        let scope = Scope::Context("personal".to_owned());
        let idea = add(
            &dir.0,
            "Calendary as a kit",
            "Sync boards.\nBook meetings.",
            &scope,
            "claude-code",
            "2026-12-23",
        )
        .expect("add");
        assert_eq!(idea.id, "calendary-as-a-kit");
        assert_eq!(idea.status, "review");
        assert_eq!(idea.path, "contexts/personal/ideas/calendary-as-a-kit.md");
        let text = fs::read_to_string(dir.0.join(&idea.path)).expect("file");
        assert!(
            text.contains("# Calendary as a kit") && text.contains("Book meetings."),
            "{text}"
        );
        let again = add(
            &dir.0,
            "Calendary as a kit",
            "Other angle",
            &scope,
            "cli",
            "2026-12-23",
        )
        .expect("same title");
        assert_eq!(again.id, "calendary-as-a-kit-2");
        let everything = add(&dir.0, "Logo", "", &Scope::All, "cli", "2026-12-23").expect("all");
        assert_eq!(everything.path, "ideas/logo.md");
        let ideas = list(&dir.0).expect("list");
        assert_eq!(ideas.len(), 3);
        assert!(space::check(&dir.0).expect("check").problems.is_empty());
    }

    #[test]
    fn ideas_are_promoted_or_dropped_with_where_they_went() {
        let dir = workspace("status");
        let idea = add(
            &dir.0,
            "Objectives",
            "Between idea and spec.",
            &Scope::All,
            "cli",
            "2026-12-23",
        )
        .expect("add");
        set_status(&dir.0, &idea.id, Status::Ripe).expect("ripe");
        let promoted =
            set_status(&dir.0, &idea.id, Status::Promoted("specs/0013".into())).expect("promote");
        assert_eq!(promoted.status, "promoted");
        let text = fs::read_to_string(dir.0.join(&idea.path)).expect("file");
        assert!(
            text.contains("promoted_to: specs/0013") && text.contains("Between idea and spec."),
            "{text}"
        );
        let dropped = set_status(
            &dir.0,
            &idea.id,
            Status::Dropped("covered by the TUI".into()),
        )
        .expect("drop");
        assert_eq!(dropped.status, "dropped");
        assert!(set_status(&dir.0, "nope", Status::Ripe).is_err());
    }

    #[test]
    fn a_secret_an_unknown_scope_or_an_oversized_idea_is_refused() {
        let dir = workspace("refuse");
        let secret = add(
            &dir.0,
            "Token",
            "ghp_0123456789abcdefghijklmnopqrstuvwxyz",
            &Scope::All,
            "cli",
            "2026-12-23",
        );
        assert!(secret.is_err_and(|error| error.contains("secret")));
        let unknown = add(
            &dir.0,
            "X",
            "",
            &Scope::Context("acme".into()),
            "cli",
            "2026-12-23",
        );
        assert!(unknown.is_err_and(|error| error.contains("acme")));
        let big = add(
            &dir.0,
            "Big",
            &"x".repeat(IDEA_LIMIT + 1),
            &Scope::All,
            "cli",
            "2026-12-23",
        );
        assert!(big.is_err());
        assert!(list(&dir.0).expect("list").is_empty());
    }
}
