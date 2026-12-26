//! Organization sharing (spec 0008 §9, W7), on the organization's node:
//! the shares its workspace defines and what each serves for a project,
//! the invitations it gives out of band, and the join requests waiting for
//! an admin. Grants themselves are the node's peer grants (`shares`).

use crate::application::workspace::is_secret_like;
use crate::application::{node, space};
use crate::domain::peer::{Capability, Peer, is_fingerprint, is_plain_name};
use crate::domain::session::looks_like_secret;
use crate::domain::space::FileType;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read as _;
use std::path::{Component, Path};

/// Bytes served from one included file; a longer one is cut.
const ITEM_LIMIT: usize = 16 * 1024;
/// Bytes of one answer, all shares together.
const ANSWER_LIMIT: usize = 64 * 1024;
/// Shares served in one answer, at most.
const SHARE_LIMIT: usize = 50;
/// Join requests kept waiting at most.
const REQUEST_LIMIT: usize = 100;

/// One file a share serves.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Item {
    pub path: String,
    pub text: String,
}

/// What one share serves for a project.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Served {
    pub id: String,
    /// Whether a contributor may cache it on their machine.
    pub cache: bool,
    pub rules: Vec<Item>,
    pub documents: Vec<Item>,
    pub policies: Vec<Item>,
    /// Kits offered to the contributors: published, unrevoked versions
    /// only (spec 0009 K6); their files come from `kit_files`.
    #[serde(default)]
    pub kits: Vec<SharedKit>,
    /// Skills for the project's checkouts (spec 0029 O1); their files come
    /// from `skill_files`.
    #[serde(default)]
    pub skills: Vec<SharedSkill>,
    /// MCP servers for the project's checkouts (spec 0029 O2), each run
    /// only once the contributor accepted its version.
    #[serde(default)]
    pub servers: Vec<SharedServer>,
    /// Model profiles for tasks in the project (spec 0029 O2); a
    /// contributor's own profile of the same id comes first.
    #[serde(default)]
    pub models: Vec<SharedModel>,
}

/// A model profile a share offers: its `models/<id>.toml`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedModel {
    pub id: String,
    pub text: String,
}

/// An MCP server a share offers: its declaration, and the variable each
/// secret it lists goes in. The contributor gives their own values.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedServer {
    pub id: String,
    /// [`server_digest`] of the declaration and variables: the version a
    /// contributor accepts.
    pub digest: String,
    /// Its `mcp/<id>.toml`.
    pub text: String,
    #[serde(default)]
    pub variables: std::collections::BTreeMap<String, String>,
}

/// The version of a shared server: its declaration and the variables its
/// secrets go in, hashed together.
pub fn server_digest(text: &str, variables: &std::collections::BTreeMap<String, String>) -> String {
    let mut hasher = Sha256::new();
    hasher.update(text.as_bytes());
    for (id, variable) in variables {
        hasher.update([0]);
        hasher.update(id.as_bytes());
        hasher.update([0]);
        hasher.update(variable.as_bytes());
    }
    let hex: String = hasher
        .finalize()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("sha256:{hex}")
}

/// A skill a share offers: installed in the covered checkouts only.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedSkill {
    pub name: String,
    /// [`crate::application::skills::skill_digest`] of its folder.
    pub digest: String,
}

/// A shared skill with its files, as the organization's node sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillFiles {
    pub skill: SharedSkill,
    pub files: Vec<KitFile>,
}

/// A kit a share offers: its published version, which a contributor's
/// machine runs only after the person accepted that version.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SharedKit {
    pub name: String,
    pub version: String,
    pub digest: String,
    /// The machine that published it.
    pub publisher: String,
    pub at: String,
    /// Its `kit.toml`.
    pub manifest: String,
}

/// One file of a shared kit, its content in base64.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitFile {
    pub path: String,
    pub data: String,
}

/// A shared kit with its files, as the organization's node sends it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KitFiles {
    pub kit: SharedKit,
    pub files: Vec<KitFile>,
}

/// Bytes of a shared kit's files, all together; base64 makes the answer
/// a third larger, within a peer answer's 8 MB.
const KIT_FILES_LIMIT: usize = 5 * 1024 * 1024;

/// An invitation, as the node keeps it: the token's hash, never the token.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invitation {
    pub id: String,
    pub token_sha256: String,
    pub organization: String,
    pub projects: Vec<String>,
    /// The shares it grants; every share of the project when empty.
    #[serde(default)]
    pub shares: Vec<String>,
    /// When it can no longer be used.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    /// Joins left.
    pub uses: u32,
    /// When the grants it gives end.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub grant_expires: Option<String>,
}

/// A contributor's node asking to join.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct JoinRequest {
    pub node: String,
    pub fingerprint: String,
    /// Where the contributor's node listens, if it does.
    #[serde(default)]
    pub address: String,
    pub person: String,
    pub project: String,
    pub organization: String,
    pub time: String,
}

/// A share file of the organization workspace.
#[derive(Debug, Deserialize)]
struct ShareFile {
    id: String,
    audience: String,
    #[serde(default)]
    projects: Vec<String>,
    #[serde(default)]
    include: Vec<String>,
    #[serde(default)]
    cache: bool,
}

