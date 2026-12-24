//! Trusted sessions (spec 0010 G3): a person lets one session's grant
//! requests apply without a prompt, within a ceiling of organizations and
//! capabilities, until an end. Kept in `trusts.json` beside the registry.

use crate::adapters::clock;
use crate::domain::peer::{Capability, expiry_seconds, is_plain_name};
use crate::domain::task::is_task_id;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// What a trusted session may grant in one organization.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Ceiling {
    pub organization: String,
    pub capabilities: Vec<Capability>,
}

/// One session the person trusts.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Trust {
    pub session: String,
    pub ceiling: Vec<Ceiling>,
    pub until: String,
    pub started: String,
    /// Who turned it on: `person` in a terminal, or the harness's ask.
    pub started_by: String,
    /// The grants the session made under this trust, for the summary.
    #[serde(default)]
    pub granted: Vec<String>,
}

impl Trust {
    /// Whether the ceiling holds every capability asked for `organization`.
    pub fn allows(&self, organization: &str, capabilities: &[Capability]) -> bool {
        self.ceiling.iter().any(|ceiling| {
            ceiling.organization == organization
                && capabilities
                    .iter()
                    .all(|capability| ceiling.capabilities.contains(capability))
        })
    }
}

impl Trust {
    /// What the trust allowed and what the session granted under it.
    pub fn summary(&self) -> String {
        let granted = if self.granted.is_empty() {
            "nothing granted".to_owned()
        } else {
            format!("granted {}", self.granted.join("; "))
        };
        format!(
            "trust {} ended ({}): {granted}",
            self.session,
            describe(&self.ceiling)
        )
    }
}

/// `ORG: caps; ORG: caps`, for the audit log and summaries.
pub fn describe(ceiling: &[Ceiling]) -> String {
    ceiling
        .iter()
        .map(|ceiling| {
            let names: Vec<_> = ceiling
                .capabilities
                .iter()
                .map(|capability| capability.name())
                .collect();
            format!("{}: {}", ceiling.organization, names.join(", "))
        })
        .collect::<Vec<_>>()
        .join("; ")
}

/// Parses `ORG:cap,cap`; `control` and `shares` stay in the terminal.
pub fn parse_ceiling(text: &str) -> Result<Ceiling, String> {
    let (organization, names) = text
        .split_once(':')
        .ok_or_else(|| format!("invalid ceiling `{text}`; use ORG:context,workspace,tasks"))?;
    if !is_plain_name(organization) {
        return Err(format!(
            "invalid organization `{organization}` in the ceiling"
        ));
    }
    let mut capabilities = Vec::new();
    for name in names
        .split(',')
        .map(str::trim)
        .filter(|name| !name.is_empty())
    {
        let capability = Capability::parse(name)?;
        if capability.person_only() {
            return Err(format!(
                "`{}` is granted only in a terminal with `igris node grant`, never by a trusted session",
                capability.name()
            ));
        }
        if !capabilities.contains(&capability) {
            capabilities.push(capability);
        }
    }
    if capabilities.is_empty() {
        return Err(format!("the ceiling `{text}` names no capability"));
    }
    Ok(Ceiling {
        organization: organization.to_owned(),
        capabilities,
    })
}

/// `trusts.json` beside the registry.
pub fn path(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("trusts.json")
}

/// Starts (or replaces) the trust of `session`, ending at `until` (a
/// duration or a UTC time), at most `limit_seconds` from now.
pub fn start(
    registry_path: &Path,
    session: &str,
    ceiling: Vec<Ceiling>,
    until: &str,
    limit_seconds: u64,
    started_by: &str,
) -> Result<Trust, String> {
    if !is_task_id(session) {
        return Err(format!("invalid session id `{session}`"));
    }
    if ceiling.is_empty() {
        return Err("a trust needs a ceiling: --ceiling ORG:context,workspace,tasks".to_owned());
    }
    let now = clock::unix_now();
    let end = expiry_seconds(until, now)?;
    if end <= now {
        return Err("the trust's end is in the past".to_owned());
    }
    if end > now + limit_seconds {
        return Err(format!(
            "a trust lasts at most {} hours (`[nodes] chat_grant_hours`)",
            limit_seconds / 3600
        ));
    }
    let trust = Trust {
        session: session.to_owned(),
        ceiling,
        until: clock::format_utc(end),
        started: clock::format_utc(now),
        started_by: started_by.to_owned(),
        granted: Vec::new(),
    };
    let mut trusts = load(registry_path);
    trusts.retain(|other| other.session != session);
    trusts.push(trust.clone());
    save(registry_path, &trusts)?;
    Ok(trust)
}

/// The trusts still running, oldest first; ended ones are dropped.
pub fn list(registry_path: &Path) -> Vec<Trust> {
    let now = clock::now();
    load(registry_path)
        .into_iter()
        .filter(|trust| trust.until.as_str() > now.as_str())
        .collect()
}

