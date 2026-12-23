//! Sharing classes (spec 0008 §6, W5): `igris space add` stores a file as
//! is when it is small and not secret-like; otherwise it keeps a reference
//! (where the asset lives and how to check it) or a recipe (how to produce
//! it). A secret is refused and a reference offered. References and
//! recipes resolve into the machine's cache, never into the workspace.

use crate::adapters::program;
use crate::application::workspace::is_secret_like;
use crate::application::{space, space_sync};
use crate::domain::peer::is_plain_name;
use crate::domain::session::looks_like_secret;
use crate::domain::space::{CATALOG, FileType, SCHEMA};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};

/// Files above this size are not stored as is.
const AS_IS_LIMIT: u64 = 1024 * 1024;

/// Where `add` puts what it stores.
const FOLDER: &str = "assets";

/// What the person asked `add` for, beyond the file.
#[derive(Debug, Default, Clone)]
pub struct Request {
    pub id: Option<String>,
    pub location: Option<String>,
    pub recipe: Option<Vec<String>>,
    pub note: Option<String>,
}

/// What `add` stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Added {
    /// `as-is`, `reference`, or `recipe`.
    pub class: String,
    /// The workspace file written, relative, with `/`.
    pub path: String,
    pub reason: String,
    pub commit: Option<String>,
}

/// What resolving a reference or a recipe gave.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolved {
    /// The asset is in the machine's cache; `ran` says whether the recipe
    /// ran now or the cached copy was already right.
    Cached { path: PathBuf, ran: bool },
    /// A reference: where the asset lives. `here` says, when Igris can
    /// tell, whether it is available on this machine.
    Pointer {
        kind: String,
        location: String,
        here: Option<bool>,
    },
}

/// Stores `file` in the workspace under `assets/`, as is, as a reference,
/// or as a recipe, and commits it; says why it chose that class.
pub fn add(root: &Path, file: &Path, request: &Request, machine: &str) -> Result<Added, String> {
    let metadata = fs::symlink_metadata(file)
        .map_err(|error| format!("cannot read {}: {error}", file.display()))?;
    if !metadata.is_file() {
        return Err(format!(
            "{} is not a regular file (links are not followed)",
            file.display()
        ));
    }
    let name = file
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .ok_or_else(|| format!("{} has no file name", file.display()))?;
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".jsonl") || lower.ends_with(".log") {
        return Err(format!(
            "{name}: transcripts and logs never enter a workspace, in any form"
        ));
    }
    let size = metadata.len();
    let secret = is_secret_like(&name)
        || (size <= AS_IS_LIMIT
            && fs::read_to_string(file).is_ok_and(|text| looks_like_secret(&text)));
    let id = match &request.id {
        Some(id) => id.clone(),
        None => default_id(&name),
    };
    if !is_plain_name(&id) {
        return Err(format!("id `{id}` must be a plain name"));
    }
    let note = request
        .note
        .as_deref()
        .map(|note| line("note", note))
        .unwrap_or_default();

    let (class, path, text, reason) = match (&request.recipe, &request.location) {
        (Some(_), Some(_)) => {
            return Err("give --location or --recipe, not both".to_owned());
        }
        (Some(command), None) => {
            if secret {
                return Err(secret_refusal(&name));
            }
            if command.is_empty() || command[0].trim().is_empty() {
                return Err("a recipe needs a command".to_owned());
            }
            let (sha256, size) = digest(file)?;
            let command = toml::Value::Array(
                command
                    .iter()
                    .map(|part| toml::Value::String(part.clone()))
                    .collect(),
            );
            let text = format!(
                "type = \"recipe\"\nschema = {SCHEMA}\n{}command = {command}\n{}{}size = {size}\n{note}",
                line("id", &id),
                line("output", &name),
                line("sha256", &sha256),
            );
            (
                "recipe",
                format!("{FOLDER}/{id}.recipe.toml"),
                text,
                "produced on demand by its command, into this machine's cache".to_owned(),
            )
        }
        (None, Some(location)) => {
            let kind = location_kind(location)?;
            // A secret's hash would let anyone check a guess of its value.
            let check = if secret {
                String::new()
            } else {
                let (sha256, size) = digest(file)?;
                format!("{}size = {size}\n", line("sha256", &sha256))
            };
            let text = format!(
                "type = \"reference\"\nschema = {SCHEMA}\n{}{}{}{}{check}{note}",
                line("id", &id),
                line("kind", &kind),
                line("location", location),
                line("name", &name),
            );
            let reason = if secret {
                "a secret: only where it lives is kept, never its value"
            } else {
                "kept where it lives; the workspace records how to find and check it"
            };
            (
                "reference",
                format!("{FOLDER}/{id}.reference.toml"),
                text,
                reason.to_owned(),
            )
        }
        (None, None) if secret => return Err(secret_refusal(&name)),
        (None, None) if size > AS_IS_LIMIT => {
            return Err(format!(
                "{name} is larger than 1 MB, so Igris does not store it: keep a reference with `--location WHERE` (a URL or a drive, never a machine path), or a recipe with `--recipe \"COMMAND ARGS\"` that produces it"
            ));
        }
        (None, None) => {
            let path = format!("{FOLDER}/{name}");
            let target = root.join(&path);
            writable(root, &path)?;
            if target.exists() && digest(&target)?.0 != digest(file)?.0 {
                return Err(format!(
                    "{path} already holds another file; rename yours first"
                ));
            }
            fs::copy(file, &target).map_err(|error| format!("cannot copy {name}: {error}"))?;
            return finish(
                root,
                machine,
                "as-is",
                path,
                "small and not secret-like".to_owned(),
            );
        }
    };
    let clash = space::scan(root)?.entries.into_iter().find(|entry| {
        matches!(entry.file_type, FileType::Reference | FileType::Recipe)
            && entry.id.as_deref() == Some(id.as_str())
            && entry.path != path
    });
    if let Some(entry) = clash {
        return Err(format!(
            "{} already uses the id `{id}`; choose another with --id",
            entry.path
        ));
    }
    writable(root, &path)?;
    fs::write(root.join(&path), text).map_err(|error| format!("cannot write {path}: {error}"))?;
    finish(root, machine, class, path, reason)
}

