//! Published versions of the workspace's kits (spec 0009 K3): each one's
//! digest, the machine and session that published it, and its revocation,
//! in `kits/<name>.versions.json`, which every machine of the workspace
//! holds.

use crate::adapters::clock;
use crate::application::{kits, space_sync};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// One published version of a kit.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Published {
    pub version: String,
    pub digest: String,
    /// The machine that published it.
    pub machine: String,
    /// The task or session that published it, when an agent did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    pub at: String,
    /// When it was revoked; a revoked version never runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revoked: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Versions {
    #[serde(default)]
    pub versions: Vec<Published>,
}

/// Where a kit stands against its published versions.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Standing {
    /// This content is a published, unrevoked version.
    Published,
    /// This content was never published.
    Draft,
    /// This content is a revoked version.
    Revoked,
}

impl Versions {
    pub fn standing(&self, digest: &str) -> Standing {
        match self.versions.iter().find(|item| item.digest == digest) {
            Some(item) if item.revoked.is_some() => Standing::Revoked,
            Some(_) => Standing::Published,
            None => Standing::Draft,
        }
    }

    /// The published record of `version`, if any.
    pub fn version(&self, version: &str) -> Option<&Published> {
        self.versions.iter().find(|item| item.version == version)
    }
}

/// `kits/<name>.versions.json` in the workspace.
pub fn path(root: &Path, name: &str) -> PathBuf {
    root.join("kits").join(format!("{name}.versions.json"))
}

fn relative(name: &str) -> String {
    format!("kits/{name}.versions.json")
}

pub fn load(root: &Path, name: &str) -> Result<Versions, String> {
    let file = path(root, name);
    if !file.exists() {
        return Ok(Versions::default());
    }
    if !fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file()) {
        return Err(format!("{} is not a regular file", file.display()));
    }
    let text = fs::read_to_string(&file)
        .map_err(|error| format!("cannot read {}: {error}", file.display()))?;
    serde_json::from_str(&text).map_err(|error| format!("invalid {}: {error}", file.display()))
}

fn save(root: &Path, name: &str, versions: &Versions) -> Result<(), String> {
    let file = path(root, name);
    let text = serde_json::to_string_pretty(versions).map_err(|error| error.to_string())?;
    fs::write(&file, format!("{text}\n"))
        .map_err(|error| format!("cannot write {}: {error}", file.display()))
}

/// What a publication did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Publication {
    pub published: Published,
    /// `false` when this version was already published with this content.
    pub new: bool,
    pub notes: Vec<String>,
}

/// Publishes the workspace kit `name` as its manifest's version: checks
/// it, refuses files that must not leave the machine, records the digest
/// and publisher, commits that alone, and pushes.
pub fn publish(
    root: &Path,
    name: &str,
    machine: &str,
    session: Option<&str>,
) -> Result<Publication, String> {
    let detail = kits::show(name, Some(root), None)?;
    if detail.origin != kits::WORKSPACE {
        return Err(format!("kit `{name}` is not in the workspace"));
    }
    let manifest = match (&detail.manifest, detail.problems.is_empty()) {
        (Some(manifest), true) => manifest,
        _ => {
            return Err(format!(
                "kit `{name}` has problems: {}",
                detail.problems.join("; ")
            ));
        }
    };
    let lazy: Vec<String> = space_sync::lazy_paths(root)
        .into_iter()
        .filter(|path| path.starts_with(&format!("kits/{name}/")))
        .collect();
    if !lazy.is_empty() {
        return Err(format!(
            "kit `{name}` is not all on this machine ({}); fetch it with `igris space fetch kits/{name}` first",
            lazy.join(", ")
        ));
    }
    let files = kits::files(&detail.path)?;
    let refused: Vec<String> = files
        .iter()
        .filter_map(|file| {
            let path = format!("kits/{name}/{file}");
            space_sync::refusal_reason(root, &path).map(|reason| format!("{file}: {reason}"))
        })
        .collect();
    if !refused.is_empty() {
        return Err(format!(
            "kit `{name}` cannot be published: {}",
            refused.join("; ")
        ));
    }
    let digest = detail.digest.clone().ok_or_else(|| {
        format!("kit `{name}` has no digest: a file in it is a link or unreadable")
    })?;
    let mut versions = load(root, name)?;
    if let Some(existing) = versions.version(&manifest.version) {
        if existing.digest == digest {
            return Ok(Publication {
                published: existing.clone(),
                new: false,
                notes: vec![format!("version {} is already published", manifest.version)],
            });
        }
        return Err(format!(
            "version {} of `{name}` is already published with other content: raise `version` in kit.toml",
            manifest.version
        ));
    }
    if let Some(same) = versions.versions.iter().find(|item| item.digest == digest) {
        return Err(format!(
            "this content of `{name}` is already published as version {}",
            same.version
        ));
    }
    let published = Published {
        version: manifest.version.clone(),
        digest,
        machine: machine.to_owned(),
        session: session.map(str::to_owned),
        at: clock::now(),
        revoked: None,
    };
    versions.versions.push(published.clone());
    save(root, name, &versions)?;
    let mut paths: Vec<String> = files
        .iter()
        .map(|file| format!("kits/{name}/{file}"))
        .collect();
    paths.push(relative(name));
    let message = format!(
        "igris: publish kit {name} {} from {machine}",
        published.version
    );
    space_sync::commit_paths(root, machine, &paths, &message)?;
    let report = space_sync::share(root, machine)?;
    Ok(Publication {
        published,
        new: true,
        notes: report.notes,
    })
}

