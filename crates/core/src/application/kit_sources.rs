//! Kits of other people (spec 0009 K6): a kit published in someone else's
//! workspace, added by that workspace's Git URL and pinned to one version
//! and digest. The workspace is cloned sparsely into the machine's cache,
//! never into a workspace; the pinned files are copied beside it and
//! checked against the digest. Each call fetches the remote first, so a
//! version its publisher revoked is refused at the next fetch; a newer
//! version waits until the person adds it, and runs only once accepted.

use crate::application::{kit_versions, kits, space_sync};
use crate::domain::peer::is_plain_name;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::path::{Path, PathBuf};

/// A kit added from another workspace, as this machine records it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Added {
    /// The name it is called by here.
    pub name: String,
    /// Its name in the other workspace.
    pub kit: String,
    pub url: String,
    pub version: String,
    pub digest: String,
    /// The machine that published it.
    pub publisher: String,
    pub at: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Sources {
    #[serde(default)]
    kits: Vec<Added>,
}

/// Where this machine records the kits it added: beside the registry.
pub fn path(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("kit-sources.json")
}

/// The kits this machine added.
pub fn load(registry_path: &Path) -> Vec<Added> {
    fs::read_to_string(path(registry_path))
        .ok()
        .and_then(|text| serde_json::from_str::<Sources>(&text).ok())
        .map(|sources| sources.kits)
        .unwrap_or_default()
}

fn save(registry_path: &Path, kits: Vec<Added>) -> Result<(), String> {
    let file = path(registry_path);
    let text =
        serde_json::to_string_pretty(&Sources { kits }).map_err(|error| error.to_string())?;
    fs::write(&file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))
}

/// The key under which a person accepts the kits added from `url`.
pub fn source(added: &Added) -> PathBuf {
    PathBuf::from(format!("added:{}", added.url))
}

/// The sparse clone of the workspace at `url`, under `cache` (`kits/` of
/// the machine's cache).
fn clone_dir(cache: &Path, url: &str) -> PathBuf {
    let hash = Sha256::digest(url.as_bytes());
    let hex: String = hash.iter().take(8).map(|b| format!("{b:02x}")).collect();
    cache.join(".sources").join(hex)
}

/// The checked copy of an added kit's pinned version.
pub fn copy_dir(cache: &Path, added: &Added) -> PathBuf {
    let hex = added.digest.trim_start_matches("sha256:");
    cache
        .join(".added")
        .join(&added.name)
        .join(&hex[..hex.len().min(16)])
        .join("kit")
}

/// Whether the pinned copy is on this machine.
pub fn is_here(cache: &Path, added: &Added) -> bool {
    let copy = copy_dir(cache, added);
    copy.parent()
        .map(|folder| folder.join("ready"))
        .and_then(|ready| fs::read_to_string(ready).ok())
        .is_some_and(|text| text == added.digest)
}

/// Adds the kit `kit` published in the workspace at `url`, pinned to
/// `version` (its latest unrevoked one when `None`), called `alias` here
/// (its own name when `None`). Adding it again pins another version.
pub fn add(
    registry_path: &Path,
    cache: &Path,
    url: &str,
    kit: &str,
    version: Option<&str>,
    alias: Option<&str>,
) -> Result<Added, String> {
    let name = alias.unwrap_or(kit);
    if !is_plain_name(kit) || !is_plain_name(name) {
        return Err("kit names are plain names".to_owned());
    }
    if holds_password(url) {
        return Err(
            "the URL holds a password: Igris never keeps credentials; use the remote's own authentication"
                .to_owned(),
        );
    }
    let clone = clone_dir(cache, url);
    update(&clone, url)?;
    let versions = kit_versions::load(&clone, kit)?;
    let published = match version {
        Some(version) => versions
            .version(version)
            .ok_or_else(|| format!("kit `{kit}` has no published version {version} there"))?,
        None => versions
            .versions
            .iter()
            .rev()
            .find(|item| item.revoked.is_none())
            .ok_or_else(|| format!("kit `{kit}` has no published version there"))?,
    };
    if published.revoked.is_some() {
        return Err(format!(
            "version {} of kit `{kit}` is revoked by its publisher",
            published.version
        ));
    }
    let added = Added {
        name: name.to_owned(),
        kit: kit.to_owned(),
        url: url.to_owned(),
        version: published.version.clone(),
        digest: published.digest.clone(),
        publisher: published.machine.clone(),
        at: published.at.clone(),
    };
    copy_pinned(cache, &clone, &added)?;
    let mut kits: Vec<Added> = load(registry_path)
        .into_iter()
        .filter(|known| known.name != added.name)
        .collect();
    kits.push(added.clone());
    save(registry_path, kits)?;
    Ok(added)
}