/// Makes sure `assets/` is a real folder and `path` in it is no link, so a
/// write never lands outside the workspace.
fn writable(root: &Path, path: &str) -> Result<(), String> {
    let folder = root.join(FOLDER);
    match fs::symlink_metadata(&folder) {
        Ok(metadata) if !metadata.is_dir() => {
            return Err(format!(
                "{FOLDER} is a link or a file: Igris writes only in a real folder"
            ));
        }
        Ok(_) => {}
        Err(_) => fs::create_dir_all(&folder)
            .map_err(|error| format!("cannot create {FOLDER}: {error}"))?,
    }
    if fs::symlink_metadata(root.join(path)).is_ok_and(|metadata| !metadata.is_file()) {
        return Err(format!(
            "{path} is a link or a folder: Igris does not write through it"
        ));
    }
    Ok(())
}

/// Refreshes the catalog and commits the new file with it.
fn finish(
    root: &Path,
    machine: &str,
    class: &str,
    path: String,
    reason: String,
) -> Result<Added, String> {
    space::check(root)?;
    let commit = space_sync::commit_paths(
        root,
        machine,
        &[path.clone(), CATALOG.to_owned()],
        &format!("igris: add {class} {path}"),
    )?;
    Ok(Added {
        class: class.to_owned(),
        path,
        reason,
        commit,
    })
}