/// Revokes `version` of the kit `name`, or every version, then commits
/// and pushes: machines refuse it after their next fetch. Answers the
/// versions revoked now.
pub fn revoke(
    root: &Path,
    name: &str,
    version: Option<&str>,
    machine: &str,
) -> Result<(Vec<Published>, Vec<String>), String> {
    let mut versions = load(root, name)?;
    if versions.versions.is_empty() {
        return Err(format!("kit `{name}` has no published version"));
    }
    if let Some(version) = version
        && versions.version(version).is_none()
    {
        return Err(format!("kit `{name}` has no published version {version}"));
    }
    let now = clock::now();
    let mut revoked = Vec::new();
    for item in &mut versions.versions {
        if item.revoked.is_none() && version.is_none_or(|version| item.version == version) {
            item.revoked = Some(now.clone());
            revoked.push(item.clone());
        }
    }
    if revoked.is_empty() {
        return Ok((revoked, vec!["already revoked".to_owned()]));
    }
    save(root, name, &versions)?;
    let what = version.map_or("every version".to_owned(), |version| version.to_owned());
    let message = format!("igris: revoke kit {name} {what} from {machine}");
    space_sync::commit_paths(root, machine, &[relative(name)], &message)?;
    let report = space_sync::share(root, machine)?;
    Ok((revoked, report.notes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::space;
    use crate::domain::kit::RuntimeKind;
    use crate::domain::space::WorkspaceKind;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn workspace(name: &str) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("igris-kit-versions-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        space::init(&dir, WorkspaceKind::Personal, "Doni").expect("init");
        space_sync::init_repo(&dir).expect("git");
        space_sync::sync(&dir, "laptop").expect("first commit");
        Scratch(dir)
    }

    #[test]
    fn a_published_version_records_its_digest_and_a_change_is_a_draft() {
        let scratch = workspace("publish");
        let root = &scratch.0;
        kits::new(root, "fmt", RuntimeKind::None).expect("kit");
        let publication = publish(root, "fmt", "laptop", Some("t-1")).expect("publish");
        assert!(publication.new);
        assert_eq!(publication.published.version, "0.1.0");
        assert_eq!(publication.published.session.as_deref(), Some("t-1"));
        let versions = load(root, "fmt").expect("versions");
        let digest = kits::digest(&root.join("kits/fmt")).expect("digest");
        assert_eq!(versions.standing(&digest), Standing::Published);
        assert!(
            space_sync::uncommitted(root, &[relative("fmt")])
                .expect("status")
                .is_empty(),
            "the publication was not committed"
        );
        let problems = space::check(root).expect("check").problems;
        assert!(problems.is_empty(), "{problems:?}");
        // Publishing again changes nothing; changed content needs a new version.
        assert!(!publish(root, "fmt", "laptop", None).expect("again").new);
        fs::write(root.join("kits/fmt/main.sh"), "echo changed\n").expect("change");
        let changed = kits::digest(&root.join("kits/fmt")).expect("digest");
        assert_eq!(versions.standing(&changed), Standing::Draft);
        let refused = publish(root, "fmt", "laptop", None).expect_err("same version");
        assert!(refused.contains("raise `version`"), "{refused}");
    }

    #[test]
    fn secret_like_files_are_never_published() {
        let scratch = workspace("secret");
        let root = &scratch.0;
        kits::new(root, "deploy", RuntimeKind::None).expect("kit");
        fs::write(root.join("kits/deploy/.env"), "TOKEN=x\n").expect("env");
        let refused = publish(root, "deploy", "laptop", None).expect_err("secret");
        assert!(refused.contains(".env"), "{refused}");
        fs::remove_file(root.join("kits/deploy/.env")).expect("remove");
        fs::write(
            root.join("kits/deploy/main.sh"),
            "curl -H 'Authorization: Bearer ghp_abcdefghijklmnopqrstuvwxyz0123456789'\n",
        )
        .expect("token");
        assert!(
            publish(root, "deploy", "laptop", None).is_err(),
            "a token in a script"
        );
        assert_eq!(load(root, "deploy").expect("versions"), Versions::default());
    }

    #[test]
    fn a_revoked_version_stands_revoked() {
        let scratch = workspace("revoke");
        let root = &scratch.0;
        kits::new(root, "fmt", RuntimeKind::None).expect("kit");
        publish(root, "fmt", "laptop", None).expect("publish");
        let digest = kits::digest(&root.join("kits/fmt")).expect("digest");
        assert!(revoke(root, "fmt", Some("9.9.9"), "laptop").is_err());
        let (revoked, _) = revoke(root, "fmt", None, "laptop").expect("revoke");
        assert_eq!(revoked.len(), 1);
        assert_eq!(
            load(root, "fmt").expect("versions").standing(&digest),
            Standing::Revoked
        );
        assert!(
            revoke(root, "fmt", None, "laptop")
                .expect("again")
                .0
                .is_empty()
        );
    }
}