/// The running trust of `session`, if any.
pub fn active(registry_path: &Path, session: &str) -> Option<Trust> {
    list(registry_path)
        .into_iter()
        .find(|trust| trust.session == session)
}

/// Records a grant `session` made under its trust, for the summary.
pub fn record(registry_path: &Path, session: &str, grant: &str) -> Result<(), String> {
    let mut trusts = load(registry_path);
    if let Some(trust) = trusts.iter_mut().find(|trust| trust.session == session) {
        trust.granted.push(grant.to_owned());
        save(registry_path, &trusts)?;
    }
    Ok(())
}

/// Ends the trust of `session` (by hand, or with the session), answering
/// it with what the session granted.
pub fn end(registry_path: &Path, session: &str) -> Result<Option<Trust>, String> {
    let mut trusts = load(registry_path);
    let Some(index) = trusts.iter().position(|trust| trust.session == session) else {
        return Ok(None);
    };
    let ended = trusts.remove(index);
    let now = clock::now();
    trusts.retain(|trust| trust.until.as_str() > now.as_str());
    save(registry_path, &trusts)?;
    Ok(Some(ended))
}

fn load(registry_path: &Path) -> Vec<Trust> {
    let file = path(registry_path);
    if !fs::symlink_metadata(&file).is_ok_and(|meta| meta.is_file()) {
        return Vec::new();
    }
    fs::read_to_string(&file)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok())
        .unwrap_or_default()
}

fn save(registry_path: &Path, trusts: &[Trust]) -> Result<(), String> {
    let file = path(registry_path);
    if fs::symlink_metadata(&file).is_ok_and(|meta| meta.file_type().is_symlink()) {
        return Err(format!(
            "{} is a link: Igris does not write through it",
            file.display()
        ));
    }
    let text = serde_json::to_string_pretty(trusts).map_err(|error| error.to_string())?;
    let temporary = file.with_extension("json.tmp");
    fs::write(&temporary, text)
        .and_then(|()| fs::rename(&temporary, &file))
        .map_err(|error| format!("cannot write {}: {error}", file.display()))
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
        let dir = std::env::temp_dir().join(format!("igris-trust-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        Scratch(dir)
    }

    const SESSION: &str = "t-20261224-100000-codex-3f2a";

    #[test]
    fn a_trust_allows_only_its_ceiling_until_it_ends() {
        let scratch = scratch("ceiling");
        let registry = scratch.0.join("registry.toml");
        let ceiling = vec![parse_ceiling("Gurren:context,tasks").expect("ceiling")];
        let trust = start(&registry, SESSION, ceiling, "4h", 12 * 3600, "person").expect("start");
        assert!(trust.allows("Gurren", &[Capability::Context]));
        assert!(trust.allows("Gurren", &[Capability::Context, Capability::Tasks]));
        assert!(
            !trust.allows("Gurren", &[Capability::Workspace]),
            "beyond the ceiling"
        );
        assert!(
            !trust.allows("Other", &[Capability::Context]),
            "another organization"
        );
        assert_eq!(active(&registry, SESSION), Some(trust));
        assert_eq!(active(&registry, "t-other"), None);

        record(&registry, SESSION, "cloud-1 Gurren: context").expect("record");
        let ended = end(&registry, SESSION).expect("end").expect("ended");
        assert_eq!(ended.granted, ["cloud-1 Gurren: context"]);
        assert_eq!(active(&registry, SESSION), None);
        assert_eq!(end(&registry, SESSION).expect("again"), None);
    }

    #[test]
    fn an_ended_trust_is_not_active_and_limits_hold() {
        let scratch = scratch("limits");
        let registry = scratch.0.join("registry.toml");
        let ceiling = || vec![parse_ceiling("Gurren:context").expect("ceiling")];
        assert!(start(&registry, SESSION, ceiling(), "13h", 12 * 3600, "person").is_err());
        assert!(start(&registry, "../x", ceiling(), "1h", 12 * 3600, "person").is_err());
        assert!(start(&registry, SESSION, Vec::new(), "1h", 12 * 3600, "person").is_err());
        start(&registry, SESSION, ceiling(), "1h", 12 * 3600, "person").expect("start");
        let mut trusts = load(&registry);
        trusts[0].until = "2020-01-01T00:00:00Z".to_owned();
        save(&registry, &trusts).expect("save");
        assert_eq!(
            active(&registry, SESSION),
            None,
            "an ended trust still applied"
        );
    }

    #[test]
    fn ceilings_refuse_control_shares_and_bad_names() {
        assert!(parse_ceiling("Gurren:control").is_err());
        assert!(parse_ceiling("Gurren:admin").is_err());
        assert!(parse_ceiling("Gurren:context,shares").is_err());
        assert!(parse_ceiling("Gurren:").is_err());
        assert!(parse_ceiling("Gurren").is_err());
        assert!(parse_ceiling("../x:context").is_err());
        assert_eq!(
            parse_ceiling("Gurren: context, context ,workspace")
                .expect("ceiling")
                .capabilities,
            [Capability::Context, Capability::Workspace]
        );
    }
}
