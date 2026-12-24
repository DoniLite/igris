//! Kits found in the workspace (`kits/<name>/`) and in the current
//! project (`.igris/kits/<name>/`), and their content digests (spec 0009).
//! Kits come from those two folders only, never through links.
use crate::domain::kit::{self, Manifest, RuntimeKind};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize)]
pub struct KitSummary {
    pub name: String,
    pub version: Option<String>,
    pub description: Option<String>,
    pub runtime: Option<RuntimeKind>,
    pub functions: Vec<kit::Function>,
    pub origin: String,
    pub path: PathBuf,
    pub problems: Vec<String>,
    /// For a workspace kit: whether its manifest's version is published,
    /// a draft, or revoked; the files are checked against the digest when
    /// it is called.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub standing: Option<crate::application::kit_versions::Standing>,
    /// Whether all its files are on this machine; a kit left on the remote
    /// is fetched when it is called.
    pub here: bool,
    /// For a kit an organization shares: who offers it, which machine
    /// published it, and when (spec 0009 K6).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub shared_by: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct KitDetail {
    pub manifest: Option<Manifest>,
    pub digest: Option<String>,
    pub origin: String,
    pub path: PathBuf,
    pub problems: Vec<String>,
}

/// `sha256:<hex>` of every file of the kit folder: path and content, in
/// path order; `.git` is left out and a symbolic link is an error.
pub fn digest(kit_dir: &Path) -> Result<String, String> {
    let mut files = Vec::new();
    collect(kit_dir, kit_dir, &mut files)?;
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let mut hash = Sha256::new();
    for (relative, path) in files {
        let bytes = relative.as_bytes();
        hash.update((bytes.len() as u64).to_be_bytes());
        hash.update(bytes);
        let file =
            fs::File::open(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        let length = file.metadata().map_err(|e| e.to_string())?.len();
        hash.update(length.to_be_bytes());
        // Exactly the recorded length, so a file growing while it is read
        // cannot make two contents hash alike.
        let mut file = file.take(length);
        let mut buffer = [0u8; 64 * 1024];
        loop {
            let count = file
                .read(&mut buffer)
                .map_err(|e| format!("cannot read {}: {e}", path.display()))?;
            if count == 0 {
                break;
            }
            hash.update(&buffer[..count]);
        }
    }
    Ok(format!("sha256:{:x}", hash.finalize()))
}

/// The kit's files, relative with `/`, in path order; `.git` is left out
/// and a symbolic link is an error.
pub fn files(kit_dir: &Path) -> Result<Vec<String>, String> {
    let mut files = Vec::new();
    collect(kit_dir, kit_dir, &mut files)?;
    let mut names: Vec<String> = files.into_iter().map(|(relative, _)| relative).collect();
    names.sort();
    Ok(names)
}

fn collect(root: &Path, dir: &Path, files: &mut Vec<(String, PathBuf)>) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| format!("cannot read {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let ty = entry.file_type().map_err(|e| e.to_string())?;
        let rel = path.strip_prefix(root).map_err(|e| e.to_string())?;
        if ty.is_symlink() {
            return Err(format!("kit contains symbolic link: {}", rel.display()));
        }
        if ty.is_dir() {
            if entry.file_name() != ".git" {
                collect(root, &path, files)?;
            }
        } else if ty.is_file() {
            files.push((rel.to_string_lossy().replace('\\', "/"), path));
        }
    }
    Ok(())
}

/// Where a kit comes from.
pub const WORKSPACE: &str = "workspace";
pub const PROJECT: &str = "project";
/// A kit an organization's share offers to the current project (spec 0009 K6).
pub const ORGANIZATION: &str = "organization";
/// A kit added from another person's workspace, pinned (spec 0009 K6).
pub const ADDED: &str = "added";

/// The key under which a person accepts the kits of `organization`.
pub fn organization_source(organization: &str) -> PathBuf {
    PathBuf::from(format!("organization:{organization}"))
}

/// `dir` when it is a real folder, not a link to one.
fn real_dir(dir: &Path) -> bool {
    fs::symlink_metadata(dir).is_ok_and(|metadata| metadata.is_dir())
}