/// What the organization workspace at `root` serves for `project`: the
/// shares whose audience covers it, narrowed to `granted` unless empty.
/// Included files must be typed rules, documents, or policies inside the
/// workspace; secret-like files and links are left out; answers are
/// bounded by `SHARE_LIMIT` shares and `ANSWER_LIMIT` bytes.
pub fn serve(root: &Path, project: &str, granted: &[String]) -> Result<Vec<Served>, String> {
    let entries = space::scan(root)?.entries;
    let mut served = Vec::new();
    let mut budget = ANSWER_LIMIT;
    let mut skills: Option<Vec<crate::application::skills::Skill>> = None;
    for entry in entries
        .iter()
        .filter(|entry| entry.file_type == FileType::Share)
    {
        if served.len() >= SHARE_LIMIT || budget == 0 {
            break;
        }
        let Some(text) = read_bounded(&root.join(&entry.path)) else {
            continue;
        };
        let Ok(share) = toml::from_str::<ShareFile>(&text) else {
            continue;
        };
        let audience =
            share.audience == "contributors" && share.projects.iter().any(|p| p == project);
        if !audience || (!granted.is_empty() && !granted.contains(&share.id)) {
            continue;
        }
        let mut answer = Served {
            id: share.id.clone(),
            cache: share.cache,
            rules: Vec::new(),
            documents: Vec::new(),
            policies: Vec::new(),
            kits: Vec::new(),
            skills: Vec::new(),
            servers: Vec::new(),
            models: Vec::new(),
        };
        let mut out_of_budget = false;
        for path in &share.include {
            if let Some(skill) = skills
                .get_or_insert_with(|| crate::application::skills::list(root).unwrap_or_default())
                .iter()
                .find(|skill| skill.path == *path)
            {
                if let Some(shared) = shared_skill(root, skill) {
                    answer.skills.push(shared);
                }
                continue;
            }
            if let Some(name) = included_kit(path) {
                if let Some(kit) = shared_kit(root, name) {
                    if kit.manifest.len() > budget {
                        out_of_budget = true;
                        break;
                    }
                    budget -= kit.manifest.len();
                    answer.kits.push(kit);
                }
                continue;
            }
            let Some(kind) = entries
                .iter()
                .find(|entry| entry.path == *path)
                .map(|entry| entry.file_type)
            else {
                continue;
            };
            let safe = Path::new(path)
                .components()
                .all(|part| matches!(part, Component::Normal(_)));
            let name = path.rsplit('/').next().unwrap_or_default();
            if !safe || is_secret_like(name) {
                continue;
            }
            let file = root.join(path);
            if !fs::symlink_metadata(&file).is_ok_and(|metadata| metadata.is_file()) {
                continue;
            }
            let Some(mut text) = read_bounded(&file) else {
                continue;
            };
            if looks_like_secret(&text) {
                continue;
            }
            if text.len() > ITEM_LIMIT {
                let mut end = ITEM_LIMIT;
                while !text.is_char_boundary(end) {
                    end -= 1;
                }
                text.truncate(end);
                text.push_str("\n[cut by Igris]");
            }
            if text.len() > budget {
                out_of_budget = true;
                break;
            }
            budget -= text.len();
            let item = Item {
                path: path.clone(),
                text: match kind {
                    FileType::Rules | FileType::Document => {
                        crate::domain::space::body(&text).trim().to_owned()
                    }
                    _ => text,
                },
            };
            if kind == FileType::Mcp {
                if let Ok(file) = crate::domain::mcp::validate(&item.text) {
                    let declared = crate::application::secrets::variables(root)?;
                    let variables: std::collections::BTreeMap<String, String> = file
                        .secrets
                        .iter()
                        .filter_map(|id| {
                            declared
                                .iter()
                                .find(|(known, _)| known == id)
                                .map(|(_, variable)| (id.clone(), variable.clone()))
                        })
                        .collect();
                    answer.servers.push(SharedServer {
                        id: file.id,
                        digest: server_digest(&item.text, &variables),
                        text: item.text,
                        variables,
                    });
                }
                continue;
            }
            if kind == FileType::Model {
                if let Ok(model) = crate::domain::task_model::parse(&item.text) {
                    answer.models.push(SharedModel {
                        id: model.id,
                        text: item.text,
                    });
                }
                continue;
            }
            match kind {
                FileType::Rules => answer.rules.push(item),
                FileType::Document => answer.documents.push(item),
                FileType::Policy => answer.policies.push(item),
                _ => {}
            }
        }
        served.push(answer);
        if out_of_budget {
            break;
        }
    }
    Ok(served)
}

/// A workspace skill as a share offers it, when every file of its folder
/// may leave the workspace.
fn shared_skill(root: &Path, skill: &crate::application::skills::Skill) -> Option<SharedSkill> {
    let folder = root.join(&skill.path);
    let (_, refused) = crate::application::skills::contents(&folder).ok()?;
    refused.is_empty().then(|| SharedSkill {
        name: skill.name.clone(),
        digest: crate::application::skills::skill_digest(&folder),
    })
}