/// Resolves the reference or recipe `id`: a recipe runs, in its own folder
/// of `cache`, unless its output is already there and right; a reference
/// says where the asset lives and copies nothing.
pub fn resolve(root: &Path, cache: &Path, id: &str) -> Result<Resolved, String> {
    if !is_plain_name(id) {
        return Err(format!("id `{id}` must be a plain name"));
    }
    let entry = space::scan(root)?
        .entries
        .into_iter()
        .find(|entry| {
            matches!(entry.file_type, FileType::Reference | FileType::Recipe)
                && entry.id.as_deref() == Some(id)
        })
        .ok_or_else(|| format!("no reference or recipe `{id}` in the workspace"))?;
    let text = fs::read_to_string(root.join(&entry.path))
        .map_err(|error| format!("cannot read {}: {error}", entry.path))?;
    let table: toml::Table =
        toml::from_str(&text).map_err(|error| format!("{}: {error}", entry.path))?;
    let text_of = |key: &str| table.get(key).and_then(toml::Value::as_str);
    if entry.file_type == FileType::Reference {
        let kind = text_of("kind").unwrap_or_default().to_owned();
        let location = text_of("location").unwrap_or_default().to_owned();
        let here = match (kind.as_str(), location.split_once(':')) {
            ("env", Some((_, name))) => Some(std::env::var_os(name).is_some()),
            _ => None,
        };
        return Ok(Resolved::Pointer {
            kind,
            location,
            here,
        });
    }
    if text_of("kit").is_some() {
        return Err(format!(
            "recipe `{id}` uses a kit; kits arrive with spec 0009"
        ));
    }
    let command: Vec<String> = table
        .get("command")
        .and_then(toml::Value::as_array)
        .map(|parts| {
            parts
                .iter()
                .filter_map(|part| part.as_str().map(str::to_owned))
                .collect()
        })
        .unwrap_or_default();
    let Some(program) = command.first() else {
        return Err(format!("recipe `{id}` has no command"));
    };
    let output = text_of("output").unwrap_or(id).to_owned();
    let plain = !output.contains(['/', '\\'])
        && Path::new(&output)
            .components()
            .all(|part| matches!(part, Component::Normal(_)));
    if !plain || is_secret_like(&output) {
        return Err(format!(
            "recipe `{id}`: output `{output}` must be a plain, non-secret file name"
        ));
    }
    let expected = text_of("sha256").map(str::to_owned);
    let dir = cache.join(id);
    let target = dir.join(&output);
    let linked = |path: &Path| fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink());
    if linked(cache) || linked(&dir) || linked(&target) {
        return Err(format!(
            "recipe `{id}`: a link in {}; Igris neither follows nor reuses it",
            dir.display()
        ));
    }
    // Without a recorded hash nothing can tell a stale copy: run again.
    if let Some(expected) = &expected
        && regular_file(&target)
        && &digest(&target)?.0 == expected
    {
        return Ok(Resolved::Cached {
            path: target,
            ran: false,
        });
    }
    fs::create_dir_all(&dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    // Never a program from the workspace or the cache themselves.
    let trusted = [absolute(root), absolute(cache)];
    let found = program::find_trusted(program, &trusted).ok_or_else(|| {
        format!("recipe `{id}`: `{program}` is not on PATH outside the workspace and the cache")
    })?;
    let status = Command::new(found)
        .args(&command[1..])
        .current_dir(&dir)
        .stdin(Stdio::null())
        .status()
        .map_err(|error| format!("recipe `{id}`: cannot start `{program}`: {error}"))?;
    if !status.success() {
        return Err(format!(
            "recipe `{id}`: `{}` failed ({status})",
            command.join(" ")
        ));
    }
    if !regular_file(&target) {
        return Err(format!(
            "recipe `{id}` ran but did not produce {output} as a plain file"
        ));
    }
    if let Some(expected) = expected {
        let (actual, _) = digest(&target)?;
        if actual != expected {
            return Err(format!(
                "recipe `{id}` produced {output} with sha256 {actual}, not the recorded {expected}; it stays in {} for you to look at",
                dir.display()
            ));
        }
    }
    Ok(Resolved::Cached {
        path: target,
        ran: true,
    })
}

fn absolute(path: &Path) -> PathBuf {
    std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf())
}

fn secret_refusal(name: &str) -> String {
    format!(
        "{name} looks like it holds a secret: Igris never stores or produces it. Keep a reference to where it lives instead: `igris space add {name} --location env:NAME` (or keychain:NAME)"
    )
}

/// `model` for `model.txt`, `env` for `.env`.
fn default_id(name: &str) -> String {
    let bare = name.trim_start_matches('.');
    let stem = match bare.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => bare,
    };
    space::slug(stem)
}

/// The kind of a reference's location, from its scheme. A machine path is
/// refused: a workspace travels to other machines.
fn location_kind(location: &str) -> Result<String, String> {
    let location = location.trim();
    let drive = location.len() >= 2
        && location.as_bytes()[0].is_ascii_alphabetic()
        && location.as_bytes()[1] == b':';
    if location.starts_with(['/', '\\', '~'])
        || drive
        || location.to_ascii_lowercase().starts_with("file:")
    {
        return Err(format!(
            "`{location}` is a machine path: a reference says where the asset lives for every machine (a URL, a drive, env:NAME, keychain:NAME)"
        ));
    }
    if looks_like_secret(location) {
        return Err("a reference holds a location, never a secret value".to_owned());
    }
    let scheme = location
        .split_once(':')
        .map(|(scheme, _)| scheme)
        .filter(|scheme| {
            scheme.len() >= 2
                && scheme
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        })
        .ok_or_else(|| {
            format!(
                "`{location}`: give the location with its kind, such as https://…, s3://…, env:NAME, or keychain:NAME"
            )
        })?
        .to_ascii_lowercase();
    if scheme == "env" {
        let name = &location[4..];
        let valid = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        if !valid {
            return Err(format!("`{location}`: env:NAME needs a variable name"));
        }
    }
    Ok(match scheme.as_str() {
        "http" | "https" => "url".to_owned(),
        _ => scheme,
    })
}

/// `key = "value"` with TOML escaping.
fn line(key: &str, value: &str) -> String {
    format!("{key} = {}\n", toml::Value::String(value.to_owned()))
}