/// Every kit of the workspace, then of the project checkout, by name; an
/// invalid kit is listed with its problems.
pub fn list(workspace_root: Option<&Path>, project_checkout: Option<&Path>) -> Vec<KitSummary> {
    let mut result = Vec::new();
    let bases = [
        workspace_root.map(|root| (vec![root.join("kits")], WORKSPACE)),
        project_checkout.map(|root| (vec![root.join(".igris"), root.join(".igris/kits")], PROJECT)),
    ];
    for (chain, origin) in bases.into_iter().flatten() {
        if !chain.iter().all(|dir| real_dir(dir)) {
            continue;
        }
        let Some(base) = chain.last() else { continue };
        let Ok(entries) = fs::read_dir(base) else {
            continue;
        };
        for entry in entries.flatten() {
            let folder = entry.path();
            if !entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                continue;
            }
            let path = folder.join("kit.toml");
            let Ok(metadata) = fs::symlink_metadata(&path) else {
                continue;
            };
            let name = entry.file_name().to_string_lossy().to_string();
            let mut summary = KitSummary {
                name: name.clone(),
                version: None,
                description: None,
                runtime: None,
                functions: Vec::new(),
                origin: origin.to_owned(),
                path: folder.clone(),
                problems: Vec::new(),
                standing: None,
                here: true,
                shared_by: None,
            };
            if !metadata.is_file() {
                summary
                    .problems
                    .push("kit.toml is not a regular file".to_owned());
                result.push(summary);
                continue;
            }
            match fs::read_to_string(&path) {
                Ok(text) => match kit::validate(&text) {
                    Ok(manifest) => {
                        if manifest.name != name {
                            summary.problems.push(format!(
                                "manifest name `{}` does not match folder `{name}`",
                                manifest.name
                            ));
                        }
                        summary.version = Some(manifest.version.clone());
                        summary.description = Some(manifest.description.clone());
                        summary.runtime = Some(manifest.runtime.kind);
                        summary.functions = manifest.functions.clone();
                    }
                    Err(problems) => summary.problems = problems,
                },
                Err(e) => summary.problems.push(format!("cannot read kit.toml: {e}")),
            }
            result.push(summary);
        }
    }
    if let Some(root) = workspace_root {
        let lazy = crate::application::space_sync::lazy_paths(root);
        for summary in result.iter_mut().filter(|kit| kit.origin == WORKSPACE) {
            let prefix = format!("kits/{}/", summary.name);
            summary.here = !lazy.iter().any(|path| path.starts_with(&prefix));
            if let (Some(version), Ok(versions)) = (
                &summary.version,
                crate::application::kit_versions::load(root, &summary.name),
            ) {
                use crate::application::kit_versions::Standing;
                summary.standing = Some(match versions.version(version) {
                    Some(item) if item.revoked.is_some() => Standing::Revoked,
                    Some(_) => Standing::Published,
                    None => Standing::Draft,
                });
            }
        }
    }
    // Workspace kits first for a name both hold.
    result.sort_by(|a, b| {
        a.name
            .cmp(&b.name)
            .then((a.origin == PROJECT).cmp(&(b.origin == PROJECT)))
    });
    result
}

/// One kit by name, the workspace's before the project's.
pub fn show(
    name: &str,
    workspace_root: Option<&Path>,
    project_checkout: Option<&Path>,
) -> Result<KitDetail, String> {
    let item = list(workspace_root, project_checkout)
        .into_iter()
        .find(|kit| kit.name == name)
        .ok_or_else(|| format!("kit `{name}` was not found"))?;
    let path = item.path.join("kit.toml");
    let text =
        fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    let (manifest, problems) = match kit::validate(&text) {
        Ok(m) => (Some(m), item.problems),
        Err(p) => (None, p),
    };
    let digest = digest(&item.path).ok();
    Ok(KitDetail {
        manifest,
        digest,
        origin: item.origin,
        path: item.path,
        problems,
    })
}