/// The files of the shared skill `name`, when a share covering `project`
/// (narrowed to `granted` unless empty) offers it: its folder without its
/// `skill.toml`; refused when a file may not leave the workspace or the
/// whole exceeds `KIT_FILES_LIMIT`.
pub fn skill_files(
    root: &Path,
    project: &str,
    granted: &[String],
    name: &str,
) -> Result<SkillFiles, String> {
    use base64::Engine as _;
    let skills = crate::application::skills::list(root)?;
    let skill = skills
        .iter()
        .find(|skill| skill.name == name)
        .filter(|skill| {
            shares_for(root, project, granted)
                .iter()
                .any(|share| share.include.contains(&skill.path))
        })
        .ok_or_else(|| format!("no share for `{project}` offers a skill `{name}`"))?;
    let folder = root.join(&skill.path);
    let (paths, refused) = crate::application::skills::contents(&folder)?;
    if let Some(reason) = refused.first() {
        return Err(format!("skill `{name}` is not served: {reason}"));
    }
    let mut files = Vec::new();
    let mut total = 0;
    for path in paths {
        let shown = path.to_string_lossy().replace('\\', "/");
        if shown == crate::domain::skill::SKILL_SETTINGS {
            continue;
        }
        let bytes = fs::read(folder.join(&path)).map_err(|error| error.to_string())?;
        total += bytes.len();
        if total > KIT_FILES_LIMIT {
            return Err(format!("skill `{name}` is too large to serve"));
        }
        files.push(KitFile {
            path: shown,
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        });
    }
    Ok(SkillFiles {
        skill: SharedSkill {
            name: name.to_owned(),
            digest: crate::application::skills::skill_digest(&folder),
        },
        files,
    })
}

/// The shares of the workspace at `root` whose audience covers `project`,
/// narrowed to `granted` unless empty.
fn shares_for(root: &Path, project: &str, granted: &[String]) -> Vec<ShareFile> {
    space::scan(root)
        .map(|scan| scan.entries)
        .unwrap_or_default()
        .iter()
        .filter(|entry| entry.file_type == FileType::Share)
        .filter_map(|entry| read_bounded(&root.join(&entry.path)))
        .filter_map(|text| toml::from_str::<ShareFile>(&text).ok())
        .filter(|share| {
            share.audience == "contributors"
                && share.projects.iter().any(|p| p == project)
                && (granted.is_empty() || granted.contains(&share.id))
        })
        .collect()
}

/// The kit a share's `include` entry names, as `kits/<name>`.
fn included_kit(path: &str) -> Option<&str> {
    path.strip_prefix("kits/")
        .filter(|name| is_plain_name(name))
}

/// The kit `name` of the organization workspace, when its files are the
/// content of a published, unrevoked version.
fn shared_kit(root: &Path, name: &str) -> Option<SharedKit> {
    use crate::application::{kit_versions, kits};
    if !is_plain_name(name) {
        return None;
    }
    let kits_dir = root.join("kits");
    let dir = kits_dir.join(name);
    let real = |path: &Path| fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_dir());
    if !real(&kits_dir) || !real(&dir) {
        return None;
    }
    let manifest = read_bounded(&dir.join("kit.toml"))?;
    if crate::domain::kit::validate(&manifest).ok()?.name != name {
        return None;
    }
    let digest = kits::digest(&dir).ok()?;
    let versions = kit_versions::load(root, name).ok()?;
    let published = versions
        .versions
        .iter()
        .find(|item| item.digest == digest && item.revoked.is_none())?;
    Some(SharedKit {
        name: name.to_owned(),
        version: published.version.clone(),
        digest,
        publisher: published.machine.clone(),
        at: published.at.clone(),
        manifest,
    })
}

/// The files of the kit `name`, when a share covering `project` (narrowed
/// to `granted` unless empty) offers it; refused when a file looks like a
/// secret or the whole exceeds `KIT_FILES_LIMIT`.
pub fn kit_files(
    root: &Path,
    project: &str,
    granted: &[String],
    name: &str,
) -> Result<KitFiles, String> {
    use base64::Engine as _;
    let offered = space::scan(root)?
        .entries
        .iter()
        .filter(|entry| entry.file_type == FileType::Share)
        .filter_map(|entry| read_bounded(&root.join(&entry.path)))
        .filter_map(|text| toml::from_str::<ShareFile>(&text).ok())
        .any(|share| {
            share.audience == "contributors"
                && share.projects.iter().any(|p| p == project)
                && (granted.is_empty() || granted.contains(&share.id))
                && share
                    .include
                    .iter()
                    .any(|path| included_kit(path) == Some(name))
        });
    let kit = offered
        .then(|| shared_kit(root, name))
        .flatten()
        .ok_or_else(|| format!("no share for `{project}` offers a published kit `{name}`"))?;
    let dir = root.join("kits").join(name);
    let mut files = Vec::new();
    let mut total = 0;
    for path in crate::application::kits::files(&dir)? {
        if let Some(reason) =
            crate::application::space_sync::refusal_reason(root, &format!("kits/{name}/{path}"))
        {
            return Err(format!("kit `{name}` is not served: {reason}"));
        }
        let bytes = fs::read(dir.join(&path)).map_err(|error| error.to_string())?;
        total += bytes.len();
        if total > KIT_FILES_LIMIT {
            return Err(format!("kit `{name}` is too large to serve"));
        }
        files.push(KitFile {
            path,
            data: base64::engine::general_purpose::STANDARD.encode(bytes),
        });
    }
    Ok(KitFiles { kit, files })
}