/// The sha256 (hex) and size of a file, read in chunks.
fn digest(path: &Path) -> Result<(String, u64), String> {
    let mut handle =
        fs::File::open(path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut size = 0u64;
    loop {
        let read = handle
            .read(&mut buffer)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
        size += read as u64;
    }
    let hex = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    Ok((hex, size))
}

/// A file, not a link to one.
fn regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::{space, space_sync};
    use crate::domain::space::{FileType, Read, WorkspaceKind};
    use std::fs;
    use std::process::Command;

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    struct Setup {
        _dir: TempDir,
        dir: PathBuf,
        root: PathBuf,
        cache: PathBuf,
    }

    fn setup(name: &str) -> Setup {
        let dir = std::env::temp_dir().join(format!("igris-assets-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        let root = dir.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        space_sync::init_repo(&root).expect("repo");
        Setup {
            _dir: TempDir(dir.clone()),
            cache: dir.join("cache"),
            dir,
            root,
        }
    }

    fn file(s: &Setup, name: &str, bytes: &[u8]) -> PathBuf {
        let path = s.dir.join("outside").join(name);
        fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        fs::write(&path, bytes).expect("write");
        path
    }

    fn typed(s: &Setup, path: &str) -> (FileType, String) {
        let text = fs::read_to_string(s.root.join(path)).expect("read");
        match crate::domain::space::read(path, &text) {
            Read::Typed(entry) => (entry.file_type, text),
            other => panic!("{path}: {other:?}"),
        }
    }

    #[test]
    fn a_small_file_is_stored_as_is() {
        let s = setup("asis");
        let notes = file(&s, "notes.md", b"# Notes\n\nKeep it short.\n");
        let added = add(&s.root, &notes, &Request::default(), "a").expect("add");
        assert_eq!(added.class, "as-is");
        assert_eq!(added.path, "assets/notes.md");
        assert!(added.commit.is_some(), "{added:?}");
        assert_eq!(
            fs::read(s.root.join("assets/notes.md")).expect("copy"),
            fs::read(&notes).expect("source")
        );
    }

    #[test]
    fn a_secret_is_refused_then_kept_as_a_reference() {
        let s = setup("secret");
        let env = file(&s, ".env", b"APP_TOKEN=abc123\n");
        let refused = add(&s.root, &env, &Request::default(), "a").unwrap_err();
        assert!(refused.contains("--location env:"), "{refused}");
        assert!(!s.root.join("assets/.env").exists());

        let hidden = file(
            &s,
            "config.txt",
            b"token = ghp_abcdefghijklmnopqrstuvwxyz0123456789\n",
        );
        assert!(add(&s.root, &hidden, &Request::default(), "a").is_err());

        let request = Request {
            location: Some("env:APP_TOKEN".to_owned()),
            ..Request::default()
        };
        let added = add(&s.root, &env, &request, "a").expect("reference");
        assert_eq!(added.class, "reference");
        let (file_type, text) = typed(&s, &added.path);
        assert_eq!(file_type, FileType::Reference);
        assert!(text.contains("kind = \"env\""), "{text}");
        assert!(!text.contains("abc123"), "{text}");
        assert!(
            !text.contains("sha256"),
            "a secret's hash stays out: {text}"
        );
    }

    #[test]
    fn a_reference_never_holds_a_machine_path() {
        let s = setup("path");
        let big = file(&s, "data.bin", b"data");
        for location in [
            "C:\\data\\data.bin",
            "/home/doni/data.bin",
            "~/data.bin",
            "file:///home/doni/data.bin",
            "data.bin",
        ] {
            let request = Request {
                location: Some(location.to_owned()),
                ..Request::default()
            };
            assert!(
                add(&s.root, &big, &request, "a").is_err(),
                "{location} was accepted"
            );
        }
    }

    #[test]
    fn a_large_file_needs_a_reference_or_a_recipe() {
        let s = setup("large");
        let big = file(&s, "dataset.csv", &vec![b'x'; 2 * 1024 * 1024]);
        let refused = add(&s.root, &big, &Request::default(), "a").unwrap_err();
        assert!(
            refused.contains("--location") && refused.contains("--recipe"),
            "{refused}"
        );
        let request = Request {
            location: Some("https://data.example.com/dataset.csv".to_owned()),
            note: Some("monthly export".to_owned()),
            ..Request::default()
        };
        let added = add(&s.root, &big, &request, "a").expect("reference");
        let (_, text) = typed(&s, &added.path);
        assert!(text.contains("sha256 = "), "{text}");
        assert!(text.contains("size = 2097152"), "{text}");
        assert!(!s.root.join("assets/dataset.csv").exists());
    }

    #[test]
    fn a_recipe_resolves_into_the_cache_and_checks_its_hash() {
        let s = setup("recipe");
        let model = s.dir.join("outside/model.txt");
        fs::create_dir_all(model.parent().expect("parent")).expect("dir");
        let status = Command::new("git")
            .args(["config", "-f"])
            .arg(&model)
            .args(["answer.value", "42"])
            .status()
            .expect("git");
        assert!(status.success());
        let command: Vec<String> = ["git", "config", "-f", "model.txt", "answer.value", "42"]
            .map(str::to_owned)
            .to_vec();
        let request = Request {
            recipe: Some(command),
            ..Request::default()
        };
        let added = add(&s.root, &model, &request, "a").expect("recipe");
        assert_eq!(added.class, "recipe");
        assert_eq!(typed(&s, &added.path).0, FileType::Recipe);

        let first = resolve(&s.root, &s.cache, "model").expect("resolve");
        let Resolved::Cached { path, ran } = first else {
            panic!("{first:?}");
        };
        assert!(ran);
        assert!(path.starts_with(&s.cache), "{}", path.display());
        assert_eq!(
            fs::read(&path).expect("cached"),
            fs::read(&model).expect("model")
        );
        assert!(!s.root.join("assets/model.txt").exists());
        assert_eq!(
            resolve(&s.root, &s.cache, "model").expect("again"),
            Resolved::Cached {
                path: path.clone(),
                ran: false
            }
        );

        // A recipe whose output no longer matches its hash is reported.
        let recipe = s.root.join(&added.path);
        let text = fs::read_to_string(&recipe).expect("recipe");
        fs::write(&recipe, text.replace("\"42\"", "\"43\"")).expect("edit");
        fs::remove_dir_all(&s.cache).expect("clear");
        let mismatch = resolve(&s.root, &s.cache, "model").unwrap_err();
        assert!(mismatch.contains("sha256"), "{mismatch}");
    }

    #[test]
    fn a_linked_destination_is_never_written_through() {
        let s = setup("linked");
        let outside = s.dir.join("outside.md");
        fs::write(&outside, "keep me").expect("outside");
        fs::create_dir_all(s.root.join("assets")).expect("assets");
        #[cfg(unix)]
        let linked =
            std::os::unix::fs::symlink(&outside, s.root.join("assets/coolify.reference.toml"))
                .is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(
            &outside,
            s.root.join("assets/coolify.reference.toml"),
        )
        .is_ok();
        if !linked {
            return; // this machine does not allow links
        }
        let env = s.dir.join(".env");
        fs::write(&env, "TOKEN=x").expect("env");
        let request = Request {
            id: Some("coolify".to_owned()),
            location: Some("env:COOLIFY_TOKEN".to_owned()),
            ..Request::default()
        };
        assert!(add(&s.root, &env, &request, "a").is_err());
        assert_eq!(fs::read_to_string(&outside).expect("outside"), "keep me");
    }

    #[test]
    fn a_recipe_without_a_hash_runs_each_time() {
        let s = setup("unhashed");
        fs::create_dir_all(s.root.join("assets")).expect("assets");
        fs::write(
            s.root.join("assets/conf.recipe.toml"),
            "type = \"recipe\"\nschema = 1\nid = \"conf\"\noutput = \"conf.txt\"\ncommand = [\"git\", \"config\", \"-f\", \"conf.txt\", \"a.b\", \"1\"]\n",
        )
        .expect("recipe");
        for _ in 0..2 {
            let resolved = resolve(&s.root, &s.cache, "conf").expect("resolve");
            assert!(
                matches!(resolved, Resolved::Cached { ran: true, .. }),
                "a copy nothing can check was reused: {resolved:?}"
            );
        }
    }

    #[test]
    fn a_reference_resolves_to_where_it_lives() {
        let s = setup("pointer");
        let env = file(&s, ".env", b"PATH_COPY=1\n");
        let request = Request {
            id: Some("path-var".to_owned()),
            location: Some("env:PATH".to_owned()),
            ..Request::default()
        };
        add(&s.root, &env, &request, "a").expect("reference");
        assert_eq!(
            resolve(&s.root, &s.cache, "path-var").expect("resolve"),
            Resolved::Pointer {
                kind: "env".to_owned(),
                location: "env:PATH".to_owned(),
                here: Some(true),
            }
        );
        assert!(!s.cache.exists(), "a reference copies nothing");
        assert!(resolve(&s.root, &s.cache, "missing").is_err());
    }
}