/// Forgets the added kit `name` and removes its copies.
pub fn remove(registry_path: &Path, cache: &Path, name: &str) -> Result<Added, String> {
    let mut kits = load(registry_path);
    let at = kits
        .iter()
        .position(|known| known.name == name)
        .ok_or_else(|| format!("no added kit `{name}`"))?;
    let added = kits.remove(at);
    save(registry_path, kits)?;
    let _ = fs::remove_dir_all(cache.join(".added").join(name));
    Ok(added)
}

/// The added kit `name` and its checked copy, after fetching its
/// workspace: `None` when no kit by that name was added. A pinned version
/// its publisher revoked is refused and its copy removed; when the remote
/// does not answer, the copy already here is used.
pub fn check(
    registry_path: &Path,
    cache: &Path,
    name: &str,
) -> Result<Option<(Added, PathBuf)>, String> {
    let Some(added) = load(registry_path)
        .into_iter()
        .find(|known| known.name == name)
    else {
        return Ok(None);
    };
    let clone = clone_dir(cache, &added.url);
    let fetched = update(&clone, &added.url).is_ok();
    if fetched {
        let standing = kit_versions::load(&clone, &added.kit)?
            .version(&added.version)
            .map(|item| item.revoked.is_none() && item.digest == added.digest);
        if standing != Some(true) {
            let _ = fs::remove_dir_all(cache.join(".added").join(name));
            return Err(format!(
                "version {} of kit `{name}` was revoked by its publisher; its copy here was removed. `igris kit add {} {}` takes its current version",
                added.version, added.url, added.kit
            ));
        }
    }
    if !is_here(cache, &added) {
        if !fetched {
            return Err(format!(
                "kit `{name}` is not on this machine and its workspace did not answer"
            ));
        }
        copy_pinned(cache, &clone, &added)?;
    }
    let copy = copy_dir(cache, &added);
    Ok(Some((added, copy)))
}

/// Clones the workspace at `url` into `clone`, or brings it up to date.
fn update(clone: &Path, url: &str) -> Result<(), String> {
    if clone.join(".git").is_dir() {
        space_sync::background_fetch(clone).map(|_| ())
    } else {
        let _ = fs::remove_dir_all(clone);
        space_sync::clone(url, clone)
    }
}

/// Copies the pinned version's files from the clone, when they are that
/// version; refused otherwise, so only what was published runs.
fn copy_pinned(cache: &Path, clone: &Path, added: &Added) -> Result<(), String> {
    let relative = format!("kits/{}", added.kit);
    space_sync::fetch(clone, std::slice::from_ref(&relative))?;
    let source = clone.join(&relative);
    if kits::digest(&source)? != added.digest {
        return Err(format!(
            "the files of kit `{}` there are not version {}: its publisher changed them since; add its current version",
            added.kit, added.version
        ));
    }
    let copy = copy_dir(cache, added);
    let folder = copy.parent().ok_or("no folder")?.to_path_buf();
    let _ = fs::remove_dir_all(cache.join(".added").join(&added.name));
    for file in kits::files(&source)? {
        let target = copy.join(&file);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        fs::copy(source.join(&file), &target)
            .map_err(|error| format!("cannot copy {file}: {error}"))?;
    }
    if kits::digest(&copy)? != added.digest {
        let _ = fs::remove_dir_all(&folder);
        return Err(format!(
            "the copy of kit `{}` does not match its digest",
            added.name
        ));
    }
    fs::write(folder.join("ready"), &added.digest).map_err(|error| error.to_string())
}