/// A starter kit in `kits/<name>/` of the workspace: a manifest and a
/// script that reads its parameters as JSON on standard input.
pub fn new(
    workspace_root: &Path,
    name: &str,
    runtime_kind: RuntimeKind,
) -> Result<PathBuf, String> {
    if !crate::domain::peer::is_plain_name(name) {
        return Err("kit name must be a plain name".to_owned());
    }
    let dir = workspace_root.join("kits").join(name);
    if dir.exists() {
        return Err(format!("kit folder already exists: {}", dir.display()));
    }
    fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    let (function, script) = match runtime_kind {
        RuntimeKind::None => ("run", "main.sh"),
        RuntimeKind::Mise | RuntimeKind::Docker => ("run", "main.py"),
    };
    let mut manifest = format!(
        "type = \"kit\"\nschema = 1\nname = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"Say what this kit does, for the agents that list it.\"\norganizations = [\"*\"]\n\n[runtime]\nkind = \"{}\"\n",
        runtime_kind.name()
    );
    let executable = match runtime_kind {
        RuntimeKind::Docker => {
            manifest.push_str("build = \"Dockerfile\"\n");
            "python3"
        }
        RuntimeKind::Mise => {
            manifest.push_str("tools = { python = \"3.12\" }\n");
            "python"
        }
        RuntimeKind::None => "sh",
    };
    manifest.push_str(&format!(
        "\n[[functions]]\nname = \"{function}\"\ndescription = \"Say what this function does and what it answers.\"\nrun = [\"{executable}\", \"{{kit}}/{script}\"]\ninput = \"json\"\nparameters = {{ type = \"object\", properties = {{ text = {{ type = \"string\" }} }} }}\ntime_limit = 60\n"
    ));
    let source = if runtime_kind == RuntimeKind::None {
        "#!/bin/sh\nprintf '%s\\n' '{\\\"ok\\\":true}'\n"
    } else {
        "import json\nimport sys\n\nrequest = json.load(sys.stdin)\nprint(json.dumps({\"ok\": True, \"input\": request}))\n"
    };
    fs::write(dir.join("kit.toml"), manifest).map_err(|e| e.to_string())?;
    fs::File::create(dir.join(script))
        .and_then(|mut f| f.write_all(source.as_bytes()))
        .map_err(|e| e.to_string())?;
    if runtime_kind == RuntimeKind::Docker {
        // The kit's files are mounted read-only at /kit when a function
        // runs, so the image holds only the tools; pin the base by digest.
        fs::write(
            dir.join("Dockerfile"),
            "# Tools only: the kit is mounted read-only at /kit. Pin the base by digest.\nFROM python:3.12-slim\n",
        )
        .map_err(|e| e.to_string())?;
    }
    Ok(dir)
}

/// Where this machine records the project kit versions the person
/// accepted: beside the registry.
pub fn accepted_path(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("kits-accepted.json")
}

/// Whether the person accepted this version (`digest`) of the project
/// kit `name` from `checkout`.
pub fn is_accepted(file: &Path, checkout: &Path, name: &str, digest: &str) -> bool {
    load_accepted(file).contains(&accepted_key(checkout, name, digest))
}

/// Records that the person accepted this version of a project kit.
pub fn accept(file: &Path, checkout: &Path, name: &str, digest: &str) -> Result<(), String> {
    let mut accepted = load_accepted(file);
    let key = accepted_key(checkout, name, digest);
    if !accepted.contains(&key) {
        accepted.push(key);
    }
    let text = serde_json::to_string_pretty(&accepted).map_err(|error| error.to_string())?;
    fs::write(file, text).map_err(|error| format!("cannot write {}: {error}", file.display()))
}

fn accepted_key(checkout: &Path, name: &str, digest: &str) -> String {
    format!("{}|{name}|{digest}", checkout.display())
}

