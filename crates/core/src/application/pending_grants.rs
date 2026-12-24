//! Pending peer grants requested from chat (spec 0010 G2). One JSON file
//! per request in `pending-grants/` next to the registry, readable only by
//! the user; no grant applies until a person confirms it in a terminal.

use crate::adapters::clock;
use crate::application::node::{GrantChange, grant};
use crate::domain::peer::Capability;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// How long a pending grant waits for a person to confirm or refuse it.
pub const PENDING_SECONDS: u64 = 10 * 60;
/// Characters in a pending grant id: lowercase letters and digits.
const ID_LEN: usize = 8;
const ALPHABET: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";

/// One grant request waiting for a person in a terminal.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PendingGrant {
    pub id: String,
    pub peer: String,
    pub organization: String,
    pub capabilities: Vec<Capability>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// When the grant itself ends, once confirmed.
    pub grant_expires: String,
    /// Who asked for it, from the MCP server's `actor()`.
    pub requested_by: String,
    pub created: String,
    /// When this pending request expires (10 minutes after creation).
    pub expires: String,
}

impl PendingGrant {
    pub fn expired(&self, now: &str) -> bool {
        self.expires.as_str() <= now
    }
}

/// What `confirm` did.
#[derive(Debug)]
pub enum Decision {
    Applied(PendingGrant),
    Expired(PendingGrant),
}

/// What to store when an agent asks for a grant that a person must confirm.
pub struct Request<'a> {
    pub peer: &'a str,
    pub organization: &'a str,
    pub capabilities: &'a [Capability],
    pub projects: &'a [String],
    pub session: Option<&'a str>,
    /// The computed end of the grant, at most the owner's chat grant limit.
    pub grant_expires: &'a str,
    pub requested_by: &'a str,
}

/// `pending-grants/` beside the registry.
pub fn dir(registry_path: &Path) -> Result<PathBuf, String> {
    let parent = registry_path
        .parent()
        .ok_or_else(|| "registry path has no parent directory".to_owned())?;
    let dir = parent.join("pending-grants");
    if let Ok(meta) = fs::symlink_metadata(&dir) {
        if meta.file_type().is_symlink() {
            return Err(format!(
                "{} is a link: Igris does not keep pending grants there",
                dir.display()
            ));
        }
    } else {
        fs::create_dir_all(&dir)
            .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))
                .map_err(|error| format!("cannot protect {}: {error}", dir.display()))?;
        }
    }
    Ok(dir)
}

/// Stores one pending grant and returns it; grants nothing.
pub fn create(registry_path: &Path, request: Request<'_>) -> Result<PendingGrant, String> {
    let dir = dir(registry_path)?;
    let seconds = unix_now();
    let created = clock::format_utc(seconds);
    let expires = clock::format_utc(seconds + PENDING_SECONDS);
    for _ in 0..16 {
        let id = new_id();
        let path = file(&dir, &id)?;
        let pending = PendingGrant {
            id: id.clone(),
            peer: request.peer.to_owned(),
            organization: request.organization.to_owned(),
            capabilities: request.capabilities.to_vec(),
            projects: request.projects.to_vec(),
            session: request.session.map(str::to_owned),
            grant_expires: request.grant_expires.to_owned(),
            requested_by: request.requested_by.to_owned(),
            created: created.clone(),
            expires: expires.clone(),
        };
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    if let Err(error) = file.set_permissions(fs::Permissions::from_mode(0o600)) {
                        let _ = fs::remove_file(&path);
                        return Err(format!("cannot protect {}: {error}", path.display()));
                    }
                }
                use std::io::Write;
                if let Err(error) =
                    writeln!(file, "{}", serde_json::to_string(&pending).expect("json"))
                {
                    let _ = fs::remove_file(&path);
                    return Err(format!("cannot write {}: {error}", path.display()));
                }
                return Ok(pending);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(format!("cannot create {}: {error}", path.display())),
        }
    }
    Err("could not choose an unused pending grant id".to_owned())
}

