//! Running a kit's function on this machine (spec 0009 K2): the kit is
//! copied into its environment in the machine's cache, `kits/<name>/<digest start>`,
//! set up once per version, and the function runs in the caller's folder
//! with a cleared environment, its process tree contained, a time limit,
//! and its output bounded.

use crate::tasks::tree;
use igris::adapters::program;
use igris::application::secrets::Given;
use igris::domain::kit::{self, Manifest, RuntimeKind};
use igris::domain::redact::Redactor;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Most standard output given back to the caller.
pub const OUTPUT_LIMIT: usize = 32 * 1024;
/// Most standard error kept in the environment's call log, per call.
const ERROR_LIMIT: usize = 256 * 1024;
/// Longest a setup step may take.
const SETUP_LIMIT: Duration = Duration::from_secs(1800);
/// Variables of the user's environment a kit's process keeps; every other
/// one is removed unless the kit declares it in `uses.env`.
const KEPT: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "TEMP",
    "TMP",
    "TMPDIR",
    "HOME",
    "USERPROFILE",
    "LOCALAPPDATA",
    "APPDATA",
    "LANG",
    "LC_ALL",
    "TERM",
];

/// Variables the container engine's own program keeps, to find its
/// service; they never enter the container.
const ENGINE_KEPT: &[&str] = &[
    "DOCKER_HOST",
    "DOCKER_CONTEXT",
    "DOCKER_CONFIG",
    "DOCKER_CERT_PATH",
    "DOCKER_TLS_VERIFY",
    "CONTAINER_HOST",
    "CONTAINER_CONNECTION",
    "XDG_RUNTIME_DIR",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
];

/// One call of a kit's function.
pub struct Call<'a> {
    pub name: &'a str,
    pub kit_dir: &'a Path,
    pub manifest: &'a Manifest,
    pub digest: &'a str,
    pub function: &'a str,
    pub arguments: &'a serde_json::Value,
    /// The caller's working folder.
    pub cwd: &'a Path,
    /// `kits/` in the machine's cache.
    pub cache: &'a Path,
    /// This Igris executable, for kits that call back.
    pub igris_exe: &'a str,
    /// The kits already in the call chain, `IGRIS_CALL`.
    pub chain: &'a str,
    /// Folders a program may never come from: the workspace and the
    /// registered checkouts.
    pub untrusted: &'a [PathBuf],
    /// The caller's organization, when it works in a registered project:
    /// the Igris features the kit calls stay in it (`IGRIS_ORGANIZATION`).
    pub organization: Option<&'a str>,
    /// The registry the caller used: an Igris the kit runs uses it too
    /// (`IGRIS_REGISTRY`).
    pub registry: Option<&'a Path>,
    /// Where the kit comes from when it is someone else's: the kits it
    /// calls are looked for there only (`IGRIS_KIT_SOURCE`).
    pub source: Option<String>,
    /// The secrets the kit lists and receives for this call (spec 0028
    /// A2), hidden from its output and `calls.log`.
    pub secrets: &'a [Given],
    /// The call's place for `$IGRIS_EXE ssh`, `project:<id>` or
    /// `context:<id>` (`IGRIS_KIT_PLACE`).
    pub place: Option<String>,
}

/// Who calls a kit: its working folder, the kits already calling and
/// their source (a kit from someone else), and what gives it secrets.
#[derive(Clone, Copy)]
pub struct Caller<'a> {
    pub cwd: &'a Path,
    /// The kits already in the call chain, `IGRIS_CALL`.
    pub chain: &'a str,
    /// The calling kit's source when it is someone else's.
    pub source: &'a str,
    pub secrets: Option<&'a KitSecrets<'a>>,
}

/// What a call needs to give a kit the secrets it lists (spec 0028 A2).
pub struct KitSecrets<'a> {
    pub keystore: &'a dyn igris::application::secrets::Keystore,
    /// The machine's state folder, which indexes the secret values.
    pub state: &'a Path,
    /// The call's place when the caller knows it, such as a task's;
    /// otherwise the project or context folder holding the working folder.
    pub place: Option<igris::domain::registry::Project>,
}

/// What a call gave back.
#[derive(Debug, serde::Serialize)]
pub struct Answer {
    pub exit_code: Option<i32>,
    pub output: String,
    pub truncated: bool,
    pub timed_out: bool,
}

/// The environment folder of one version of a kit, named by the start of
/// its digest so paths stay short on Windows; its `ready` marker holds the
/// whole digest.
pub fn environment(cache: &Path, name: &str, digest: &str) -> PathBuf {
    let hex = digest.trim_start_matches("sha256:");
    cache.join(name).join(&hex[..hex.len().min(16)])
}

/// Removes the environment of one version of a kit, such as a revoked one.
pub fn clean_version(cache: &Path, name: &str, digest: &str) -> Result<(), String> {
    let env = environment(cache, name, digest);
    if env.exists() {
        forget_images(&env);
        fs::remove_dir_all(&env)
            .map_err(|error| format!("cannot remove {}: {error}", env.display()))?;
    }
    Ok(())
}

/// The mise tools and downloads every kit shares: versions are pinned, so
/// one install serves each kit that names it.
fn shared_mise(cache: &Path) -> PathBuf {
    cache.join(".mise")
}