/// Writes a shared kit's files into `dir`, which must not exist yet;
/// a path that is not plainly inside it is refused. The caller checks the
/// digest of the result.
pub fn write_kit_files(files: &KitFiles, dir: &Path) -> Result<(), String> {
    write_files(&files.files, dir)
}

/// Writes files received from an organization's node into `dir`, which
/// must not exist yet; a path that is not plainly inside it is refused.
pub fn write_files(files: &[KitFile], dir: &Path) -> Result<(), String> {
    use base64::Engine as _;
    if dir.exists() {
        return Err(format!("{} already exists", dir.display()));
    }
    for file in files {
        let parts: Vec<&str> = file.path.split('/').collect();
        if parts.iter().any(|part| {
            !Path::new(part)
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
                || part.is_empty()
                || part.contains(['\\', ':'])
        }) {
            return Err(format!("refused kit file path `{}`", file.path));
        }
        let bytes = base64::engine::general_purpose::STANDARD
            .decode(&file.data)
            .map_err(|error| format!("kit file `{}`: {error}", file.path))?;
        let target = parts
            .iter()
            .fold(dir.to_path_buf(), |path, part| path.join(part));
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        fs::write(&target, bytes)
            .map_err(|error| format!("cannot write {}: {error}", target.display()))?;
    }
    Ok(())
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Invitations {
    #[serde(default)]
    invitations: Vec<Invitation>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Requests {
    #[serde(default)]
    requests: Vec<JoinRequest>,
}

/// The organization state of the node whose registry is `registry_path`:
/// machine state beside the registry.
pub fn state_dir(registry_path: &Path) -> std::path::PathBuf {
    registry_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("organization")
}

/// The organization this node serves, once `open` made it accept join
/// requests; `None` otherwise.
pub fn serving(state: &Path) -> Option<String> {
    let text = fs::read_to_string(state.join("organization.toml")).ok()?;
    let table: toml::Table = toml::from_str(&text).ok()?;
    table
        .get("id")
        .and_then(toml::Value::as_str)
        .filter(|id| is_plain_name(id))
        .map(str::to_owned)
}

/// Makes this node serve `organization` and accept join requests.
pub fn open(state: &Path, organization: &str) -> Result<(), String> {
    if !is_plain_name(organization) {
        return Err(format!("organization `{organization}` must be a plain id"));
    }
    write(
        &state.join("organization.toml"),
        &format!(
            "# This node serves the organization's shares and accepts join requests.\nid = {}\n",
            toml::Value::String(organization.to_owned())
        ),
    )
}

/// Serializes the read-change-write of the organization's state files in
/// this process, so simultaneous joins cannot both spend one use.
static STATE: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn state_lock() -> std::sync::MutexGuard<'static, ()> {
    STATE
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Keeps an invitation (its token only as a hash).
pub fn invite(state: &Path, invitation: Invitation) -> Result<(), String> {
    if !is_plain_name(&invitation.organization)
        || invitation.projects.is_empty()
        || !invitation
            .projects
            .iter()
            .all(|project| is_plain_name(project))
        || !invitation.shares.iter().all(|share| is_plain_name(share))
        || invitation.uses == 0
    {
        return Err(
            "an invitation names its organization, one or more projects, and at least one use"
                .to_owned(),
        );
    }
    let _guard = state_lock();
    let path = state.join("invitations.toml");
    let mut kept: Invitations = load(&path)?;
    kept.invitations.retain(|known| known.id != invitation.id);
    kept.invitations.push(invitation);
    save(&path, &kept)
}

/// Uses one join of the invitation whose token is `token`, for `project`,
/// when it is still valid at `now`; spent and expired invitations go.
pub fn redeem(
    state: &Path,
    token: &str,
    project: &str,
    now: &str,
) -> Result<Option<Invitation>, String> {
    let _guard = state_lock();
    let path = state.join("invitations.toml");
    let mut kept: Invitations = load(&path)?;
    let hash = token_hash(token);
    let before = kept.invitations.len();
    kept.invitations
        .retain(|known| known.uses > 0 && known.expires.as_deref().is_none_or(|end| end > now));
    let mut found = None;
    if let Some(known) = kept.invitations.iter_mut().find(|known| {
        same(&known.token_sha256, &hash) && known.projects.iter().any(|p| p == project)
    }) {
        known.uses -= 1;
        found = Some(known.clone());
    }
    kept.invitations.retain(|known| known.uses > 0);
    if found.is_some() || kept.invitations.len() != before {
        save(&path, &kept)?;
    }
    Ok(found)
}

/// Compares two hashes without stopping at the first difference.
fn same(left: &str, right: &str) -> bool {
    left.len() == right.len()
        && left
            .bytes()
            .zip(right.bytes())
            .fold(0u8, |acc, (a, b)| acc | (a ^ b))
            == 0
}

/// Keeps a join request for an admin; one per node, at most
/// `REQUEST_LIMIT` waiting.
pub fn record_request(state: &Path, request: JoinRequest) -> Result<(), String> {
    if !is_plain_name(&request.node)
        || !is_fingerprint(&request.fingerprint)
        || !is_plain_name(&request.project)
        || request.person.chars().count() > 100
        || request.address.len() > 100
        || request.person.chars().any(char::is_control)
        || request.address.chars().any(char::is_control)
    {
        return Err(
            "a join request needs a plain node id, a fingerprint, a plain project id, and a name and address without control characters"
                .to_owned(),
        );
    }
    let _guard = state_lock();
    let path = state.join("requests.toml");
    let mut kept: Requests = load(&path)?;
    kept.requests.retain(|known| known.node != request.node);
    if kept.requests.len() >= REQUEST_LIMIT {
        return Err("too many join requests are waiting".to_owned());
    }
    kept.requests.push(request);
    save(&path, &kept)
}

/// The join requests waiting for an admin.
pub fn requests(state: &Path) -> Result<Vec<JoinRequest>, String> {
    Ok(load::<Requests>(&state.join("requests.toml"))?.requests)
}

/// Removes and returns the request of `node`.
pub fn take_request(state: &Path, node: &str) -> Result<JoinRequest, String> {
    let _guard = state_lock();
    let path = state.join("requests.toml");
    let mut kept: Requests = load(&path)?;
    let index = kept
        .requests
        .iter()
        .position(|known| known.node == node)
        .ok_or_else(|| format!("no join request from `{node}`"))?;
    let request = kept.requests.remove(index);
    save(&path, &kept)?;
    Ok(request)
}

/// Lets the requesting node receive `shares` (every share of the project
/// when empty) of its project: adds it as a peer and grants `shares`.
/// A node id already paired with another key is refused.
pub fn admit(
    registry_path: &Path,
    request: &JoinRequest,
    shares: &[String],
    grant_expires: Option<&str>,
    now: &str,
) -> Result<(), String> {
    let peer = Peer {
        id: request.node.clone(),
        address: if request.address.is_empty() {
            "0.0.0.0:0".to_owned()
        } else {
            request.address.clone()
        },
        fingerprint: request.fingerprint.clone(),
        grants: Vec::new(),
    };
    let known = crate::application::registry::load(registry_path)?;
    match known.peer(&peer.id) {
        Some(existing) if existing.fingerprint != peer.fingerprint => {
            return Err(format!(
                "node `{}` is already paired with another key; unpair it first",
                peer.id
            ));
        }
        Some(_) => {}
        None => node::add_peer(registry_path, &peer, false)?,
    }
    node::grant(
        registry_path,
        &peer.id,
        &node::GrantChange {
            organization: &request.organization,
            capabilities: &[Capability::Shares],
            expires: grant_expires,
            projects: std::slice::from_ref(&request.project),
            shares,
            session: None,
        },
        now,
    )?;
    Ok(())
}

fn load<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> Result<T, String> {
    match fs::read_to_string(path) {
        Ok(text) => toml::from_str(&text).map_err(|error| format!("{}: {error}", path.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(T::default()),
        Err(error) => Err(format!("cannot read {}: {error}", path.display())),
    }
}

fn save<T: Serialize>(path: &Path, value: &T) -> Result<(), String> {
    let text = toml::to_string(value).map_err(|error| error.to_string())?;
    write(path, &text)
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    fs::write(path, text).map_err(|error| format!("cannot write {}: {error}", path.display()))
}

fn read_bounded(path: &Path) -> Option<String> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(ITEM_LIMIT as u64 * 4)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

/// The sha256 of an invitation token, in hex.
pub fn token_hash(token: &str) -> String {
    Sha256::digest(token.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::space::WorkspaceKind;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp(name: &str) -> TempDir {
        let dir = std::env::temp_dir().join(format!("igris-org-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        TempDir(dir)
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        fs::write(path, text).expect("write");
    }

    /// An organization workspace with two shares: `engineering` for
    /// `billing`, `ops` for `infra`.
    fn organization(dir: &Path) -> PathBuf {
        let root = dir.join("acme");
        space::init(&root, WorkspaceKind::Organization, "Acme").expect("init");
        put(
            &root.join("documents/glossary.md"),
            "---\ntype: document\nschema: 1\nscope: organization:acme\n---\n# Glossary\n\nA ledger is the book of accounts.\n",
        );
        put(
            &root.join("documents/secret.md"),
            "# Ops\n\nglpat-abcdefghijklmnopqrstuvwxyz\n",
        );
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"AGENTS.md\", \"documents/glossary.md\", \"documents/secret.md\", \"../outside.md\"]\ncache = true\n",
        );
        put(
            &root.join("shares/ops.toml"),
            "type = \"share\"\nschema = 1\nid = \"ops\"\naudience = \"contributors\"\nprojects = [\"infra\"]\ninclude = [\"AGENTS.md\"]\n",
        );
        put(&dir.join("outside.md"), "# Outside\n");
        root
    }

    #[test]
    fn a_project_gets_only_its_granted_shares_and_safe_files() {
        let dir = temp("serve");
        let root = organization(&dir.0);
        let served = serve(&root, "billing", &[]).expect("serve");
        assert_eq!(served.len(), 1, "{served:#?}");
        let engineering = &served[0];
        assert_eq!(engineering.id, "engineering");
        assert!(engineering.cache);
        assert_eq!(engineering.rules.len(), 1);
        assert!(
            engineering.rules[0].text.contains("Write here how agents"),
            "{engineering:#?}"
        );
        assert_eq!(
            engineering.documents.len(),
            1,
            "no secret, nothing outside: {engineering:#?}"
        );
        assert!(engineering.documents[0].text.contains("A ledger"));
        assert!(
            serve(&root, "billing", &["ops".to_owned()])
                .expect("narrowed")
                .is_empty()
        );
        assert!(serve(&root, "site", &[]).expect("other").is_empty());
        let ops = serve(&root, "infra", &[]).expect("infra");
        assert_eq!(ops.len(), 1);
        assert!(!ops[0].cache, "caching is off unless the share allows it");
    }

    /// A kit in the organization workspace, published as `version` unless
    /// `published` is false, revoked when `revoked` is set.
    fn org_kit(root: &Path, name: &str, published: bool, revoked: bool) -> String {
        let dir = root.join("kits").join(name);
        put(
            &dir.join("kit.toml"),
            &format!(
                "type = \"kit\"\nschema = 1\nname = \"{name}\"\nversion = \"1.0.0\"\ndescription = \"Reports.\"\n[runtime]\nkind = \"none\"\n[[functions]]\nname = \"run\"\nrun = [\"sh\", \"{{kit}}/main.sh\"]\n"
            ),
        );
        put(&dir.join("main.sh"), "echo report\n");
        let digest = crate::application::kits::digest(&dir).expect("digest");
        if published {
            let revoked = if revoked {
                ", \"revoked\": \"2026-12-24T00:00:00Z\""
            } else {
                ""
            };
            put(
                &root.join(format!("kits/{name}.versions.json")),
                &format!(
                    "{{\"versions\": [{{\"version\": \"1.0.0\", \"digest\": \"{digest}\", \"machine\": \"hq\", \"at\": \"2026-12-24T00:00:00Z\"{revoked}}}]}}"
                ),
            );
        }
        digest
    }

    #[test]
    fn a_share_offers_its_published_kits_and_serves_their_files() {
        let dir = temp("serve-kits");
        let root = organization(&dir.0);
        let digest = org_kit(&root, "report", true, false);
        org_kit(&root, "draft", false, false);
        org_kit(&root, "gone", true, true);
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"AGENTS.md\", \"kits/report\", \"kits/draft\", \"kits/gone\", \"kits/missing\"]\n",
        );
        let served = serve(&root, "billing", &[]).expect("serve");
        let kits = &served[0].kits;
        assert_eq!(
            kits.len(),
            1,
            "only the published, unrevoked kit: {kits:#?}"
        );
        assert_eq!(kits[0].name, "report");
        assert_eq!(kits[0].version, "1.0.0");
        assert_eq!(kits[0].digest, digest);
        assert_eq!(kits[0].publisher, "hq");
        assert!(kits[0].manifest.contains("name = \"report\""));

        let files = kit_files(&root, "billing", &[], "report").expect("files");
        assert_eq!(files.kit.digest, digest);
        let paths: Vec<&str> = files.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["kit.toml", "main.sh"]);
        let copy = dir.0.join("copy");
        write_kit_files(&files, &copy).expect("write");
        assert_eq!(
            crate::application::kits::digest(&copy).expect("digest"),
            digest,
            "the copy matches what was published"
        );
        for (project, granted, name) in [
            ("billing", &[][..], "draft"),
            ("billing", &[][..], "gone"),
            ("infra", &[][..], "report"),
            ("billing", &["ops".to_owned()][..], "report"),
        ] {
            assert!(
                kit_files(&root, project, granted, name).is_err(),
                "{project} {granted:?} {name}"
            );
        }
        // Content changed after publishing is not what was published.
        put(&root.join("kits/report/main.sh"), "echo changed\n");
        assert!(
            serve(&root, "billing", &[]).expect("serve")[0]
                .kits
                .is_empty()
        );
        assert!(kit_files(&root, "billing", &[], "report").is_err());
    }

    #[test]
    fn a_share_offers_its_skills_and_serves_their_files() {
        let dir = temp("serve-skills");
        let root = organization(&dir.0);
        put(
            &root.join("skills/review/SKILL.md"),
            "---\nname: review\ndescription: Review a change the Acme way.\n---\n# Review\n",
        );
        put(&root.join("skills/review/checklist.md"), "- tests\n");
        put(
            &root.join("skills/review/skill.toml"),
            "type = \"skill\"\nschema = 1\nscope = \"organization:acme\"\n",
        );
        put(
            &root.join("skills/leaky/SKILL.md"),
            "---\nname: leaky\ndescription: Leaks.\n---\n# Leaky\n",
        );
        put(&root.join("skills/leaky/.env"), "TOKEN=x\n");
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"AGENTS.md\", \"skills/review\", \"skills/leaky\", \"skills/missing\"]\n",
        );
        let served = serve(&root, "billing", &[]).expect("serve");
        let names: Vec<&str> = served[0]
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect();
        assert_eq!(
            names,
            ["review"],
            "a skill with a refused file is not offered"
        );
        let review = &served[0].skills[0];
        assert_eq!(
            review.digest,
            crate::application::skills::skill_digest(&root.join("skills/review"))
        );
        let files = skill_files(&root, "billing", &[], "review").expect("files");
        let paths: Vec<&str> = files.files.iter().map(|file| file.path.as_str()).collect();
        assert_eq!(paths, ["SKILL.md", "checklist.md"], "never its skill.toml");
        let copy = dir.0.join("copy");
        write_files(&files.files, &copy).expect("write");
        assert_eq!(
            crate::application::skills::skill_digest(&copy),
            review.digest,
            "the copy is what the share offers"
        );
        let leaky = skill_files(&root, "billing", &[], "leaky").expect_err("secret-like file");
        assert!(leaky.contains(".env"), "{leaky}");
        for (project, granted) in [("infra", &[][..]), ("billing", &["ops".to_owned()][..])] {
            assert!(
                skill_files(&root, project, granted, "review").is_err(),
                "{project} {granted:?}"
            );
        }
    }

    #[test]
    fn a_share_offers_its_mcp_servers_with_the_variables_of_their_secrets() {
        let dir = temp("serve-mcp");
        let root = organization(&dir.0);
        put(
            &root.join("mcp/penpot.toml"),
            "type = \"mcp\"\nschema = 1\nid = \"penpot\"\ncommand = [\"npx\", \"penpot-mcp\"]\nsecrets = [\"penpot\"]\nscope = \"organization:acme\"\n",
        );
        put(
            &root.join("mcp/docs.toml"),
            "type = \"mcp\"\nschema = 1\nid = \"docs\"\nurl = \"https://docs.example/mcp\"\n",
        );
        put(
            &root.join("secrets/figma.toml"),
            "type = \"secret\"\nschema = 1\nid = \"figma\"\nscope = \"organization:acme\"\nenv = \"FIGMA_TOKEN\"\n",
        );
        put(
            &root.join("secrets/penpot.toml"),
            "type = \"secret\"\nschema = 1\nid = \"penpot\"\nscope = \"organization:acme\"\nenv = \"PENPOT_TOKEN\"\n",
        );
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"mcp/penpot.toml\", \"mcp/docs.toml\", \"secrets/penpot.toml\"]\n",
        );
        space::check(&root).expect("catalog");
        let served = serve(&root, "billing", &[]).expect("serve");
        let ids: Vec<&str> = served[0]
            .servers
            .iter()
            .map(|server| server.id.as_str())
            .collect();
        assert_eq!(ids, ["penpot", "docs"]);
        let penpot = &served[0].servers[0];
        assert_eq!(
            penpot.variables,
            [("penpot".to_owned(), "PENPOT_TOKEN".to_owned())]
                .into_iter()
                .collect::<std::collections::BTreeMap<_, _>>()
        );
        assert!(penpot.text.contains("penpot-mcp"));
        assert!(penpot.digest.starts_with("sha256:"), "{}", penpot.digest);
        assert_ne!(penpot.digest, served[0].servers[1].digest);
        assert!(
            served[0].policies.is_empty() && served[0].documents.is_empty(),
            "a secret's description is never served"
        );
        let mut changed = penpot.clone();
        changed
            .variables
            .insert("penpot".to_owned(), "OTHER".to_owned());
        assert_ne!(
            server_digest(&changed.text, &changed.variables),
            penpot.digest,
            "another variable is another version"
        );
    }

    #[test]
    fn a_share_offers_its_valid_model_profiles() {
        let dir = temp("serve-models");
        let root = organization(&dir.0);
        put(
            &root.join("models/kimi.toml"),
            "type = \"model\"\nschema = 1\nid = \"kimi\"\n[harnesses]\nopencode = \"moonshotai/kimi-k2\"\n",
        );
        put(
            &root.join("models/bad.toml"),
            "type = \"model\"\nschema = 1\nid = \"bad\"\n[harnesses]\ncodex = \"--yolo\"\n",
        );
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"models/kimi.toml\", \"models/bad.toml\"]\n",
        );
        let served = serve(&root, "billing", &[]).expect("serve");
        let ids: Vec<&str> = served[0]
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect();
        assert_eq!(
            ids,
            ["kimi"],
            "a profile that fails its check is not offered"
        );
        assert!(served[0].models[0].text.contains("moonshotai/kimi-k2"));
        assert!(served[0].policies.is_empty() && served[0].documents.is_empty());
    }

    #[test]
    fn received_kit_files_stay_inside_their_folder() {
        let dir = temp("kit-paths");
        let kit = SharedKit {
            name: "k".to_owned(),
            version: "1.0.0".to_owned(),
            digest: "sha256:00".to_owned(),
            publisher: "hq".to_owned(),
            at: String::new(),
            manifest: String::new(),
        };
        for path in [
            "../evil",
            "/abs",
            "a//b",
            "a\\..\\b",
            "C:/x",
            "file.txt:stream",
            "",
        ] {
            let files = KitFiles {
                kit: kit.clone(),
                files: vec![KitFile {
                    path: path.to_owned(),
                    data: "eA==".to_owned(),
                }],
            };
            let target = dir.0.join(format!("t{}", path.len()));
            assert!(write_kit_files(&files, &target).is_err(), "{path}");
        }
        assert!(!dir.0.join("evil").exists());
    }

    #[test]
    fn shares_are_capped_in_one_answer() {
        let dir = temp("serve-cap");
        let root = organization(&dir.0);
        for i in 0..(SHARE_LIMIT + 10) {
            put(
                &root.join(format!("shares/s{i:02}.toml")),
                &format!(
                    "type = \"share\"\nschema = 1\nid = \"s{i:02}\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"AGENTS.md\"]\n"
                ),
            );
        }
        let served = serve(&root, "billing", &[]).expect("serve");
        assert_eq!(served.len(), SHARE_LIMIT, "shares are capped");
        assert_eq!(served[0].id, "engineering");
        assert_eq!(served[SHARE_LIMIT - 1].id, "s48");
    }

    #[test]
    fn serving_stops_when_the_text_budget_is_spent() {
        let dir = temp("serve-budget");
        let root = organization(&dir.0);
        let header = "---\ntype: document\nschema: 1\nscope: organization:acme\n---\n";
        let text = format!("{header}{}", "a".repeat(ITEM_LIMIT - header.len()));
        assert_eq!(text.len(), ITEM_LIMIT);
        put(&root.join("documents/big.md"), &text);
        for i in 0..6 {
            put(
                &root.join(format!("shares/b{i:02}.toml")),
                &format!(
                    "type = \"share\"\nschema = 1\nid = \"b{i:02}\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"documents/big.md\"]\n"
                ),
            );
        }
        let served = serve(&root, "billing", &[]).expect("serve");
        assert_eq!(
            served.len(),
            ANSWER_LIMIT / ITEM_LIMIT,
            "no shares once the 64 KiB budget is spent"
        );
    }

    fn invitation(token: &str, uses: u32, expires: Option<&str>) -> Invitation {
        Invitation {
            id: "i1".to_owned(),
            token_sha256: token_hash(token),
            organization: "acme".to_owned(),
            projects: vec!["billing".to_owned()],
            shares: vec!["engineering".to_owned()],
            expires: expires.map(str::to_owned),
            uses,
            grant_expires: None,
        }
    }

    #[test]
    fn an_invitation_is_kept_hashed_and_used_within_its_limits() {
        let dir = temp("invite");
        let state = dir.0.join("organization");
        invite(&state, invitation("t0k3n", 1, Some("2027-01-01T00:00:00Z"))).expect("invite");
        let stored = fs::read_to_string(state.join("invitations.toml")).expect("stored");
        assert!(!stored.contains("t0k3n"), "{stored}");
        let now = "2026-12-23T12:00:00Z";
        assert_eq!(
            redeem(&state, "wrong", "billing", now).expect("wrong"),
            None
        );
        assert_eq!(redeem(&state, "t0k3n", "site", now).expect("project"), None);
        let used = redeem(&state, "t0k3n", "billing", now)
            .expect("redeem")
            .expect("valid");
        assert_eq!(used.shares, ["engineering"]);
        assert_eq!(
            redeem(&state, "t0k3n", "billing", now).expect("again"),
            None,
            "one use"
        );

        invite(&state, invitation("late", 5, Some("2026-01-01T00:00:00Z"))).expect("invite");
        assert_eq!(
            redeem(&state, "late", "billing", now).expect("expired"),
            None
        );
    }

    #[test]
    fn a_one_use_invitation_admits_one_of_many_simultaneous_joins() {
        let dir = temp("invite-race");
        let state = dir.0.join("organization");
        for _ in 0..5 {
            invite(&state, invitation("race", 1, None)).expect("invite");
            let start = std::sync::Arc::new(std::sync::Barrier::new(8));
            let joins: Vec<_> = (0..8)
                .map(|_| {
                    let state = state.clone();
                    let start = start.clone();
                    std::thread::spawn(move || {
                        start.wait();
                        redeem(&state, "race", "billing", "2026-12-23T12:00:00Z")
                            .ok()
                            .flatten()
                            .is_some()
                    })
                })
                .collect();
            let admitted = joins
                .into_iter()
                .map(|join| join.join().expect("thread"))
                .filter(|admitted| *admitted)
                .count();
            assert_eq!(admitted, 1);
        }
    }

    #[test]
    fn join_requests_wait_for_an_admin() {
        let dir = temp("requests");
        let state = dir.0.join("organization");
        let request = JoinRequest {
            node: "laptop".to_owned(),
            fingerprint: format!("sha256:{}", "ab".repeat(32)),
            address: String::new(),
            person: "Doni".to_owned(),
            project: "billing".to_owned(),
            organization: "acme".to_owned(),
            time: "2026-12-23T12:00:00Z".to_owned(),
        };
        record_request(&state, request.clone()).expect("record");
        record_request(&state, request.clone()).expect("again replaces");
        assert_eq!(requests(&state).expect("list"), vec![request.clone()]);
        assert_eq!(take_request(&state, "laptop").expect("take"), request);
        assert!(requests(&state).expect("empty").is_empty());
        assert!(take_request(&state, "laptop").is_err());
        let mut bad = request.clone();
        bad.node = "../x".to_owned();
        assert!(record_request(&state, bad).is_err());
        // An unknown node's words reach an admin's terminal: no control
        // characters.
        let mut bad = request.clone();
        bad.person = "Doni\u{1b}[2J".to_owned();
        assert!(record_request(&state, bad).is_err());
        let mut bad = request;
        bad.address = "10.0.0.1:1\u{7}".to_owned();
        assert!(record_request(&state, bad).is_err());
    }
}