/// The pending grants still waiting, oldest first (expired ones left out).
pub fn list(registry_path: &Path) -> Result<Vec<PendingGrant>, String> {
    let dir = dir(registry_path)?;
    let now = clock::now();
    let mut pending = Vec::new();
    for entry in
        fs::read_dir(&dir).map_err(|error| format!("cannot read {}: {error}", dir.display()))?
    {
        let Ok(entry) = entry else { continue };
        let path = entry.path();
        if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let Ok(granted) = serde_json::from_str::<PendingGrant>(&text) else {
            continue;
        };
        if granted.id
            == entry
                .file_name()
                .to_string_lossy()
                .trim_end_matches(".json")
            && !granted.expired(&now)
        {
            pending.push(granted);
        }
    }
    pending.sort_by(|a, b| (&a.created, &a.id).cmp(&(&b.created, &b.id)));
    Ok(pending)
}

/// One pending grant by id, or `None` when it does not exist.
pub fn load(registry_path: &Path, id: &str) -> Result<Option<PendingGrant>, String> {
    let path = file(&dir(registry_path)?, id)?;
    if !path.exists() {
        return Ok(None);
    }
    if !fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file()) {
        return Err(format!(
            "{} is a link: Igris does not read pending grants through it",
            path.display()
        ));
    }
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    let pending: PendingGrant = serde_json::from_str(&text)
        .map_err(|error| format!("invalid pending grant {}: {error}", path.display()))?;
    if pending.id != id {
        return Err(format!("pending grant {} names another id", path.display()));
    }
    Ok(Some(pending))
}

/// Applies a non-expired pending grant, then deletes it. An expired one is
/// refused and deleted.
pub fn confirm(registry_path: &Path, id: &str) -> Result<Decision, String> {
    let Some(pending) = load(registry_path, id)? else {
        return Err(format!("no pending grant `{id}`"));
    };
    let now = clock::now();
    if pending.expired(&now) || pending.grant_expires <= now {
        let path = file(&dir(registry_path)?, id)?;
        fs::remove_file(&path)
            .map_err(|error| format!("cannot remove {}: {error}", path.display()))?;
        return Ok(Decision::Expired(pending));
    }
    grant(
        registry_path,
        &pending.peer,
        &GrantChange {
            organization: &pending.organization,
            capabilities: &pending.capabilities,
            expires: Some(&pending.grant_expires),
            projects: &pending.projects,
            shares: &[],
            session: pending.session.as_deref(),
        },
        &now,
    )?;
    let path = file(&dir(registry_path)?, id)?;
    fs::remove_file(&path).map_err(|error| format!("cannot remove {}: {error}", path.display()))?;
    Ok(Decision::Applied(pending))
}

/// Deletes a pending grant without granting anything.
pub fn refuse(registry_path: &Path, id: &str) -> Result<PendingGrant, String> {
    let Some(pending) = load(registry_path, id)? else {
        return Err(format!("no pending grant `{id}`"));
    };
    let path = file(&dir(registry_path)?, id)?;
    fs::remove_file(&path).map_err(|error| format!("cannot remove {}: {error}", path.display()))?;
    Ok(pending)
}

fn is_id(id: &str) -> bool {
    id.len() == ID_LEN
        && id
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit())
}

fn file(dir: &Path, id: &str) -> Result<PathBuf, String> {
    if !is_id(id) {
        return Err(format!("invalid pending grant id `{id}`"));
    }
    Ok(dir.join(format!("{id}.json")))
}