/// Calls `function` of the kit `name` for a caller working in `cwd`: the
/// workspace's kit, else the kit of the registered project holding `cwd`,
/// which runs only once the person accepted this version. `source` is the
/// calling kit's source when it came from someone else
/// (`IGRIS_KIT_SOURCE`): the kit called is then looked for there only
/// (spec 0009 K7).
pub fn invoke(
    registry_path: &Path,
    name: &str,
    function: &str,
    arguments: &serde_json::Value,
    caller: &Caller<'_>,
) -> Result<Answer, String> {
    use igris::application::{kit_versions, kits, registry, space_sync};
    let Caller {
        cwd,
        chain,
        source,
        secrets,
    } = *caller;
    if chain.split(',').any(|called| called == name) {
        return Err(format!(
            "kit `{name}` is already in this call chain ({chain})"
        ));
    }
    if !chain.is_empty() && chain.split(',').count() >= CHAIN_LIMIT {
        return Err(format!("kit calls go at most {CHAIN_LIMIT} deep"));
    }
    let registry =
        registry::load_if_exists(registry_path)?.ok_or("no registry: run `igris setup` first")?;
    let cwd = std::path::absolute(cwd).map_err(|error| error.to_string())?;
    let workspace = registry.space_root().map(Path::to_path_buf);
    let project = registry
        .project_containing(&cwd.display().to_string())
        .cloned();
    let checkout = project.as_ref().map(|project| PathBuf::from(&project.path));
    if workspace.is_none() && checkout.is_none() {
        return Err("kits run inside a registered project or with a workspace".to_owned());
    }
    // A workspace kit left on the remote comes here first (spec 0009 K3).
    if let Some(root) = &workspace
        && root.join("kits").join(name).join("kit.toml").is_file()
    {
        let prefix = format!("kits/{name}/");
        if space_sync::lazy_paths(root)
            .iter()
            .any(|path| path.starts_with(&prefix))
        {
            space_sync::fetch(root, &[format!("kits/{name}")])
                .map_err(|error| format!("cannot fetch kit `{name}`: {error}"))?;
        }
    }
    let cache = registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("cache")
        .join("kits");
    // A kit from someone else calls kits from the same source only.
    let caller = chain.rsplit(',').next().filter(|caller| !caller.is_empty());
    let mut shared_by = None;
    let mut local_name = name.to_owned();
    let detail = if let (Some(caller), false) = (caller, source.is_empty()) {
        let (detail, key, local) = in_source(registry_path, checkout.as_deref(), source, name, &cache)?
            .ok_or_else(|| {
                let hint = source
                    .strip_prefix("added:")
                    .map(|url| format!(": add and accept it with `igris kit add {url} {name}`"))
                    .unwrap_or_default();
                format!(
                    "kit `{caller}` comes from {source} and may call only kits from the same source; `{name}` is not there{hint}"
                )
            })?;
        // Every name this kit was added under is the same kit.
        let mut names = vec![local.clone()];
        if let Some(url) = source.strip_prefix("added:") {
            names.extend(
                igris::application::kit_sources::load(registry_path)
                    .into_iter()
                    .filter(|added| added.url == url && added.kit == name)
                    .map(|added| added.name),
            );
        }
        if chain
            .split(',')
            .any(|called| names.iter().any(|name| name == called))
        {
            return Err(format!(
                "kit `{local}` is already in this call chain ({chain})"
            ));
        }
        shared_by = Some(key);
        local_name = local;
        detail
    } else {
        // Else a kit the project's organization shares (spec 0009 K6).
        match kits::show(name, workspace.as_deref(), checkout.as_deref()) {
            Ok(detail) => detail,
            Err(missing) => match checkout.as_deref() {
                Some(checkout) => match shared(registry_path, checkout, name, &cache)? {
                    Some((detail, organization)) => {
                        shared_by = Some(kits::organization_source(&organization));
                        detail
                    }
                    None => match added(registry_path, name, &cache)? {
                        Some((detail, source)) => {
                            shared_by = Some(source);
                            detail
                        }
                        None => return Err(missing),
                    },
                },
                None => match added(registry_path, name, &cache)? {
                    Some((detail, source)) => {
                        shared_by = Some(source);
                        detail
                    }
                    None => return Err(missing),
                },
            },
        }
    };
    let name = local_name.as_str();
    let manifest = match (&detail.manifest, detail.problems.is_empty()) {
        (Some(manifest), true) => manifest,
        _ => {
            return Err(format!(
                "kit `{name}` has problems: {}",
                detail.problems.join("; ")
            ));
        }
    };
    if let Some(project) = &project
        && !manifest.organizations.is_empty()
        && !manifest
            .organizations
            .iter()
            .any(|organization| organization == "*" || *organization == project.organization)
    {
        return Err(format!(
            "kit `{name}` is not offered to organization {}",
            project.organization
        ));
    }
    if let Some(caller) = caller {
        // The caller is read from its own source, under the name it was
        // called by; it names the kit it calls as its source does.
        let caller_manifest = if source.is_empty() {
            kits::show(caller, workspace.as_deref(), checkout.as_deref())
                .ok()
                .and_then(|detail| detail.manifest)
        } else {
            source_manifest(registry_path, checkout.as_deref(), source, caller, &cache)
        };
        let requested = chain_request(registry_path, source, name);
        let declared =
            caller_manifest.is_some_and(|manifest| manifest.uses.kits.contains(&requested));
        if !declared {
            return Err(format!(
                "kit `{caller}` does not declare `{requested}` in uses.kits"
            ));
        }
    }
    let digest = detail.digest.clone().ok_or_else(|| {
        format!("kit `{name}` has no digest: a file in it is a link or unreadable")
    })?;
    if let Some(source) = &shared_by
        && !kits::is_accepted(&kits::accepted_path(registry_path), source, name, &digest)
    {
        let from = source.display().to_string();
        return Err(format!(
            "kit `{name}` comes from {from} ({digest}); a person accepts each version of a kit from someone else first: `igris kit accept {name}` in a terminal"
        ));
    }
    if detail.origin == kits::WORKSPACE
        && let Some(root) = &workspace
    {
        // The files must be a published, unrevoked version; a draft runs
        // only on the machine where it was written.
        match kit_versions::load(root, name)?.standing(&digest) {
            kit_versions::Standing::Published => {}
            kit_versions::Standing::Revoked => {
                let _ = clean_version(&cache, name, &digest);
                return Err(format!(
                    "this version of kit `{name}` ({digest}) is revoked"
                ));
            }
            kit_versions::Standing::Draft => {
                if !space_sync::written_here(root, &format!("kits/{name}"), &registry.machine.id) {
                    return Err(format!(
                        "this version of kit `{name}` is not published: it runs only on the machine where it was written until `igris kit publish {name}` there"
                    ));
                }
            }
        }
    }
    if detail.origin == kits::PROJECT {
        let checkout = checkout.as_deref().unwrap_or(Path::new(""));
        if !kits::is_accepted(&kits::accepted_path(registry_path), checkout, name, &digest) {
            return Err(format!(
                "kit `{name}` comes from this project ({digest}); a person accepts each version of a project kit first: `igris kit accept {name}` in a terminal"
            ));
        }
    }
    let source_key = shared_by.as_ref().map(|key| key.display().to_string());
    let origin = origin_of(source_key.as_deref());
    // A kit's secrets and servers are those of its call's place: the one
    // the caller names, such as a task's, else the project or context
    // folder holding the working folder.
    let place = if manifest.uses.secrets.is_empty() && manifest.uses.servers.is_empty() {
        None
    } else {
        let root = workspace.as_deref().ok_or_else(|| {
            format!("kit `{name}` lists secrets or servers, and this machine has no workspace")
        })?;
        secrets
            .and_then(|gift| gift.place.clone())
            .or_else(|| project.clone())
            .or_else(|| {
                igris::application::context::context_place(root, &cwd)
                    .ok()
                    .flatten()
            })
    };
    let given = if manifest.uses.secrets.is_empty() {
        Vec::new()
    } else {
        let gift = secrets
            .ok_or_else(|| format!("kit `{name}` lists secrets, which this caller cannot give"))?;
        let root = workspace.as_deref().unwrap_or(Path::new(""));
        igris::application::secrets::for_kit(
            root,
            gift.state,
            gift.keystore,
            place.as_ref(),
            &manifest.uses.secrets,
            origin,
        )
        .map_err(|message| format!("kit `{name}` not run: {message}"))?
    };
    if !manifest.uses.servers.is_empty() {
        let root = workspace.as_deref().unwrap_or(Path::new(""));
        igris::application::servers::for_kit(root, place.as_ref(), &manifest.uses.servers, origin)
            .map_err(|message| format!("kit `{name}` not run: {message}"))?;
    }
    let mut untrusted: Vec<PathBuf> = registry
        .projects
        .iter()
        .map(|project| PathBuf::from(&project.path))
        .collect();
    untrusted.extend(workspace);
    let igris_exe = std::env::current_exe()
        .map(|exe| exe.display().to_string())
        .unwrap_or_else(|_| "igris".to_owned());
    call(&Call {
        name,
        kit_dir: &detail.path,
        manifest,
        digest: &digest,
        function,
        arguments,
        cwd: &cwd,
        cache: &cache,
        igris_exe: &igris_exe,
        chain,
        untrusted: &untrusted,
        organization: project
            .as_ref()
            .map(|project| project.organization.as_str()),
        registry: Some(registry_path),
        source: source_key,
        secrets: &given,
        place: place.as_ref().map(place_variable),
    })
}

/// The kit its source calls `name`, found in `source` only (an
/// `organization:` or `added:` key), with the key its acceptance uses and
/// the name it is called by here. `None` when that source has no such kit
/// on this machine.
fn in_source(
    registry_path: &Path,
    checkout: Option<&Path>,
    source: &str,
    name: &str,
    cache: &Path,
) -> Result<Option<(igris::application::kits::KitDetail, PathBuf, String)>, String> {
    use igris::application::{kit_sources, kits};
    if let Some(organization) = source.strip_prefix("organization:") {
        let Some(checkout) = checkout else {
            return Ok(None);
        };
        return Ok(shared(registry_path, checkout, name, cache)?
            .filter(|(_, by)| by == organization)
            .map(|(detail, by)| (detail, kits::organization_source(&by), name.to_owned())));
    }
    if let Some(url) = source.strip_prefix("added:") {
        let Some(entry) = kit_sources::load(registry_path)
            .into_iter()
            .find(|added| added.url == url && added.kit == name)
        else {
            return Ok(None);
        };
        return Ok(added(registry_path, &entry.name, cache)?
            .map(|(detail, key)| (detail, key, entry.name.clone())));
    }
    Err(format!("unknown kit source `{source}`"))
}

/// The manifest of the kit called `local` here, from `source` only.
fn source_manifest(
    registry_path: &Path,
    checkout: Option<&Path>,
    source: &str,
    local: &str,
    cache: &Path,
) -> Option<Manifest> {
    use igris::application::kit_sources;
    if source.starts_with("organization:") {
        return in_source(registry_path, checkout, source, local, cache)
            .ok()
            .flatten()
            .and_then(|(detail, _, _)| detail.manifest);
    }
    let url = source.strip_prefix("added:")?;
    let entry = kit_sources::load(registry_path)
        .into_iter()
        .find(|added| added.url == url && added.name == local)?;
    let text = fs::read_to_string(kit_sources::copy_dir(cache, &entry).join("kit.toml")).ok()?;
    kit::validate(&text).ok()
}

/// The name a kit of `source` uses in `uses.kits` for the kit called
/// `local` here: its name in the publisher's workspace for an added kit.
fn chain_request(registry_path: &Path, source: &str, local: &str) -> String {
    use igris::application::kit_sources;
    source
        .strip_prefix("added:")
        .and_then(|url| {
            kit_sources::load(registry_path)
                .into_iter()
                .find(|added| added.url == url && added.name == local)
        })
        .map_or_else(|| local.to_owned(), |added| added.kit)
}

