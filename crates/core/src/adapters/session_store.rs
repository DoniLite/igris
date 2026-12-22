//! Session records on disk: one folder per session under
//! `<memory root>/sessions/<organization>/<project>/<session id>/`, with the
//! README, CONTENT, and INDEX files of the documentation convention. The
//! README's first line is an HTML comment holding the full record as
//! one-line JSON, so no record text can end the header early.

use crate::domain::session::SessionRecord;
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

const HEADER_START: &str = "<!-- igris:record ";
const HEADER_END: &str = " -->";

pub fn write(root: &Path, record: &SessionRecord) -> Result<(), String> {
    let folder = checked_folder(
        root,
        &record.facts.organization,
        &record.facts.project,
        &record.id,
    )?;
    fs::create_dir_all(&folder)
        .map_err(|error| format!("cannot create {}: {error}", folder.display()))?;
    let header = serde_json::to_string(record)
        .map_err(|error| format!("cannot serialize session record: {error}"))?;
    write_file(
        &folder.join("README.md"),
        &format!("{HEADER_START}{header}{HEADER_END}\n\n{}", brief(record)),
    )?;
    write_file(&folder.join("CONTENT.md"), &content(record))?;
    write_file(&folder.join("INDEX.md"), &index(record))
}

pub fn read(
    root: &Path,
    organization: &str,
    project: &str,
    id: &str,
) -> Result<Option<SessionRecord>, String> {
    let path = checked_folder(root, organization, project, id)?.join("README.md");
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("cannot read {}: {error}", path.display())),
    };
    let header = text
        .lines()
        .next()
        .and_then(|line| line.strip_prefix(HEADER_START))
        .and_then(|line| line.strip_suffix(HEADER_END))
        .ok_or_else(|| format!("{} has no record header", path.display()))?;
    serde_json::from_str(header)
        .map(Some)
        .map_err(|error| format!("invalid session record {}: {error}", path.display()))
}

/// Records of one project, most recently updated first; ties keep the
/// newer session id first.
pub fn list(root: &Path, organization: &str, project: &str) -> Result<Vec<SessionRecord>, String> {
    check_name("organization", organization)?;
    check_name("project", project)?;
    let dir = root.join("sessions").join(organization).join(project);
    let entries = match fs::read_dir(&dir) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(format!("cannot list {}: {error}", dir.display())),
    };
    let mut ids: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| check_name("session id", name).is_ok())
        .collect();
    ids.sort_by(|left, right| right.cmp(left));
    let mut records = Vec::new();
    for id in ids {
        if let Some(record) = read(root, organization, project, &id)? {
            records.push(record);
        }
    }
    records.sort_by(|left, right| right.updated.cmp(&left.updated));
    Ok(records)
}

pub fn folder(root: &Path, organization: &str, project: &str, id: &str) -> PathBuf {
    root.join("sessions")
        .join(organization)
        .join(project)
        .join(id)
}

fn checked_folder(
    root: &Path,
    organization: &str,
    project: &str,
    id: &str,
) -> Result<PathBuf, String> {
    check_name("organization", organization)?;
    check_name("project", project)?;
    check_name("session id", id)?;
    Ok(folder(root, organization, project, id))
}

fn check_name(kind: &str, name: &str) -> Result<(), String> {
    if name.is_empty()
        || !name
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err(format!(
            "{kind} `{name}` must use only letters, digits, '-' or '_'"
        ));
    }
    Ok(())
}

fn write_file(path: &Path, contents: &str) -> Result<(), String> {
    let temporary = path.with_extension("igris-tmp");
    fs::write(&temporary, contents)
        .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
    fs::rename(&temporary, path)
        .map_err(|error| format!("cannot replace {}: {error}", path.display()))
}

fn brief(record: &SessionRecord) -> String {
    let facts = &record.facts;
    let mut text = format!(
        "# {}\n\n- Status: {}\n- Harness: {}\n- Project: {} ({})\n- Updated: {} ({} updates, started {})\n",
        record.display_title(),
        record.status.as_str(),
        facts.harness,
        facts.project,
        facts.organization,
        record.updated,
        record.updates,
        record.created,
    );
    if let Some(branch) = &facts.branch {
        text.push_str(&format!("- Branch: {branch}\n"));
    }
    if !record.goal.is_empty() {
        text.push_str(&format!("\n{}\n", record.goal));
    }
    text.push_str("\nNarrative and resume points: [CONTENT.md](CONTENT.md). Search entry: [INDEX.md](INDEX.md).\n");
    text
}

/// The narrative of a record as Markdown, as written to CONTENT.md.
pub fn content(record: &SessionRecord) -> String {
    let mut text = format!("# {}\n", record.display_title());
    if !record.goal.is_empty() {
        text.push_str(&format!("\n## Goal\n\n{}\n", record.goal));
    }
    for (heading, items) in [
        ("Next steps", &record.next_steps),
        ("Open questions", &record.open_questions),
        ("Decisions", &record.decisions),
        ("Done", &record.done),
    ] {
        if !items.is_empty() {
            text.push_str(&format!("\n## {heading}\n\n"));
            for item in items {
                text.push_str(&format!("- {item}\n"));
            }
        }
    }
    if !record.notes.is_empty() {
        text.push_str(&format!("\n## Notes\n\n{}\n", record.notes));
    }
    let facts = &record.facts;
    if !facts.changed_files.is_empty() {
        text.push_str("\n## Changed files\n\n");
        for file in &facts.changed_files {
            text.push_str(&format!("- `{file}`\n"));
        }
        let hidden = facts
            .changed_files_total
            .saturating_sub(facts.changed_files.len());
        if hidden > 0 {
            text.push_str(&format!("- and {hidden} more\n"));
        }
    }
    text
}

fn index(record: &SessionRecord) -> String {
    let cell = |text: &str| text.replace('|', "/").replace('\n', " ");
    format!(
        "| id | title | keywords | path | scope | depends_on |\n|---|---|---|---|---|---|\n\
         | {} | {} | session, {}, {}, {} | CONTENT.md | {}/{} | - |\n",
        record.id,
        cell(record.display_title()),
        record.facts.harness,
        record.status.as_str(),
        record.facts.branch.as_deref().unwrap_or("no-branch"),
        record.facts.organization,
        record.facts.project,
    )
}
