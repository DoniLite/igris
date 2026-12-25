//! The owner's machines, listed in the workspace (spec 0022 N1): one
//! `nodes/<id>.toml` per node, written only by someone who can push to the
//! workspace, and the workspace identity two nodes compare to know they
//! follow the same workspace.

use crate::application::{space, space_sync};
use crate::domain::peer;
use crate::domain::space::{CATALOG, Entry, FileType};
use serde::Serialize;
use std::fs;
use std::path::Path;

/// Where node files go.
const FOLDER: &str = "nodes";

/// One of the owner's machines.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Member {
    pub id: String,
    pub fingerprint: String,
    pub name: Option<String>,
    /// The file, relative to the workspace.
    pub path: String,
}

/// The workspace identity: its root commit (the smallest when it has
/// several). It says nothing about the remote or the content.
pub fn identity(root: &Path) -> Result<String, String> {
    let roots = space_sync::git(root, &["rev-list", "--max-parents=0", "HEAD"])
        .map_err(|error| format!("no workspace identity: {error}"))?;
    roots
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .min()
        .map(str::to_owned)
        .ok_or_else(|| "no workspace identity: the workspace has no commit".to_owned())
}

/// The valid node files of the workspace, sorted by id.
pub fn members(root: &Path) -> Result<Vec<Member>, String> {
    let mut found = Vec::new();
    for entry in space::scan(root)?.entries {
        if let Some(member) = member(root, &entry) {
            found.push(member);
        }
    }
    found.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(found)
}

fn member(root: &Path, entry: &Entry) -> Option<Member> {
    if entry.file_type != FileType::Node {
        return None;
    }
    let text = fs::read_to_string(root.join(&entry.path)).ok()?;
    let table: toml::Table = text.parse().ok()?;
    let field = |key: &str| {
        table
            .get(key)
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
    };
    let (id, fingerprint) = (field("id")?, field("fingerprint")?);
    (peer::is_plain_name(&id) && peer::is_fingerprint(&fingerprint)).then(|| Member {
        id,
        fingerprint,
        name: field("name"),
        path: entry.path.clone(),
    })
}

/// Lists node `id` with `fingerprint` in `nodes/<id>.toml` and commits it;
/// returns its path. Listing the same node again changes nothing.
pub fn adopt(
    root: &Path,
    id: &str,
    fingerprint: &str,
    name: Option<&str>,
    machine: &str,
) -> Result<String, String> {
    if !peer::is_plain_name(id) {
        return Err(format!(
            "node id `{id}`: use letters, digits, `-`, `_`, or `.`"
        ));
    }
    if !peer::is_fingerprint(fingerprint) {
        return Err(format!("`{fingerprint}` is not a node fingerprint"));
    }
    for listed in members(root)? {
        match (listed.id == id, listed.fingerprint == fingerprint) {
            (true, true) => return Ok(listed.path),
            (true, false) => {
                return Err(format!(
                    "node `{id}` is already listed with another key ({}): disown it first",
                    listed.fingerprint
                ));
            }
            (false, true) => {
                return Err(format!(
                    "this key is already listed as node `{}`",
                    listed.id
                ));
            }
            (false, false) => {}
        }
    }
    let relative = format!("{FOLDER}/{id}.toml");
    let file = root.join(&relative);
    if fs::symlink_metadata(&file).is_ok() {
        return Err(format!("{relative} already exists"));
    }
    let mut table = toml::Table::new();
    let text = |value: &str| toml::Value::String(value.to_owned());
    table.insert("type".to_owned(), text("node"));
    table.insert("schema".to_owned(), toml::Value::Integer(1));
    table.insert("id".to_owned(), text(id));
    table.insert("fingerprint".to_owned(), text(fingerprint));
    if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
        table.insert("name".to_owned(), text(name.trim()));
    }
    fs::create_dir_all(root.join(FOLDER))
        .map_err(|error| format!("cannot create {FOLDER}/: {error}"))?;
    fs::write(&file, toml::to_string(&table).unwrap_or_default())
        .map_err(|error| format!("cannot write {relative}: {error}"))?;
    space::check(root)?;
    space_sync::commit_paths(
        root,
        machine,
        &[relative.clone(), CATALOG.to_owned()],
        &format!("igris: list node {id}"),
    )?;
    Ok(relative)
}

/// Removes node `id`'s file and commits it; returns its path.
pub fn disown(root: &Path, id: &str, machine: &str) -> Result<String, String> {
    let listed = members(root)?
        .into_iter()
        .find(|member| member.id == id)
        .ok_or_else(|| format!("node `{id}` is not listed in the workspace"))?;
    fs::remove_file(root.join(&listed.path))
        .map_err(|error| format!("cannot remove {}: {error}", listed.path))?;
    space::check(root)?;
    space_sync::commit_paths(
        root,
        machine,
        &[listed.path.clone(), CATALOG.to_owned()],
        &format!("igris: unlist node {id}"),
    )?;
    Ok(listed.path)
}

#[cfg(test)]
mod tests;