/// The kit `name` as the organization of `checkout` offers it now: its
/// published files fetched once per version into `cache/.shared`, checked
/// against the offered digest. A version no longer offered is refused and
/// its copies and environments removed. `None` when nothing is offered
/// under that name and nothing was before.
fn shared(
    registry_path: &Path,
    checkout: &Path,
    name: &str,
    cache: &Path,
) -> Result<Option<(igris::application::kits::KitDetail, String)>, String> {
    use igris::application::{kits, org};
    let Some(offers) = crate::peer::kit_offers(registry_path, checkout) else {
        return Ok(None);
    };
    let offers = offers?;
    let organization = offers.organization;
    let copies = cache.join(".shared").join(&organization).join(name);
    let Some(offer) = offers.kits.into_iter().find(|kit| kit.name == name) else {
        if offers.live && copies.exists() {
            let _ = clean(cache, Some(name));
            let _ = fs::remove_dir_all(&copies);
            return Err(format!(
                "kit `{name}` is no longer shared by {organization}: its copies on this machine were removed"
            ));
        }
        return Ok(None);
    };
    let hex = offer.digest.trim_start_matches("sha256:");
    let folder = copies.join(&hex[..hex.len().min(16)]);
    let copy = folder.join("kit");
    let ready = folder.join("ready");
    if !fs::read_to_string(&ready).is_ok_and(|text| text == offer.digest) {
        let files = crate::peer::shared_kit_files(registry_path, checkout, name)?;
        if files.kit.digest != offer.digest {
            return Err(format!(
                "the node of {organization} sent another version of kit `{name}` than it offers"
            ));
        }
        let _ = fs::remove_dir_all(&folder);
        org::write_kit_files(&files, &copy)?;
        let digest = kits::digest(&copy)?;
        if digest != offer.digest {
            let _ = fs::remove_dir_all(&folder);
            return Err(format!(
                "kit `{name}` from {organization} does not match its published digest"
            ));
        }
        fs::write(&ready, &offer.digest).map_err(|error| error.to_string())?;
    }
    // Older versions of the shared kit go.
    if let Ok(entries) = fs::read_dir(&copies) {
        for entry in entries.flatten() {
            if entry.path() != folder {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
    }
    let text = fs::read_to_string(copy.join("kit.toml")).map_err(|error| error.to_string())?;
    let (manifest, problems) = match kit::validate(&text) {
        Ok(manifest) if manifest.name == name => (Some(manifest), Vec::new()),
        Ok(manifest) => (
            Some(manifest),
            vec!["its manifest names another kit".to_owned()],
        ),
        Err(problems) => (None, problems),
    };
    Ok(Some((
        kits::KitDetail {
            manifest,
            digest: Some(offer.digest),
            origin: kits::ORGANIZATION.to_owned(),
            path: copy,
            problems,
        },
        organization,
    )))
}

/// The kit `name` added from another person's workspace, checked against
/// its remote first (spec 0009 K6), with the key its acceptance uses.
fn added(
    registry_path: &Path,
    name: &str,
    cache: &Path,
) -> Result<Option<(igris::application::kits::KitDetail, PathBuf)>, String> {
    use igris::application::{kit_sources, kits};
    let Some((added, copy)) = kit_sources::check(registry_path, cache, name)? else {
        return Ok(None);
    };
    let text = fs::read_to_string(copy.join("kit.toml")).map_err(|error| error.to_string())?;
    let (manifest, problems) = match kit::validate(&text) {
        Ok(manifest) => (Some(manifest), Vec::new()),
        Err(problems) => (None, problems),
    };
    Ok(Some((
        kits::KitDetail {
            manifest,
            digest: Some(added.digest.clone()),
            origin: kits::ADDED.to_owned(),
            path: copy,
            problems,
        },
        kit_sources::source(&added),
    )))
}

/// The kits this machine added from other people's workspaces, as list
/// entries, leaving out names in `known`; read from this machine only.
pub fn added_summaries(
    registry_path: &Path,
    known: &[igris::application::kits::KitSummary],
) -> Vec<igris::application::kits::KitSummary> {
    use igris::application::{kit_sources, kits};
    let cache = registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("cache")
        .join("kits");
    kit_sources::load(registry_path)
        .into_iter()
        .filter(|added| !known.iter().any(|kit| kit.name == added.name))
        .map(|added| {
            let copy = kit_sources::copy_dir(&cache, &added);
            let here = kit_sources::is_here(&cache, &added);
            let manifest = fs::read_to_string(copy.join("kit.toml"))
                .ok()
                .and_then(|text| kit::validate(&text).ok());
            kits::KitSummary {
                version: Some(added.version.clone()),
                description: manifest.as_ref().map(|m| m.description.clone()),
                runtime: manifest.as_ref().map(|m| m.runtime.kind),
                functions: manifest.map(|m| m.functions).unwrap_or_default(),
                origin: kits::ADDED.to_owned(),
                path: copy,
                problems: Vec::new(),
                standing: None,
                here,
                shared_by: Some(format!(
                    "{} (kit `{}`), published by {} at {}",
                    added.url, added.kit, added.publisher, added.at
                )),
                name: added.name,
            }
        })
        .collect()
}

/// An added kit's detail, for a person about to accept it.
pub fn added_for_acceptance(
    registry_path: &Path,
    name: &str,
) -> Result<Option<(igris::application::kits::KitDetail, PathBuf)>, String> {
    let cache = registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("cache")
        .join("kits");
    added(registry_path, name, &cache)
}

/// The kits the organization of `checkout` shares, as list entries,
/// leaving out names in `known`; nothing when it names no accepted node.
pub fn shared_summaries(
    registry_path: &Path,
    checkout: &Path,
    known: &[igris::application::kits::KitSummary],
) -> Vec<igris::application::kits::KitSummary> {
    use igris::application::kits;
    let Some(Ok(offers)) = crate::peer::kit_offers(registry_path, checkout) else {
        return Vec::new();
    };
    let copies = registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("cache/kits/.shared")
        .join(&offers.organization);
    offers
        .kits
        .into_iter()
        .filter(|offer| !known.iter().any(|kit| kit.name == offer.name))
        .map(|offer| {
            let manifest = kit::validate(&offer.manifest);
            let hex = offer.digest.trim_start_matches("sha256:");
            let folder = copies.join(&offer.name).join(&hex[..hex.len().min(16)]);
            kits::KitSummary {
                version: Some(offer.version.clone()),
                description: manifest.as_ref().ok().map(|m| m.description.clone()),
                runtime: manifest.as_ref().ok().map(|m| m.runtime.kind),
                functions: manifest
                    .as_ref()
                    .map(|m| m.functions.clone())
                    .unwrap_or_default(),
                origin: kits::ORGANIZATION.to_owned(),
                path: folder.join("kit"),
                problems: manifest.err().unwrap_or_default(),
                standing: None,
                here: fs::read_to_string(folder.join("ready"))
                    .is_ok_and(|text| text == offer.digest),
                shared_by: Some(format!(
                    "{}, published by {} at {}{}",
                    offers.organization,
                    offer.publisher,
                    offer.at,
                    if offers.live {
                        ""
                    } else {
                        " (node offline: last known offer)"
                    }
                )),
                name: offer.name,
            }
        })
        .collect()
}

/// A shared kit's offer and files, for a person about to accept it:
/// fetched and checked like a call would.
pub fn shared_for_acceptance(
    registry_path: &Path,
    checkout: &Path,
    name: &str,
) -> Result<Option<(igris::application::kits::KitDetail, String)>, String> {
    let cache = registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("cache")
        .join("kits");
    shared(registry_path, checkout, name, &cache)
}

/// Deepest chain of kits calling kits.
const CHAIN_LIMIT: usize = 4;

/// Runs the call, preparing the kit's environment first if this version
/// has none.
pub fn call(call: &Call<'_>) -> Result<Answer, String> {
    let function = call
        .manifest
        .functions
        .iter()
        .find(|function| function.name == call.function)
        .ok_or_else(|| {
            let names: Vec<&str> = call
                .manifest
                .functions
                .iter()
                .map(|function| function.name.as_str())
                .collect();
            format!(
                "kit `{}` has no function `{}`; it has {}",
                call.name,
                call.function,
                names.join(", ")
            )
        })?;
    kit::check_arguments(function.parameters.as_ref(), call.arguments)?;
    let env = environment(call.cache, call.name, call.digest);
    let copy = prepare(call, &env)?;
    if call.manifest.runtime.kind == RuntimeKind::Docker {
        return call_container(call, function, &env, &copy);
    }
    let (argv, stdin) = kit::command(function, &copy.display().to_string(), call.arguments);
    let mut command = launcher(call, &env, &argv)?;
    give(&mut command, call.secrets);
    command
        .current_dir(call.cwd)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let log = env.join("calls.log");
    run(
        command,
        stdin,
        Duration::from_secs(function.time_limit),
        &log,
        &hiding(call.secrets),
    )
}

/// Where a kit comes from, by the key of its source: none for the person's
/// own, `organization:ID` for a share, anything else for another workspace.
/// A place as a kit's `IGRIS_KIT_PLACE`: the context of a context place,
/// else the project.
fn place_variable(place: &igris::domain::registry::Project) -> String {
    if igris::application::context::is_context_place(place) {
        format!("context:{}", place.organization)
    } else {
        format!("project:{}", place.id)
    }
}

fn origin_of(source: Option<&str>) -> igris::application::secrets::KitOrigin<'_> {
    use igris::application::secrets::KitOrigin;
    match source {
        None => KitOrigin::Own,
        Some(key) => match key.strip_prefix("organization:") {
            Some(organization) => KitOrigin::Organization(organization),
            None => KitOrigin::Elsewhere,
        },
    }
}

/// Gives the call's secrets to `command` under their variables.
fn give(command: &mut Command, secrets: &[Given]) {
    for secret in secrets {
        command.env(&secret.env, &secret.value);
    }
}

/// Hides the call's secret values from what it gives back.
fn hiding(secrets: &[Given]) -> Redactor {
    let pairs: Vec<(String, String)> = secrets
        .iter()
        .map(|secret| (secret.id.clone(), secret.value.clone()))
        .collect();
    Redactor::new(&pairs)
}

/// Runs a `docker` kit's function in a container of its image: the kit
/// read-only at `/kit`, the caller's folder at `/work` as the manifest
/// says (read-only by default), no network unless declared, and only the
/// declared variables. A container that outlives its time limit is removed.
fn call_container(
    call: &Call<'_>,
    function: &kit::Function,
    env: &Path,
    copy: &Path,
) -> Result<Answer, String> {
    let engine = engine(call.untrusted)?;
    let image = fs::read_to_string(env.join("image"))
        .map_err(|error| format!("the kit's image is not prepared: {error}"))?;
    let (argv, stdin) = kit::command(function, "/kit", call.arguments);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.subsec_nanos())
        .unwrap_or_default();
    let container = format!(
        "igris-kit-{}-{}-{nanos}",
        call.name.to_lowercase(),
        std::process::id()
    );
    let args = container_args(call, copy, image.trim(), &container, &argv, stdin.is_some())?;
    let mut command = engine_command(call, &engine);
    give(&mut command, call.secrets);
    command
        .args(&args)
        .current_dir(call.cwd)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let answer = run(
        command,
        stdin,
        Duration::from_secs(function.time_limit),
        &env.join("calls.log"),
        &hiding(call.secrets),
    )?;
    if answer.timed_out {
        let _ = engine_command(call, &engine)
            .args(["rm", "-f", &container])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(answer)
}

/// The engine's arguments running `argv` in `image` as `container`.
fn container_args(
    call: &Call<'_>,
    copy: &Path,
    image: &str,
    container: &str,
    argv: &[String],
    stdin: bool,
) -> Result<Vec<String>, String> {
    let source = |path: &Path| {
        let text = path.display().to_string();
        if text.contains(',') {
            Err(format!(
                "a docker kit cannot mount {text}: its path holds a comma"
            ))
        } else {
            Ok(text)
        }
    };
    let options = call.manifest.docker;
    let mut args: Vec<String> = ["run", "--rm", "--pull", "never", "--name", container]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
    if stdin {
        args.push("-i".to_owned());
    }
    if !options.network {
        args.extend(["--network".to_owned(), "none".to_owned()]);
    }
    args.extend(
        ["--cap-drop", "ALL", "--security-opt", "no-new-privileges"]
            .iter()
            .map(|arg| (*arg).to_owned()),
    );
    args.push("--mount".to_owned());
    args.push(format!(
        "type=bind,source={},target=/kit,readonly",
        source(copy)?
    ));
    let workdir = match options.workspace {
        kit::WorkspaceMount::None => "/kit",
        mount => {
            let readonly = if mount == kit::WorkspaceMount::Read {
                ",readonly"
            } else {
                ""
            };
            args.push("--mount".to_owned());
            args.push(format!(
                "type=bind,source={},target=/work{readonly}",
                source(call.cwd)?
            ));
            "/work"
        }
    };
    args.extend(["-w".to_owned(), workdir.to_owned()]);
    for name in ["IGRIS_KIT", "IGRIS_CALL"]
        .into_iter()
        .chain(call.manifest.uses.env.iter().map(String::as_str))
        .chain(call.secrets.iter().map(|secret| secret.env.as_str()))
    {
        args.extend(["-e".to_owned(), name.to_owned()]);
    }
    args.push(image.to_owned());
    args.extend(argv.iter().cloned());
    Ok(args)
}

/// The container engine: `docker`, else `podman`, found outside the
/// workspace and the checkouts.
fn engine(untrusted: &[PathBuf]) -> Result<PathBuf, String> {
    program::find_trusted("docker", untrusted)
        .or_else(|| program::find_trusted("podman", untrusted))
        .ok_or_else(|| "this kit uses docker, and neither docker nor podman is on PATH".to_owned())
}

/// The engine's program with the kit's cleared environment and the
/// variables the engine needs to reach its service.
fn engine_command(call: &Call<'_>, engine: &Path) -> Command {
    let mut command = base(call);
    for name in ENGINE_KEPT {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.program_from(engine);
    command
}

/// Gets a `docker` kit's image ready: pulls the pinned image, or builds
/// the kit's Dockerfile under a tag of this version; records it in `image`.
fn prepare_image(call: &Call<'_>, env: &Path, copy: &Path) -> Result<(), String> {
    let engine = engine(call.untrusted)?;
    let mut command = engine_command(call, &engine);
    let image = if let Some(image) = &call.manifest.runtime.image {
        command.args(["pull", image.as_str()]);
        setup_step(command, env, &format!("pull {image}"))?;
        image.clone()
    } else {
        let build = call
            .manifest
            .runtime
            .build
            .as_deref()
            .ok_or("a docker kit needs an image or a build file")?;
        let hex = call.digest.trim_start_matches("sha256:");
        let tag = format!(
            "{BUILT_PREFIX}{}:{}",
            call.name.to_lowercase(),
            &hex[..hex.len().min(16)]
        );
        command
            .args(["build", "-t", &tag, "-f"])
            .arg(copy.join(build))
            .arg(copy)
            .current_dir(copy);
        setup_step(command, env, &format!("build {build}"))?;
        tag
    };
    fs::write(env.join("image"), image).map_err(|error| error.to_string())
}

/// Tags of images Igris built from kits, removed with their environment.
const BUILT_PREFIX: &str = "igris-kit-";

/// Removes the images Igris built for the environments under `dir`, when
/// the engine is here; pulled images stay, since others may use them.
fn forget_images(dir: &Path) {
    let mut built = Vec::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) && entry.file_name() != "kit" {
                folders.push(path);
            } else if entry.file_name() == "image"
                && let Ok(image) = fs::read_to_string(&path)
                && image.starts_with(BUILT_PREFIX)
            {
                built.push(image.trim().to_owned());
            }
        }
    }
    if built.is_empty() {
        return;
    }
    if let Ok(engine) = engine(&[]) {
        let _ = Command::new(engine)
            .arg("rmi")
            .args(&built)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

/// Removes the environments of `name`, or of every kit; what was removed.
pub fn clean(cache: &Path, name: Option<&str>) -> Result<Vec<String>, String> {
    let mut removed = Vec::new();
    let Ok(entries) = fs::read_dir(cache) else {
        return Ok(removed);
    };
    for entry in entries.flatten() {
        let kit = entry.file_name().to_string_lossy().into_owned();
        if name.is_some_and(|name| name != kit) {
            continue;
        }
        let path = entry.path();
        // A link is removed, never followed.
        let result = if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            forget_images(&path);
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        result.map_err(|error| format!("cannot remove {}: {error}", path.display()))?;
        removed.push(kit);
    }
    Ok(removed)
}

/// The kit's copy in its environment, made and set up once per version.
fn prepare(call: &Call<'_>, env: &Path) -> Result<PathBuf, String> {
    let copy = env.join("kit");
    let ready = env.join("ready");
    if fs::read_to_string(&ready).is_ok_and(|text| text == call.digest) {
        return Ok(copy);
    }
    // A failed earlier setup starts over.
    if env.exists() {
        forget_images(env);
        fs::remove_dir_all(env)
            .map_err(|error| format!("cannot reset {}: {error}", env.display()))?;
    }
    fs::create_dir_all(env).map_err(|error| format!("cannot create {}: {error}", env.display()))?;
    copy_dir(call.kit_dir, &copy)?;
    if call.manifest.runtime.kind == RuntimeKind::Mise {
        let tools = tools(call.manifest);
        if !tools.is_empty() {
            let mut install = mise(call, env)?;
            install.arg("install").args(&tools);
            setup_step(install, env, "mise install")?;
        }
        for step in &call.manifest.runtime.setup {
            let argv: Vec<String> = step
                .iter()
                .map(|part| part.replace("{kit}", &copy.display().to_string()))
                .collect();
            let mut command = launcher(call, env, &argv)?;
            command.current_dir(&copy);
            setup_step(command, env, &argv.join(" "))?;
        }
    } else if call.manifest.runtime.kind == RuntimeKind::Docker {
        prepare_image(call, env, &copy)?;
    }
    fs::write(&ready, call.digest).map_err(|error| error.to_string())?;
    Ok(copy)
}

fn setup_step(mut command: Command, env: &Path, what: &str) -> Result<(), String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let answer = run(
        command,
        None,
        SETUP_LIMIT,
        &env.join("setup.log"),
        &Redactor::new(&[]),
    )?;
    if answer.exit_code == Some(0) {
        Ok(())
    } else {
        Err(format!(
            "setting up the kit failed at `{what}` ({}); see {}",
            if answer.timed_out {
                "time limit".to_owned()
            } else {
                format!("exit code {:?}", answer.exit_code)
            },
            env.join("setup.log").display()
        ))
    }
}

