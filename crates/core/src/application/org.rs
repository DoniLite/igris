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
}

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
        };
        let mut out_of_budget = false;
        for path in &share.include {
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
    {
        return Err(
            "a join request needs a plain node id, a fingerprint, and a plain project id"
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
        let mut bad = request;
        bad.node = "../x".to_owned();
        assert!(record_request(&state, bad).is_err());
    }
}