fn new_id() -> String {
    (0..ID_LEN)
        .map(|_| ALPHABET[clock::random_u16() as usize % ALPHABET.len()] as char)
        .collect()
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::registry;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("igris-pending-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("dir");
            fs::write(
                dir.join("registry.toml"),
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n\
                 [[peers]]\nid = \"cloud-1\"\naddress = \"127.0.0.1:7843\"\nfingerprint = \"sha256:abababababababababababababababababababababababababababababababab\"\n",
            )
            .expect("registry");
            Fixture(dir)
        }

        fn path(&self) -> PathBuf {
            self.0.join("registry.toml")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn request<'a>(grant_expires: &'a str) -> Request<'a> {
        Request {
            peer: "cloud-1",
            organization: "Gurren",
            capabilities: &[Capability::Context, Capability::Tasks],
            projects: &[],
            session: None,
            grant_expires,
            requested_by: "mcp:codex",
        }
    }

    #[test]
    fn a_pending_grant_waits_ten_minutes_and_is_applied_on_confirm() {
        let fixture = Fixture::new("confirm");
        let end = clock::format_utc(unix_now() + 3600);
        let pending = create(&fixture.path(), request(&end)).expect("create");
        assert_eq!(pending.id.len(), 8);
        assert!(is_id(&pending.id));
        assert_eq!("mcp:codex", pending.requested_by);
        let left = expiry(&pending.expires) - unix_now();
        assert!((590..=600).contains(&left), "{left}s");
        assert_eq!(
            list(&fixture.path()).expect("list"),
            std::slice::from_ref(&pending)
        );
        assert!(
            registry::load(&fixture.path())
                .expect("registry")
                .peer("cloud-1")
                .expect("peer")
                .grants
                .is_empty(),
            "a pending grant grants nothing"
        );

        match confirm(&fixture.path(), &pending.id).expect("confirm") {
            Decision::Applied(applied) => assert_eq!(applied.id, pending.id),
            Decision::Expired(_) => panic!("a fresh pending grant expired"),
        }
        let peer = registry::load(&fixture.path())
            .expect("registry")
            .peer("cloud-1")
            .cloned()
            .expect("peer");
        assert_eq!(peer.grants.len(), 1);
        assert_eq!(
            peer.grants[0].capabilities,
            vec![Capability::Context, Capability::Tasks]
        );
        assert_eq!(peer.grants[0].expires.as_deref(), Some(end.as_str()));
        assert!(list(&fixture.path()).expect("list").is_empty());
        assert!(confirm(&fixture.path(), &pending.id).is_err());
    }

    #[test]
    fn an_expired_pending_grant_is_refused_and_deleted() {
        let fixture = Fixture::new("expired");
        let end = clock::format_utc(unix_now() + 3600);
        let pending = create(&fixture.path(), request(&end)).expect("create");
        let path = fixture
            .0
            .join("pending-grants")
            .join(format!("{}.json", pending.id));
        let mut text: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(&path).expect("read")).expect("json");
        text["expires"] = serde_json::json!("2020-01-01T00:00:00Z");
        fs::write(&path, text.to_string()).expect("expire");
        assert!(list(&fixture.path()).expect("list").is_empty());
        match confirm(&fixture.path(), &pending.id).expect("confirm") {
            Decision::Expired(expired) => assert_eq!(expired.id, pending.id),
            Decision::Applied(_) => panic!("an expired grant was applied"),
        }
        assert!(!path.exists());
        assert!(
            registry::load(&fixture.path())
                .expect("registry")
                .peer("cloud-1")
                .expect("peer")
                .grants
                .is_empty()
        );
    }

    #[test]
    fn refusing_deletes_the_pending_grant_without_granting() {
        let fixture = Fixture::new("refuse");
        let end = clock::format_utc(unix_now() + 3600);
        let pending = create(&fixture.path(), request(&end)).expect("create");
        assert_eq!(
            refuse(&fixture.path(), &pending.id).expect("refuse").id,
            pending.id
        );
        assert!(list(&fixture.path()).expect("list").is_empty());
        assert!(
            registry::load(&fixture.path())
                .expect("registry")
                .peer("cloud-1")
                .expect("peer")
                .grants
                .is_empty()
        );
        assert!(refuse(&fixture.path(), &pending.id).is_err());
        assert!(confirm(&fixture.path(), "../x").is_err());
    }

    #[test]
    fn ids_are_unique_and_files_are_user_only() {
        let fixture = Fixture::new("ids");
        let end = clock::format_utc(unix_now() + 3600);
        let first = create(&fixture.path(), request(&end)).expect("create");
        let second = create(&fixture.path(), request(&end)).expect("create");
        assert_ne!(first.id, second.id);
        assert_eq!(list(&fixture.path()).expect("list").len(), 2);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let path = fixture
                .0
                .join("pending-grants")
                .join(format!("{}.json", first.id));
            assert_eq!(
                fs::metadata(path).expect("meta").permissions().mode() & 0o777,
                0o600
            );
        }
    }

    fn expiry(text: &str) -> u64 {
        crate::domain::peer::expiry_seconds(text, unix_now()).expect("expiry")
    }
}