/// `tool@version` for each tool the manifest names.
fn tools(manifest: &Manifest) -> Vec<String> {
    manifest
        .runtime
        .tools
        .iter()
        .map(|(tool, version)| format!("{tool}@{version}"))
        .collect()
}

/// mise, with every folder it uses inside the kit's environment and no
/// configuration file read, so nothing leaves the environment.
fn mise(call: &Call<'_>, env: &Path) -> Result<Command, String> {
    let mise = program::find_trusted("mise", call.untrusted).ok_or(
        "this kit uses mise, which is not on PATH: install it from https://mise.jdx.dev (2026.10.2 or newer)",
    )?;
    let mut command = base(call);
    command.program_from(&mise);
    let dir = |name: &str| env.join("mise").join(name);
    let shared = shared_mise(call.cache);
    command
        .env("MISE_DATA_DIR", shared.join("data"))
        .env("MISE_CACHE_DIR", shared.join("cache"));
    for (variable, folder) in [
        ("MISE_CONFIG_DIR", "config"),
        ("MISE_STATE_DIR", "state"),
        ("MISE_TMP_DIR", "tmp"),
        ("MISE_SYSTEM_CONFIG_DIR", "system-config"),
        ("MISE_SYSTEM_DATA_DIR", "system-data"),
    ] {
        command.env(variable, dir(folder));
    }
    command
        .env("MISE_NO_CONFIG", "1")
        .env("MISE_YES", "1")
        .env("MISE_GLOBAL_CONFIG_FILE", dir("config").join("config.toml"));
    Ok(command)
}

