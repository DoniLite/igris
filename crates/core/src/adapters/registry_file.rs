use std::fs;
use std::io::Write;
use std::path::Path;

/// Reads registry bytes from the local TOML file.
pub fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| format!("cannot read {}: {error}", path.display()))
}

/// Creates a file only if it does not already exist.
pub fn write_new(path: &Path, contents: &str) -> Result<(), String> {
    let parent = path
        .parent()
        .ok_or_else(|| format!("registry path has no parent: {}", path.display()))?;
    fs::create_dir_all(parent)
        .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                format!("refusing to replace existing registry {}", path.display())
            } else {
                format!("cannot create {}: {error}", path.display())
            }
        })?;
    file.write_all(contents.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// Edits the registry in place, keeping comments and layout: `edit`
/// changes the document, the result must still be a valid registry, then
/// it replaces the file atomically.
pub fn update(
    path: &Path,
    edit: impl FnOnce(&mut toml_edit::DocumentMut) -> Result<(), String>,
) -> Result<(), String> {
    let text = read(path)?;
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error| format!("invalid registry {}: {error}", path.display()))?;
    edit(&mut document)?;
    let updated = document.to_string();
    let registry: crate::domain::registry::Registry = toml::from_str(&updated)
        .map_err(|error| format!("the edit would make the registry invalid: {error}"))?;
    registry.validate()?;
    let temporary = path.with_extension("toml.tmp");
    fs::write(&temporary, &updated)
        .map_err(|error| format!("cannot write {}: {error}", temporary.display()))?;
    fs::rename(&temporary, path)
        .map_err(|error| format!("cannot replace {}: {error}", path.display()))
}