fn load_accepted(file: &Path) -> Vec<String> {
    fs::read_to_string(file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("igris-kits-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch");
        Scratch(dir)
    }

    fn manifest(name: &str) -> String {
        format!(
            "type = \"kit\"\nschema = 1\nname = \"{name}\"\nversion = \"0.1.0\"\ndescription = \"A kit.\"\n[runtime]\nkind = \"none\"\n[[functions]]\nname = \"run\"\nrun = [\"sh\", \"main.sh\"]\n"
        )
    }

    fn write_kit(base: &Path, folder: &str, text: &str) -> PathBuf {
        let dir = base.join(folder);
        fs::create_dir_all(&dir).expect("kit");
        fs::write(dir.join("kit.toml"), text).expect("manifest");
        fs::write(dir.join("main.sh"), "echo ok\n").expect("script");
        dir
    }

    #[test]
    fn the_digest_follows_names_and_contents_not_folder_order() {
        let scratch = scratch("digest");
        let kit = write_kit(&scratch.0, "a", &manifest("a"));
        let first = digest(&kit).expect("digest");
        assert!(first.starts_with("sha256:") && first.len() == 71, "{first}");
        assert_eq!(digest(&kit).expect("again"), first);
        fs::create_dir_all(kit.join(".git")).expect("git");
        fs::write(kit.join(".git/HEAD"), "ref").expect("head");
        assert_eq!(digest(&kit).expect("git skipped"), first, ".git counted");
        fs::write(kit.join("main.sh"), "echo changed\n").expect("change");
        assert_ne!(digest(&kit).expect("changed"), first);
        fs::write(kit.join("main.sh"), "echo ok\n").expect("back");
        fs::rename(kit.join("main.sh"), kit.join("other.sh")).expect("rename");
        assert_ne!(
            digest(&kit).expect("renamed"),
            first,
            "a renamed file kept the digest"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_a_kit_has_no_digest_and_a_linked_kit_is_not_listed() {
        let scratch = scratch("links");
        let kits = scratch.0.join("space/kits");
        let kit = write_kit(&kits, "a", &manifest("a"));
        std::os::unix::fs::symlink("/etc/hostname", kit.join("host")).expect("link");
        assert!(digest(&kit).is_err());
        let outside = write_kit(&scratch.0, "outside", &manifest("b"));
        std::os::unix::fs::symlink(&outside, kits.join("b")).expect("linked kit");
        let elsewhere = scratch.0.join("elsewhere");
        write_kit(&elsewhere, "c", &manifest("c"));
        let checkout = scratch.0.join("checkout");
        fs::create_dir_all(&checkout).expect("checkout");
        std::os::unix::fs::symlink(&elsewhere, checkout.join(".igris")).expect("linked .igris");
        let names: Vec<String> = list(Some(&scratch.0.join("space")), Some(&checkout))
            .into_iter()
            .map(|kit| kit.name)
            .collect();
        assert_eq!(names, ["a"]);
    }

    #[test]
    fn kits_come_from_the_workspace_and_the_project_with_their_problems() {
        let scratch = scratch("list");
        let space = scratch.0.join("space");
        let checkout = scratch.0.join("checkout");
        write_kit(&space.join("kits"), "fmt", &manifest("fmt"));
        write_kit(&space.join("kits"), "moved", &manifest("other"));
        write_kit(
            &space.join("kits"),
            "broken",
            "type = \"kit\"\nschema = 1\nname = \"broken\"\n",
        );
        write_kit(&checkout.join(".igris/kits"), "fmt", &manifest("fmt"));
        write_kit(&checkout.join("kits"), "stray", &manifest("stray"));
        let found = list(Some(&space), Some(&checkout));
        let seen: Vec<(&str, &str, bool)> = found
            .iter()
            .map(|kit| {
                (
                    kit.name.as_str(),
                    kit.origin.as_str(),
                    kit.problems.is_empty(),
                )
            })
            .collect();
        assert_eq!(
            seen,
            [
                ("broken", "workspace", false),
                ("fmt", "workspace", true),
                ("fmt", "project", true),
                ("moved", "workspace", false),
            ]
        );
        let fmt = &found[1];
        assert_eq!(fmt.functions[0].name, "run");
        let shown = show("fmt", Some(&space), Some(&checkout)).expect("show");
        assert_eq!(
            shown.origin, "workspace",
            "a project kit shadowed the workspace's"
        );
        assert_eq!(
            shown.digest,
            Some(digest(&space.join("kits/fmt")).expect("digest"))
        );
        assert!(
            show("stray", Some(&space), Some(&checkout)).is_err(),
            "a kit from another folder"
        );
    }

    #[test]
    fn a_project_kit_is_accepted_per_version_and_checkout() {
        let scratch = scratch("accept");
        let file = scratch.0.join("kits-accepted.json");
        let (checkout, other) = (Path::new("/w/app"), Path::new("/w/fork"));
        assert!(!is_accepted(&file, checkout, "fmt", "sha256:a"));
        accept(&file, checkout, "fmt", "sha256:a").expect("accept");
        accept(&file, checkout, "fmt", "sha256:a").expect("again");
        assert!(is_accepted(&file, checkout, "fmt", "sha256:a"));
        assert!(
            !is_accepted(&file, checkout, "fmt", "sha256:b"),
            "a new version"
        );
        assert!(
            !is_accepted(&file, other, "fmt", "sha256:a"),
            "another checkout"
        );
    }

    #[test]
    fn a_new_kit_validates_and_never_replaces_one() {
        let scratch = scratch("new");
        for kind in [RuntimeKind::Mise, RuntimeKind::None, RuntimeKind::Docker] {
            let name = format!("starter-{}", kind.name());
            let dir = new(&scratch.0, &name, kind).expect("new");
            let text = fs::read_to_string(dir.join("kit.toml")).expect("manifest");
            let manifest = kit::validate(&text).unwrap_or_else(|problems| panic!("{problems:?}"));
            assert_eq!(manifest.name, name);
            if kind == RuntimeKind::Mise {
                assert!(manifest.runtime.tools.contains_key("python"), "{text}");
            }
            assert!(new(&scratch.0, &name, kind).is_err(), "replaced a kit");
        }
        assert!(new(&scratch.0, "../x", RuntimeKind::None).is_err());
    }
}