/// The command running `argv` in the kit's runtime: through `mise exec`
/// with the kit's tools, or the program found on `PATH` outside the
/// workspace and the checkouts.
fn launcher(call: &Call<'_>, env: &Path, argv: &[String]) -> Result<Command, String> {
    let (program, args) = argv.split_first().ok_or("empty command")?;
    if call.manifest.runtime.kind == RuntimeKind::Mise {
        let mut command = mise(call, env)?;
        command
            .arg("exec")
            .args(tools(call.manifest))
            .arg("--")
            .arg(program)
            .args(args);
        return Ok(command);
    }
    let found = program::find_trusted(program, call.untrusted).ok_or_else(|| {
        format!("`{program}` is not on PATH outside the workspace and the projects; `igris kit doctor` says what is missing")
    })?;
    let mut command = base(call);
    command.program_from(&found);
    command.args(args);
    Ok(command)
}

/// The cleared environment every kit process starts from: the kept system
/// variables, those the kit declares, and `IGRIS_KIT`, `IGRIS_EXE`,
/// `IGRIS_CALL`, set last so no declared variable stands in for them.
fn base(call: &Call<'_>) -> Command {
    let mut command = Command::new("igris-kit-placeholder");
    command.env_clear();
    for name in KEPT
        .iter()
        .copied()
        .chain(call.manifest.uses.env.iter().map(String::as_str))
    {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let chain = if call.chain.is_empty() {
        call.name.to_owned()
    } else {
        format!("{},{}", call.chain, call.name)
    };
    command
        .env("IGRIS_KIT", call.name)
        .env("IGRIS_EXE", call.igris_exe)
        .env("IGRIS_CALL", chain)
        .env("IGRIS_USES", call.manifest.uses.igris.join(","))
        .env("IGRIS_SERVERS", call.manifest.uses.servers.join(","));
    match &call.place {
        Some(place) => command.env("IGRIS_KIT_PLACE", place),
        None => command.env_remove("IGRIS_KIT_PLACE"),
    };
    if let Some(organization) = call.organization {
        command.env("IGRIS_ORGANIZATION", organization);
    }
    if let Some(registry) = call.registry {
        command.env("IGRIS_REGISTRY", registry);
    }
    match &call.source {
        Some(source) => command.env("IGRIS_KIT_SOURCE", source),
        None => command.env_remove("IGRIS_KIT_SOURCE"),
    };
    command
}

/// Sets a command's program after its environment was built.
trait ProgramFrom {
    fn program_from(&mut self, program: &Path);
}

impl ProgramFrom for Command {
    fn program_from(&mut self, program: &Path) {
        let mut replaced = Command::new(program);
        replaced.env_clear();
        for (key, value) in self.get_envs() {
            match value {
                Some(value) => replaced.env(key, value),
                None => replaced.env_remove(key),
            };
        }
        replaced.args(self.get_args());
        if let Some(dir) = self.get_current_dir() {
            replaced.current_dir(dir);
        }
        *self = replaced;
    }
}

/// Runs `command` to its end or its time limit, whole tree included:
/// standard output bounded, standard error appended to `log`.
fn run(
    mut command: Command,
    stdin: Option<String>,
    limit: Duration,
    log: &Path,
    hide: &Redactor,
) -> Result<Answer, String> {
    tree::prepare(&mut command);
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start {program}: {error}"))?;
    let group = tree::contain(&child)?;
    if let (Some(mut pipe), Some(text)) = (child.stdin.take(), stdin) {
        std::thread::spawn(move || {
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let out = child
        .stdout
        .take()
        .map(|pipe| std::thread::spawn(move || bounded(pipe, OUTPUT_LIMIT)));
    let err = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || bounded(pipe, ERROR_LIMIT)));
    let deadline = Instant::now() + limit;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            group.terminate();
            break child.wait().map_err(|error| error.to_string())?;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // Whatever the program left running goes with it.
    group.terminate();
    let (output, truncated) = out
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let (errors, _) = err
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let (output, errors) = (hide.redact(&output), hide.redact(&errors));
    if !errors.is_empty()
        && let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(log)
    {
        let _ = writeln!(file, "--- {}\n{errors}", igris::adapters::clock::now());
    }
    Ok(Answer {
        exit_code: if timed_out { None } else { status.code() },
        output,
        truncated,
        timed_out,
    })
}

/// Reads `pipe` to its end, keeping at most `limit` bytes (whole UTF-8
/// characters); whether some were left out.
fn bounded(mut pipe: impl Read, limit: usize) -> (String, bool) {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let room = limit.saturating_sub(kept.len());
                kept.extend_from_slice(&buffer[..read.min(room)]);
                truncated |= read > room;
            }
        }
    }
    let mut text = String::from_utf8_lossy(&kept).into_owned();
    if truncated {
        // A character cut at the limit shows as a replacement: drop it.
        while text.ends_with('\u{FFFD}') {
            text.pop();
        }
    }
    (text, truncated)
}