/// Whether `url` carries a password (`scheme://user:password@host`).
pub(crate) fn holds_password(url: &str) -> bool {
    url.split_once("://")
        .map(|(_, rest)| rest.split('/').next().unwrap_or_default())
        .and_then(|authority| authority.rsplit_once('@'))
        .is_some_and(|(credentials, _)| credentials.contains(':'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::space;
    use crate::domain::kit::RuntimeKind;
    use crate::domain::space::WorkspaceKind;
    use std::process::Command;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("igris-kit-sources-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch");
        Scratch(dir)
    }

    /// Someone else's workspace with a remote; its URL.
    fn publisher(dir: &Path) -> (PathBuf, String) {
        let remote = dir.join("remote.git");
        let status = Command::new("git")
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&remote)
            .status()
            .expect("git");
        assert!(status.success());
        Command::new("git")
            .arg("-C")
            .arg(&remote)
            .args(["config", "uploadpack.allowFilter", "true"])
            .status()
            .expect("git");
        let url = remote.display().to_string().replace('\\', "/");
        let root = dir.join("theirs");
        space::init(&root, WorkspaceKind::Personal, "Ada").expect("init");
        space_sync::set_remote(&root, &url).expect("remote");
        space_sync::sync(&root, "ada-laptop").expect("first sync");
        (root, url)
    }

    fn set_version(root: &Path, version: &str) {
        let manifest = root.join("kits/fmt/kit.toml");
        let text = fs::read_to_string(&manifest).expect("manifest");
        let text = text
            .lines()
            .map(|line| {
                if line.starts_with("version = ") {
                    format!("version = \"{version}\"")
                } else {
                    line.to_owned()
                }
            })
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&manifest, text + "\n").expect("version");
        fs::write(root.join("kits/fmt/main.sh"), format!("echo {version}\n")).expect("script");
    }

    #[test]
    fn another_persons_kit_is_pinned_follows_its_revocation_and_never_drifts() {
        let dir = scratch("pinned");
        let (theirs, url) = publisher(&dir.0);
        kits::new(&theirs, "fmt", RuntimeKind::None).expect("kit");
        kit_versions::publish(&theirs, "fmt", "ada-laptop", None).expect("publish");
        let registry = dir.0.join("me/registry.toml");
        fs::create_dir_all(registry.parent().expect("dir")).expect("dir");
        let cache = dir.0.join("me/cache/kits");

        let added = add(&registry, &cache, &url, "fmt", None, Some("ada-fmt")).expect("add");
        assert_eq!(added.version, "0.1.0");
        assert_eq!(added.publisher, "ada-laptop");
        assert_eq!(load(&registry), std::slice::from_ref(&added));
        let (_, copy) = check(&registry, &cache, "ada-fmt")
            .expect("check")
            .expect("added");
        assert_eq!(kits::digest(&copy).expect("digest"), added.digest);
        assert!(check(&registry, &cache, "fmt").expect("other").is_none());

        // A newer version waits until the person adds it.
        set_version(&theirs, "0.2.0");
        kit_versions::publish(&theirs, "fmt", "ada-laptop", None).expect("publish");
        let (still, _) = check(&registry, &cache, "ada-fmt")
            .expect("check")
            .expect("added");
        assert_eq!(still.version, "0.1.0");
        let newer = add(&registry, &cache, &url, "fmt", None, Some("ada-fmt")).expect("again");
        assert_eq!(newer.version, "0.2.0");
        assert_eq!(load(&registry).len(), 1);

        // An older version's files are gone from the remote: not copied.
        let old = add(&registry, &cache, &url, "fmt", Some("0.1.0"), Some("old"));
        assert!(old.is_err(), "{old:?}");

        kit_versions::revoke(&theirs, "fmt", Some("0.2.0"), "ada-laptop").expect("revoke");
        let refused = check(&registry, &cache, "ada-fmt").expect_err("revoked");
        assert!(refused.contains("revoked"), "{refused}");
        assert!(
            !cache.join(".added/ada-fmt").exists(),
            "its copy is removed"
        );

        remove(&registry, &cache, "ada-fmt").expect("remove");
        assert!(load(&registry).is_empty());
    }

    #[test]
    fn a_url_with_a_password_is_refused() {
        let dir = scratch("password");
        let registry = dir.0.join("registry.toml");
        let refused = add(
            &registry,
            &dir.0.join("cache"),
            "https://ada:hunter2@example.com/ws.git",
            "fmt",
            None,
            None,
        )
        .expect_err("password");
        assert!(refused.contains("password"), "{refused}");
        assert!(holds_password("https://u:p@h/x"));
        assert!(!holds_password("https://u@h/x"));
        assert!(!holds_password("git@github.com:ada/ws.git"));
    }
}