/// Copies a kit folder, files only; links and `.git` are left out.
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|error| format!("cannot create {}: {error}", to.display()))?;
    let entries =
        fs::read_dir(from).map_err(|error| format!("cannot read {}: {error}", from.display()))?;
    for entry in entries.flatten() {
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            if entry.file_name() != ".git" {
                copy_dir(&entry.path(), &target)?;
            }
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)
                .map_err(|error| format!("cannot copy {}: {error}", entry.path().display()))?;
        }
    }
    Ok(())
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
        let dir = std::env::temp_dir().join(format!("igris-kit-run-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch");
        Scratch(dir)
    }

    /// A `none` kit whose function runs a small script: a cmd batch file on
    /// Windows (PowerShell starts too slowly on CI runners for these time
    /// limits), sh elsewhere.
    fn kit(dir: &Path, windows: &str, unix: &str, time_limit: u64) -> Manifest {
        let windows = format!("@echo off\r\n{}\r\n", windows.replace('\n', "\r\n"));
        let (run, file, text) = if cfg!(windows) {
            (
                r#"["cmd", "/d", "/c", "{kit}\\main.cmd"]"#,
                "main.cmd",
                windows.as_str(),
            )
        } else {
            (r#"["sh", "{kit}/main.sh"]"#, "main.sh", unix)
        };
        fs::create_dir_all(dir).expect("kit");
        fs::write(dir.join(file), text).expect("script");
        let manifest = format!(
            "type = \"kit\"\nschema = 1\nname = \"k\"\nversion = \"0.1.0\"\n[runtime]\nkind = \"none\"\n[[functions]]\nname = \"f\"\nrun = {run}\nparameters = {{ type = \"object\", properties = {{ text = {{ type = \"string\" }} }} }}\ntime_limit = {time_limit}\n[uses]\nenv = [\"KIT_TEST_DECLARED\"]\n"
        );
        fs::write(dir.join("kit.toml"), &manifest).expect("manifest");
        kit::validate(&manifest).expect("valid")
    }

    fn call_kit(
        scratch: &Scratch,
        manifest: &Manifest,
        arguments: serde_json::Value,
    ) -> Result<Answer, String> {
        call_kit_given(scratch, manifest, arguments, &[])
    }

    fn call_kit_given(
        scratch: &Scratch,
        manifest: &Manifest,
        arguments: serde_json::Value,
        secrets: &[Given],
    ) -> Result<Answer, String> {
        let digest = igris::application::kits::digest(&scratch.0.join("kit")).expect("digest");
        call(&Call {
            name: "k",
            kit_dir: &scratch.0.join("kit"),
            manifest,
            digest: &digest,
            function: "f",
            arguments: &arguments,
            cwd: &scratch.0,
            cache: &scratch.0.join("cache"),
            igris_exe: "igris",
            chain: "",
            untrusted: &[],
            organization: Some("Gurren"),
            registry: None,
            source: None,
            secrets,
            place: None,
        })
    }

    /// A `docker` kit running busybox, pinned.
    const BUSYBOX: &str = "docker.io/library/busybox@sha256:60b3536cdae28c42a469bc8291dbedbf721fee7507b4ddb0f6e1b8a79e88e339";

    fn docker_kit(dir: &Path, script: &str, time_limit: u64, options: &str) -> Manifest {
        fs::create_dir_all(dir).expect("kit");
        fs::write(dir.join("main.sh"), script).expect("script");
        let manifest = format!(
            "type = \"kit\"\nschema = 1\nname = \"k\"\nversion = \"0.1.0\"\n[runtime]\nkind = \"docker\"\nimage = \"{BUSYBOX}\"\n[[functions]]\nname = \"f\"\nrun = [\"sh\", \"{{kit}}/main.sh\"]\ntime_limit = {time_limit}\n[uses]\nenv = [\"KIT_TEST_DECLARED\"]\n{options}"
        );
        fs::write(dir.join("kit.toml"), &manifest).expect("manifest");
        kit::validate(&manifest).expect("valid")
    }

    static NO_ARGUMENTS: std::sync::LazyLock<serde_json::Value> =
        std::sync::LazyLock::new(|| serde_json::json!({}));

    fn docker_call<'a>(scratch: &'a Scratch, manifest: &'a Manifest, digest: &'a str) -> Call<'a> {
        Call {
            name: "k",
            kit_dir: &scratch.0,
            manifest,
            digest,
            function: "f",
            arguments: &NO_ARGUMENTS,
            cwd: &scratch.0,
            cache: &scratch.0,
            igris_exe: "igris",
            chain: "",
            untrusted: &[],
            organization: Some("Gurren"),
            registry: None,
            source: None,
            secrets: &[],
            place: None,
        }
    }

    #[test]
    fn a_docker_kit_runs_without_network_and_reads_the_working_folder_only() {
        let scratch = scratch("docker-args");
        let manifest = docker_kit(&scratch.0.join("kit"), "", 30, "");
        let call = docker_call(&scratch, &manifest, "sha256:00");
        let copy = scratch.0.join("env/kit");
        let argv = vec!["sh".to_owned(), "/kit/main.sh".to_owned()];
        let args =
            container_args(&call, &copy, BUSYBOX, "igris-kit-k-1", &argv, true).expect("args");
        let pair = |flag: &str, value: &str| {
            args.windows(2)
                .any(|window| window[0] == flag && window[1] == value)
        };
        assert!(pair("--network", "none"), "{args:?}");
        assert!(pair("--pull", "never"), "{args:?}");
        assert!(pair("--cap-drop", "ALL"), "{args:?}");
        assert!(pair("--name", "igris-kit-k-1"), "{args:?}");
        assert!(
            pair(
                "--mount",
                &format!("type=bind,source={},target=/kit,readonly", copy.display())
            ),
            "{args:?}"
        );
        assert!(
            pair(
                "--mount",
                &format!(
                    "type=bind,source={},target=/work,readonly",
                    scratch.0.display()
                )
            ),
            "{args:?}"
        );
        assert!(pair("-w", "/work"), "{args:?}");
        assert!(pair("-e", "KIT_TEST_DECLARED"), "{args:?}");
        assert!(pair("-e", "IGRIS_KIT"), "{args:?}");
        assert!(
            !args.iter().any(|arg| arg == "IGRIS_EXE" || arg == "PATH"),
            "only declared variables enter the container: {args:?}"
        );
        assert!(args.contains(&"-i".to_owned()));
        assert_eq!(&args[args.len() - 3..], [BUSYBOX, "sh", "/kit/main.sh"]);

        let open = docker_kit(
            &scratch.0.join("open"),
            "",
            30,
            "[docker]\nworkspace = \"write\"\nnetwork = true\n",
        );
        let call = docker_call(&scratch, &open, "sha256:00");
        let args = container_args(&call, &copy, BUSYBOX, "n", &argv, false).expect("args");
        assert!(!args.contains(&"none".to_owned()), "{args:?}");
        assert!(!args.contains(&"-i".to_owned()), "{args:?}");
        assert!(
            args.contains(&format!(
                "type=bind,source={},target=/work",
                scratch.0.display()
            )),
            "{args:?}"
        );

        let hidden = docker_kit(
            &scratch.0.join("hidden"),
            "",
            30,
            "[docker]\nworkspace = \"none\"\n",
        );
        let call = docker_call(&scratch, &hidden, "sha256:00");
        let args = container_args(&call, &copy, BUSYBOX, "n", &argv, false).expect("args");
        assert!(!args.iter().any(|arg| arg.contains("/work")), "{args:?}");

        // `--mount` splits on commas: such a folder is refused, not misread.
        let odd = scratch.0.join("a,b");
        let call = Call {
            cwd: &odd,
            ..docker_call(&scratch, &manifest, "sha256:00")
        };
        assert!(container_args(&call, &copy, BUSYBOX, "n", &argv, false).is_err());
    }

    /// The container engine, when it runs Linux containers here; real
    /// docker tests are skipped elsewhere (macOS runners, Windows containers).
    fn linux_engine() -> Option<PathBuf> {
        let engine = engine(&[]).ok()?;
        let output = Command::new(&engine)
            .args(["info", "--format", "{{.OSType}}"])
            .output()
            .ok()?;
        (output.status.success() && String::from_utf8_lossy(&output.stdout).trim() == "linux")
            .then_some(engine)
    }

    fn call_docker_kit(
        scratch: &Scratch,
        manifest: &Manifest,
        name: &str,
    ) -> Result<Answer, String> {
        let digest = igris::application::kits::digest(&scratch.0.join("kit")).expect("digest");
        call(&Call {
            name,
            kit_dir: &scratch.0.join("kit"),
            cwd: &scratch.0.join("work"),
            cache: &scratch.0.join("cache"),
            ..docker_call(scratch, manifest, &digest)
        })
    }

    #[test]
    fn a_docker_kit_reads_its_folder_but_cannot_write_it_or_reach_the_network() {
        let Some(_) = linux_engine() else {
            eprintln!("skipped: no Linux container engine");
            return;
        };
        let scratch = scratch("docker-run");
        fs::create_dir_all(scratch.0.join("work")).expect("work");
        fs::write(scratch.0.join("work/f.txt"), "hello").expect("file");
        let manifest = docker_kit(
            &scratch.0.join("kit"),
            "cat f.txt; echo\ntouch x 2>/dev/null || echo read-only\nwget -T 3 -q -O- http://example.com >/dev/null 2>&1 || echo offline\necho \"declared=$KIT_TEST_DECLARED other=$KIT_TEST_OTHER\"\n",
            120,
            "",
        );
        // SAFETY: tests in this module do not read these variables otherwise.
        unsafe {
            std::env::set_var("KIT_TEST_DECLARED", "yes");
            std::env::set_var("KIT_TEST_OTHER", "leaked");
        }
        let answer = call_docker_kit(&scratch, &manifest, "reader").expect("call");
        assert_eq!(answer.exit_code, Some(0), "{answer:?}");
        let output = answer.output;
        assert!(output.contains("hello"), "{output}");
        assert!(output.contains("read-only"), "{output}");
        assert!(output.contains("offline"), "{output}");
        assert!(output.contains("declared=yes"), "{output}");
        assert!(!output.contains("leaked"), "{output}");
        assert!(!scratch.0.join("work/x").exists());
    }

    #[test]
    fn a_slow_docker_kit_is_ended_with_its_container() {
        let Some(engine) = linux_engine() else {
            eprintln!("skipped: no Linux container engine");
            return;
        };
        let scratch = scratch("docker-slow");
        fs::create_dir_all(scratch.0.join("work")).expect("work");
        // The image is pulled once, outside the time limit.
        call_docker_kit(
            &scratch,
            &docker_kit(&scratch.0.join("kit"), "true\n", 120, ""),
            "slow",
        )
        .expect("pull");
        let manifest = docker_kit(&scratch.0.join("kit"), "sleep 60\n", 5, "");
        let started = Instant::now();
        let answer = call_docker_kit(&scratch, &manifest, "slow").expect("call");
        assert!(answer.timed_out, "{answer:?}");
        assert!(
            started.elapsed() < Duration::from_secs(40),
            "{:?}",
            started.elapsed()
        );
        let left = Command::new(&engine)
            .args(["ps", "-aq", "--filter", "name=igris-kit-slow-"])
            .output()
            .expect("ps");
        assert!(
            String::from_utf8_lossy(&left.stdout).trim().is_empty(),
            "a container outlived its call"
        );
    }

    #[test]
    fn a_function_reads_its_input_in_a_cleared_environment() {
        let scratch = scratch("env");
        let manifest = kit(
            &scratch.0.join("kit"),
            "set /p in=\necho in=%in% kit=%IGRIS_KIT% org=%IGRIS_ORGANIZATION% declared=%KIT_TEST_DECLARED% other=%KIT_TEST_OTHER%",
            "read -r line\necho \"in=$line kit=$IGRIS_KIT org=$IGRIS_ORGANIZATION declared=$KIT_TEST_DECLARED other=$KIT_TEST_OTHER\"",
            30,
        );
        // SAFETY: tests in this module do not read these variables otherwise.
        unsafe {
            std::env::set_var("KIT_TEST_DECLARED", "yes");
            std::env::set_var("KIT_TEST_OTHER", "leaked");
        }
        let answer =
            call_kit(&scratch, &manifest, serde_json::json!({"text": "hi"})).expect("call");
        assert_eq!(answer.exit_code, Some(0), "{answer:?}");
        let output = answer.output.trim();
        assert!(output.contains(r#"in={"text":"hi"}"#), "{output}");
        assert!(output.contains("kit=k"), "{output}");
        assert!(output.contains("org=Gurren"), "{output}");
        assert!(output.contains("declared=yes"), "{output}");
        assert!(
            !output.contains("leaked"),
            "an undeclared variable reached the kit: {output}"
        );
        assert!(
            scratch.0.join("cache/k").is_dir(),
            "no environment in the cache"
        );
        assert!(
            call_kit(&scratch, &manifest, serde_json::json!({"text": 3})).is_err(),
            "arguments were not checked"
        );
    }

    #[test]
    fn a_kit_gets_its_secrets_as_variables_and_never_shows_their_values() {
        let scratch = scratch("secrets");
        let manifest = kit(
            &scratch.0.join("kit"),
            "echo token=%KIT_SECRET%\necho failed with %KIT_SECRET% 1>&2",
            "echo \"token=$KIT_SECRET\"\necho \"failed with $KIT_SECRET\" >&2",
            30,
        );
        let given = [Given {
            id: "deploy.token".to_owned(),
            env: "KIT_SECRET".to_owned(),
            value: "d3ploy-v4lue-xyz".to_owned(),
        }];
        let answer =
            call_kit_given(&scratch, &manifest, serde_json::json!({}), &given).expect("call");
        assert!(
            answer.output.contains("token=[secret deploy.token]"),
            "{answer:?}"
        );
        assert!(!answer.output.contains("v4lue"), "{answer:?}");
        let digest = igris::application::kits::digest(&scratch.0.join("kit")).expect("digest");
        let log = fs::read_to_string(
            environment(&scratch.0.join("cache"), "k", &digest).join("calls.log"),
        )
        .expect("calls.log");
        assert!(
            log.contains("failed with [secret deploy.token]") && !log.contains("v4lue"),
            "{log}"
        );
        let plain = call_kit(&scratch, &manifest, serde_json::json!({})).expect("call");
        assert!(
            !plain.output.contains("v4lue") && !plain.output.contains("[secret"),
            "no secret unless given: {plain:?}"
        );
        let docker = docker_kit(&scratch.0.join("docker"), "", 30, "");
        let mut call = docker_call(&scratch, &docker, "sha256:00");
        call.secrets = &given;
        let args = container_args(&call, &scratch.0, BUSYBOX, "c", &[], false).expect("args");
        assert!(
            args.windows(2)
                .any(|pair| pair[0] == "-e" && pair[1] == "KIT_SECRET"),
            "{args:?}"
        );
        assert!(!args.iter().any(|arg| arg.contains("v4lue")), "{args:?}");
    }

    #[test]
    fn a_kit_learns_its_call_s_place_as_a_project_or_a_context() {
        let project = igris::domain::registry::Project {
            id: "app".into(),
            organization: "Gurren".into(),
            remote: "r".into(),
            revision: "main".into(),
            path: "/work/app".into(),
            active: true,
        };
        assert_eq!(place_variable(&project), "project:app");
        let context = igris::domain::registry::Project {
            id: igris::domain::context::CONTEXT_PLACE.into(),
            ..project
        };
        assert_eq!(place_variable(&context), "context:Gurren");
    }

    #[test]
    fn a_kit_s_source_bounds_the_secrets_it_may_receive() {
        use igris::application::secrets::KitOrigin;
        assert_eq!(origin_of(None), KitOrigin::Own);
        assert_eq!(
            origin_of(Some("organization:acme")),
            KitOrigin::Organization("acme")
        );
        assert_eq!(
            origin_of(Some("added:https://example.com/space.git")),
            KitOrigin::Elsewhere
        );
    }

    #[test]
    fn output_is_bounded_and_a_slow_function_is_ended() {
        let scratch = scratch("bounds");
        let manifest = kit(
            &scratch.0.join("kit"),
            "for /L %%i in (1,1,500) do @echo xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\nping -n 30 127.0.0.1 >nul",
            "head -c 40000 /dev/zero | tr '\\0' x\nsleep 30",
            2,
        );
        let started = Instant::now();
        let answer = call_kit(&scratch, &manifest, serde_json::json!({})).expect("call");
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{:?}",
            started.elapsed()
        );
        assert!(answer.timed_out, "{answer:?}");
        assert!(answer.truncated);
        assert!(answer.output.len() <= OUTPUT_LIMIT);
    }

    #[test]
    fn an_environment_is_rebuilt_unless_its_marker_holds_the_whole_digest() {
        let scratch = scratch("marker");
        let manifest = kit(&scratch.0.join("kit"), "echo ok", "echo ok", 30);
        call_kit(&scratch, &manifest, serde_json::json!({})).expect("first");
        let digest = igris::application::kits::digest(&scratch.0.join("kit")).expect("digest");
        let env = environment(&scratch.0.join("cache"), "k", &digest);
        assert_eq!(env.file_name().map(|name| name.len()), Some(16));
        assert_eq!(
            fs::read_to_string(env.join("ready")).expect("ready"),
            digest
        );
        // Another version sharing the folder name is not taken for this one.
        fs::write(env.join("ready"), "sha256:other").expect("marker");
        fs::write(env.join("kit/stale"), "x").expect("stale");
        call_kit(&scratch, &manifest, serde_json::json!({})).expect("again");
        assert!(!env.join("kit/stale").exists(), "the copy was not rebuilt");
    }

    /// A registry for machine `id` whose workspace is `space`.
    fn machine(dir: &Path, id: &str, space: &Path) -> PathBuf {
        let registry = dir.join(format!("{id}.toml"));
        fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"{id}\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = \"{}\"\n",
                space.display().to_string().replace('\\', "/")
            ),
        )
        .expect("registry");
        registry
    }

    /// Makes the workspace kit `hi` print `hi <text>`.
    fn hi_kit(space: &Path, version: &str) {
        let dir = space.join("kits/hi");
        fs::create_dir_all(&dir).expect("kit");
        let run = if cfg!(windows) {
            fs::write(dir.join("main.cmd"), "@echo off\r\necho hi\r\n").expect("script");
            r#"["cmd", "/d", "/c", "{kit}\\main.cmd"]"#
        } else {
            fs::write(dir.join("main.sh"), "echo hi\n").expect("script");
            r#"["sh", "{kit}/main.sh"]"#
        };
        fs::write(
            dir.join("kit.toml"),
            format!("type = \"kit\"\nschema = 1\nname = \"hi\"\nversion = \"{version}\"\n[runtime]\nkind = \"none\"\n[[functions]]\nname = \"say\"\nrun = {run}\n"),
        )
        .expect("manifest");
    }

    #[test]
    fn another_persons_kit_runs_once_accepted_and_stops_when_its_publisher_revokes_it() {
        use igris::application::{kit_sources, kit_versions, kits, space, space_sync};
        let scratch = scratch("added");
        let remote = scratch.0.join("theirs.git");
        let status = std::process::Command::new("git")
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&remote)
            .status()
            .expect("git");
        assert!(status.success());
        let url = remote.display().to_string().replace('\\', "/");
        let theirs = scratch.0.join("theirs");
        space::init(
            &theirs,
            igris::domain::space::WorkspaceKind::Personal,
            "Ada",
        )
        .expect("init");
        space_sync::set_remote(&theirs, &url).expect("remote");
        hi_kit(&theirs, "0.1.0");
        space_sync::sync(&theirs, "ada").expect("sync");
        kit_versions::publish(&theirs, "hi", "ada", None).expect("publish");
        let mine = scratch.0.join("mine");
        space::init(&mine, igris::domain::space::WorkspaceKind::Personal, "Doni").expect("init");
        let registry = machine(&scratch.0, "me", &mine);
        let cache = scratch.0.join("cache/kits");
        let added =
            kit_sources::add(&registry, &cache, &url, "hi", None, Some("ada-hi")).expect("add");
        let call = || {
            invoke(
                &registry,
                "ada-hi",
                "say",
                &serde_json::json!({}),
                &Caller {
                    cwd: &scratch.0,
                    chain: "",
                    source: "",
                    secrets: None,
                },
            )
        };
        let waiting = call().expect_err("not accepted");
        assert!(waiting.contains("igris kit accept ada-hi"), "{waiting}");
        kits::accept(
            &kits::accepted_path(&registry),
            &kit_sources::source(&added),
            "ada-hi",
            &added.digest,
        )
        .expect("accept");
        assert_eq!(call().expect("runs").output.trim(), "hi");
        kit_versions::revoke(&theirs, "hi", None, "ada").expect("revoke");
        let revoked = call().expect_err("revoked");
        assert!(revoked.contains("revoked"), "{revoked}");
    }

    /// Makes the workspace kit `name` print `text`, declaring `uses` in
    /// `uses.kits`.
    fn echo_kit(space: &Path, name: &str, text: &str, uses: &[&str]) {
        let dir = space.join("kits").join(name);
        fs::create_dir_all(&dir).expect("kit");
        let run = if cfg!(windows) {
            fs::write(
                dir.join("main.cmd"),
                format!("@echo off\r\necho {text}\r\n"),
            )
            .expect("script");
            r#"["cmd", "/d", "/c", "{kit}\\main.cmd"]"#
        } else {
            fs::write(dir.join("main.sh"), format!("echo {text}\n")).expect("script");
            r#"["sh", "{kit}/main.sh"]"#
        };
        let uses: Vec<String> = uses.iter().map(|kit| format!("\"{kit}\"")).collect();
        fs::write(
            dir.join("kit.toml"),
            format!(
                "type = \"kit\"\nschema = 1\nname = \"{name}\"\nversion = \"0.1.0\"\n[runtime]\nkind = \"none\"\n[uses]\nkits = [{}]\n[[functions]]\nname = \"say\"\nrun = {run}\n",
                uses.join(", ")
            ),
        )
        .expect("manifest");
    }

    #[test]
    fn a_kit_from_another_person_calls_only_accepted_kits_from_the_same_workspace() {
        use igris::application::{kit_sources, kit_versions, kits, space, space_sync};
        let scratch = scratch("added-chain");
        let remote = scratch.0.join("theirs.git");
        let status = std::process::Command::new("git")
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&remote)
            .status()
            .expect("git");
        assert!(status.success());
        let url = remote.display().to_string().replace('\\', "/");
        let theirs = scratch.0.join("theirs");
        space::init(
            &theirs,
            igris::domain::space::WorkspaceKind::Personal,
            "Ada",
        )
        .expect("init");
        space_sync::set_remote(&theirs, &url).expect("remote");
        echo_kit(&theirs, "relay", "relay", &["hi", "quiet"]);
        echo_kit(&theirs, "hi", "hi-from-ada", &[]);
        space_sync::sync(&theirs, "ada").expect("sync");
        kit_versions::publish(&theirs, "relay", "ada", None).expect("publish");
        kit_versions::publish(&theirs, "hi", "ada", None).expect("publish");
        // This machine has its own `hi`, which Ada's kit must never reach.
        let mine = scratch.0.join("mine");
        space::init(&mine, igris::domain::space::WorkspaceKind::Personal, "Doni").expect("init");
        echo_kit(&mine, "hi", "hi-local", &[]);
        let registry = machine(&scratch.0, "me", &mine);
        let cache = scratch.0.join("cache/kits");
        let relay = kit_sources::add(&registry, &cache, &url, "relay", None, Some("ada-relay"))
            .expect("add relay");
        let source = kit_sources::source(&relay).display().to_string();
        let accepted = kits::accepted_path(&registry);
        kits::accept(
            &accepted,
            &kit_sources::source(&relay),
            "ada-relay",
            &relay.digest,
        )
        .expect("accept relay");
        let from_relay = |name: &str| {
            invoke(
                &registry,
                name,
                "say",
                &serde_json::json!({}),
                &Caller {
                    cwd: &scratch.0,
                    chain: "ada-relay",
                    source: &source,
                    secrets: None,
                },
            )
        };
        let elsewhere = from_relay("hi").expect_err("Ada's hi is not added");
        assert!(elsewhere.contains("same source"), "{elsewhere}");
        assert!(
            elsewhere.contains(&format!("igris kit add {url} hi")),
            "{elsewhere}"
        );

        let hi =
            kit_sources::add(&registry, &cache, &url, "hi", None, Some("ada-hi")).expect("add");
        let waiting = from_relay("hi").expect_err("not accepted");
        assert!(waiting.contains("igris kit accept ada-hi"), "{waiting}");
        kits::accept(&accepted, &kit_sources::source(&hi), "ada-hi", &hi.digest).expect("accept");
        assert_eq!(from_relay("hi").expect("runs").output.trim(), "hi-from-ada");

        // A kit of that workspace that does not declare the callee may not call it.
        let undeclared = invoke(
            &registry,
            "relay",
            "say",
            &serde_json::json!({}),
            &Caller {
                cwd: &scratch.0,
                chain: "ada-hi",
                source: &source,
                secrets: None,
            },
        )
        .expect_err("hi declares nothing");
        assert!(undeclared.contains("does not declare"), "{undeclared}");
        // A kit of that name added, and accepted, from a third person's
        // workspace is not Ada's.
        let bob_remote = scratch.0.join("bob.git");
        let status = std::process::Command::new("git")
            .args(["init", "-q", "--bare", "-b", "main"])
            .arg(&bob_remote)
            .status()
            .expect("git");
        assert!(status.success());
        let bob_url = bob_remote.display().to_string().replace('\\', "/");
        let bob = scratch.0.join("bob");
        space::init(&bob, igris::domain::space::WorkspaceKind::Personal, "Bob").expect("init");
        space_sync::set_remote(&bob, &bob_url).expect("remote");
        echo_kit(&bob, "quiet", "quiet-from-bob", &[]);
        space_sync::sync(&bob, "bob").expect("sync");
        kit_versions::publish(&bob, "quiet", "bob", None).expect("publish");
        let quiet =
            kit_sources::add(&registry, &cache, &bob_url, "quiet", None, None).expect("add");
        kits::accept(
            &accepted,
            &kit_sources::source(&quiet),
            "quiet",
            &quiet.digest,
        )
        .expect("accept");
        let other = from_relay("quiet").expect_err("Bob's kit is not Ada's");
        assert!(other.contains("same source"), "{other}");
        // Calling itself by its name over there is a loop.
        let looped = from_relay("relay").expect_err("loop");
        assert!(looped.contains("already in this call chain"), "{looped}");
        // The same kit added twice under two names is still one kit.
        let alt = kit_sources::add(&registry, &cache, &url, "relay", None, Some("relay-alt"))
            .expect("add again");
        kits::accept(
            &accepted,
            &kit_sources::source(&alt),
            "relay-alt",
            &alt.digest,
        )
        .expect("accept");
        let twice = invoke(
            &registry,
            "relay",
            "say",
            &serde_json::json!({}),
            &Caller {
                cwd: &scratch.0,
                chain: "relay-alt",
                source: &source,
                secrets: None,
            },
        )
        .expect_err("the same kit again");
        assert!(twice.contains("already in this call chain"), "{twice}");
    }

    #[test]
    fn a_published_kit_runs_on_another_machine_and_a_revoked_one_is_refused() {
        use igris::application::{kit_versions, space, space_sync};
        let scratch = scratch("two-machines");
        let remote = scratch.0.join("remote.git");
        let status = std::process::Command::new("git")
            .args(["init", "-q", "--bare", "-b", "trunk"])
            .arg(&remote)
            .status()
            .expect("git");
        assert!(status.success());
        let url = remote.display().to_string().replace('\\', "/");
        let a = scratch.0.join("a-space");
        space::init(&a, igris::domain::space::WorkspaceKind::Personal, "Doni").expect("init");
        space_sync::init_repo(&a).expect("git");
        space_sync::set_remote(&a, &url).expect("remote");
        hi_kit(&a, "0.1.0");
        space_sync::sync(&a, "a").expect("sync");
        let a_registry = machine(&scratch.0, "a", &a);
        let call = |registry: &Path| {
            invoke(
                registry,
                "hi",
                "say",
                &serde_json::json!({}),
                &Caller {
                    cwd: &scratch.0,
                    chain: "",
                    source: "",
                    secrets: None,
                },
            )
        };
        // A draft runs where it was written, not elsewhere.
        assert_eq!(call(&a_registry).expect("draft here").output.trim(), "hi");
        let b = scratch.0.join("b-space");
        space_sync::clone(&url, &b).expect("clone");
        let b_registry = machine(&scratch.0, "b", &b);
        assert!(
            b.join("kits/hi/kit.toml").is_file(),
            "the manifest is listed"
        );
        let lazy = space_sync::lazy_paths(&b);
        assert!(
            lazy.iter().any(|path| path.starts_with("kits/hi/main")),
            "{lazy:?}"
        );
        let refused = call(&b_registry).expect_err("draft elsewhere");
        assert!(refused.contains("not published"), "{refused}");

        kit_versions::publish(&a, "hi", "a", None).expect("publish");
        space_sync::sync(&b, "b").expect("b takes it");
        let answer = call(&b_registry).expect("published, fetched, run");
        assert_eq!(answer.output.trim(), "hi");

        kit_versions::revoke(&a, "hi", None, "a").expect("revoke");
        space_sync::sync(&b, "b").expect("b takes the revocation");
        let refused = call(&b_registry).expect_err("revoked");
        assert!(refused.contains("revoked"), "{refused}");
        assert!(call(&a_registry).is_err(), "revoked on the publisher too");
    }

    #[test]
    fn clean_removes_environments_and_the_next_call_rebuilds() {
        let scratch = scratch("clean");
        let manifest = kit(&scratch.0.join("kit"), "echo ok", "echo ok", 30);
        call_kit(&scratch, &manifest, serde_json::json!({})).expect("first");
        assert_eq!(
            clean(&scratch.0.join("cache"), Some("other")).expect("clean"),
            Vec::<String>::new()
        );
        assert_eq!(
            clean(&scratch.0.join("cache"), Some("k")).expect("clean"),
            ["k"]
        );
        assert!(!scratch.0.join("cache/k").exists());
        let again = call_kit(&scratch, &manifest, serde_json::json!({})).expect("again");
        assert_eq!(again.output.trim(), "ok");
    }
}
