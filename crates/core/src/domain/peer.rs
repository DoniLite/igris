//! Nodes and their peers: who another Igris node is, and what it may do
//! here. Nothing is allowed until a grant says so.

use serde::{Deserialize, Serialize};

/// This node: its id, and where it listens for peers (no listener when
/// unset).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NodeConfig {
    pub id: String,
    #[serde(default)]
    pub listen: Option<String>,
}

/// Another node, known by the fingerprint of its certificate.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Peer {
    pub id: String,
    pub address: String,
    /// `sha256:` and 64 lowercase hex digits.
    pub fingerprint: String,
    #[serde(default)]
    pub grants: Vec<Grant>,
}

/// What a peer may do for one organization.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub organization: String,
    pub capabilities: Vec<Capability>,
    /// When the grant stops applying, `YYYY-MM-DDTHH:MM:SSZ`; never when
    /// unset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires: Option<String>,
    /// The projects of the organization the grant covers; all when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub projects: Vec<String>,
    /// With `shares`: the organization's shares it covers; every share of
    /// the covered projects when empty.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shares: Vec<String>,
    /// Only for requests the peer makes on behalf of this task or observed
    /// session (`t-...`, `o-<harness>-...`); for anything the peer node
    /// runs when unset. The grant ends with that session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session: Option<String>,
    /// With `tasks`: the peer may also start tasks for a context of the
    /// organization with no project (spec 0027 C3). Off unless granted.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub context: bool,
}

impl Grant {
    /// Whether the grant covers `project`.
    pub fn covers(&self, project: &str) -> bool {
        self.projects.is_empty() || self.projects.iter().any(|name| name == project)
    }

    /// Whether the grant still applies at `now` (same format as
    /// `expires`, so the text compares in time order).
    pub fn active(&self, now: &str) -> bool {
        self.expires.as_deref().is_none_or(|expires| expires > now)
    }
}

/// When a grant given at `now_seconds` (Unix time) for `spec` ends: a
/// duration such as `30m`, `12h`, or `7d`, or a time
/// `YYYY-MM-DDTHH:MM:SSZ`. Returns the time as seconds for the caller to
/// format.
pub fn expiry_seconds(spec: &str, now_seconds: u64) -> Result<u64, String> {
    let invalid = || format!("invalid expiry `{spec}`; use 30m, 12h, 7d, or YYYY-MM-DDTHH:MM:SSZ");
    let spec = spec.trim();
    let (number, unit) = spec.split_at(spec.len().saturating_sub(1));
    let factor = match unit {
        "m" => 60,
        "h" => 3600,
        "d" => 86_400,
        _ => return parse_utc(spec).ok_or_else(invalid),
    };
    let count: u64 = number.parse().map_err(|_| invalid())?;
    if count == 0 {
        return Err(invalid());
    }
    count
        .checked_mul(factor)
        .and_then(|duration| now_seconds.checked_add(duration))
        .ok_or_else(invalid)
}

/// Seconds since the Unix epoch of `YYYY-MM-DDTHH:MM:SSZ`.
fn parse_utc(text: &str) -> Option<u64> {
    let bytes = text.as_bytes();
    if bytes.len() != 20
        || bytes[4] != b'-'
        || bytes[7] != b'-'
        || bytes[10] != b'T'
        || bytes[13] != b':'
        || bytes[16] != b':'
        || bytes[19] != b'Z'
    {
        return None;
    }
    let number = |range: std::ops::Range<usize>| text.get(range)?.parse::<i64>().ok();
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    let (hour, minute, second) = (number(11..13)?, number(14..16)?, number(17..19)?);
    if !(1..=12).contains(&month)
        || !(1..=days_in_month(year, month)).contains(&day)
        || hour > 23
        || minute > 59
        || second > 59
    {
        return None;
    }
    // Days from civil date (Howard Hinnant's algorithm).
    let year = if month <= 2 { year - 1 } else { year };
    let era = year.div_euclid(400);
    let year_of_era = year - era * 400;
    let month_index = (month + 9) % 12;
    let day_of_year = (153 * month_index + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    let days = era * 146_097 + day_of_era - 719_468;
    u64::try_from(days * 86_400 + hour * 3600 + minute * 60 + second).ok()
}

/// Days in `month` of `year`: leap years are divisible by 4, except
/// centuries not divisible by 400.
fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        _ => 28,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Capability {
    /// Read context packages, session records, and memory hits.
    Context,
    /// List, search, and read project files.
    Workspace,
    /// Launch tasks, list and read them.
    Tasks,
    /// Cancel and message tasks.
    Control,
    /// Receive an organization's shares for a project (spec 0008 §9).
    Shares,
    /// Manage this node's grants for the organization, list its executors,
    /// and, for every organization, read its audit log (spec 0014 M3).
    /// Never part of `all`; given only by a person in a terminal.
    Admin,
}

/// The organization of an admin grant that covers every organization.
pub const ADMIN_ALL: &str = "all";

impl Capability {
    /// What `--capability all` gives: every capability but `admin`.
    pub const ALL: [Capability; 5] = [
        Capability::Context,
        Capability::Workspace,
        Capability::Tasks,
        Capability::Control,
        Capability::Shares,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Capability::Context => "context",
            Capability::Workspace => "workspace",
            Capability::Tasks => "tasks",
            Capability::Control => "control",
            Capability::Shares => "shares",
            Capability::Admin => "admin",
        }
    }

    /// Given only by a person with `igris node grant`, never from chat, a
    /// trusted session, or another node.
    pub fn person_only(self) -> bool {
        matches!(
            self,
            Capability::Control | Capability::Shares | Capability::Admin
        )
    }

    pub fn parse(text: &str) -> Result<Capability, String> {
        Capability::ALL
            .into_iter()
            .chain([Capability::Admin])
            .find(|capability| capability.name() == text)
            .ok_or_else(|| {
                let names: Vec<_> = Capability::ALL
                    .iter()
                    .chain([&Capability::Admin])
                    .map(|c| c.name())
                    .collect();
                format!("unknown capability `{text}`; known: {}", names.join(", "))
            })
    }
}

impl Peer {
    /// This peer as seen by one request: grants scoped to a session apply
    /// only when the request names that session; node grants always do.
    pub fn for_session(&self, session: Option<&str>) -> Peer {
        let mut peer = self.clone();
        peer.grants
            .retain(|grant| grant.session.is_none() || grant.session.as_deref() == session);
        peer
    }

    /// This peer as one of the owner's machines: every capability on
    /// each of `organizations`, and admin on all, computed for one request
    /// and never stored.
    pub fn as_mine(&self, organizations: &[&str]) -> Peer {
        let mut peer = self.clone();
        let grant = |organization: &str, capabilities: Vec<Capability>| Grant {
            context: false,
            organization: organization.to_owned(),
            capabilities,
            expires: None,
            projects: Vec::new(),
            shares: Vec::new(),
            session: None,
        };
        peer.grants = organizations
            .iter()
            .map(|organization| grant(organization, Capability::ALL.to_vec()))
            .collect();
        peer.grants.push(grant(ADMIN_ALL, vec![Capability::Admin]));
        peer
    }

    /// Whether this peer may use `capability` on `project` of
    /// `organization` at `now` (`YYYY-MM-DDTHH:MM:SSZ`): expired grants
    /// give nothing, and a grant narrowed to projects covers only those.
    pub fn allows(
        &self,
        organization: &str,
        project: &str,
        capability: Capability,
        now: &str,
    ) -> bool {
        self.grants.iter().any(|grant| {
            grant.organization == organization
                && grant.covers(project)
                && grant.capabilities.contains(&capability)
                && grant.active(now)
        })
    }

    /// Whether this peer may start a context task (no project) for
    /// `organization` at `now`: an active `tasks` grant with `context`.
    pub fn allows_context(&self, organization: &str, now: &str) -> bool {
        self.grants.iter().any(|grant| {
            grant.organization == organization
                && grant.context
                && grant.capabilities.contains(&Capability::Tasks)
                && grant.active(now)
        })
    }

    /// The shares of `organization` this peer may receive for `project` at
    /// `now`: `None` without an active shares grant, an empty list for
    /// every share of the project.
    pub fn shares(&self, organization: &str, project: &str, now: &str) -> Option<Vec<String>> {
        let grants: Vec<&Grant> = self
            .grants
            .iter()
            .filter(|grant| {
                grant.organization == organization
                    && grant.covers(project)
                    && grant.capabilities.contains(&Capability::Shares)
                    && grant.active(now)
            })
            .collect();
        if grants.is_empty() {
            return None;
        }
        if grants.iter().any(|grant| grant.shares.is_empty()) {
            return Some(Vec::new());
        }
        let mut shares: Vec<String> = grants
            .iter()
            .flat_map(|grant| grant.shares.iter().cloned())
            .collect();
        shares.sort();
        shares.dedup();
        Some(shares)
    }

    /// Until when the shares of `project` are granted at `now`: the latest
    /// end of the grants giving them, `None` when one has no end or none
    /// gives them.
    pub fn shares_until(&self, organization: &str, project: &str, now: &str) -> Option<String> {
        let mut until: Option<String> = None;
        for grant in self.grants.iter().filter(|grant| {
            grant.organization == organization
                && grant.covers(project)
                && grant.capabilities.contains(&Capability::Shares)
                && grant.active(now)
        }) {
            let end = grant.expires.clone()?;
            if until.as_ref().is_none_or(|known| end > *known) {
                until = Some(end);
            }
        }
        until
    }

    /// Whether this peer may manage this node for `organization` at
    /// `now`: an active node grant of `admin` for it or for every
    /// organization. Grants given to a session never carry admin.
    pub fn administers(&self, organization: &str, now: &str) -> bool {
        self.admin_grants(now)
            .any(|grant| grant.organization == organization || grant.organization == ADMIN_ALL)
    }

    /// Whether this peer administers every organization of this node.
    pub fn administers_all(&self, now: &str) -> bool {
        self.admin_grants(now)
            .any(|grant| grant.organization == ADMIN_ALL)
    }

    fn admin_grants<'a>(&'a self, now: &'a str) -> impl Iterator<Item = &'a Grant> {
        // Admin covers whole organizations: one narrowed to projects or
        // given to a session is not an admin grant and gives nothing.
        self.grants.iter().filter(move |grant| {
            grant.session.is_none()
                && grant.projects.is_empty()
                && grant.capabilities.contains(&Capability::Admin)
                && grant.active(now)
        })
    }

    /// The organizations this peer may use `capability` for at `now`.
    pub fn organizations(&self, capability: Capability, now: &str) -> Vec<&str> {
        self.grants
            .iter()
            .filter(|grant| grant.capabilities.contains(&capability) && grant.active(now))
            .map(|grant| grant.organization.as_str())
            .collect()
    }
}

/// The header that carries the workspace identity a node follows, on
/// every peer request and answer (spec 0022).
pub const WORKSPACE_HEADER: &str = "igris-workspace";

/// Whether a peer is one of this node owner's machines or another
/// person's node (spec 0022).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    Mine,
    Foreign,
}

impl Relation {
    pub fn as_str(self) -> &'static str {
        match self {
            Relation::Mine => "mine",
            Relation::Foreign => "foreign",
        }
    }
}

/// Mine when the peer's key is listed in this node's workspace
/// (`listed`, only writable by the owner) and the peer says the same
/// workspace identity as this node's `own`; foreign otherwise.
pub fn relation(
    own: Option<&str>,
    listed: &[String],
    fingerprint: &str,
    said: Option<&str>,
) -> Relation {
    match (own, said) {
        (Some(own), Some(said)) if own == said && listed.iter().any(|key| key == fingerprint) => {
            Relation::Mine
        }
        _ => Relation::Foreign,
    }
}

/// Whether `text` is a certificate fingerprint as Igris writes it.
pub fn is_fingerprint(text: &str) -> bool {
    text.strip_prefix("sha256:").is_some_and(|hex| {
        hex.len() == 64
            && hex
                .chars()
                .all(|c| c.is_ascii_digit() || ('a'..='f').contains(&c))
    })
}

/// A name usable as a node id or an organization in paths and URLs.
pub fn is_plain_name(text: &str) -> bool {
    !text.is_empty()
        && !text.starts_with('.')
        && text.len() <= 64
        && text
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: &str = "2026-12-22T12:00:00Z";

    fn peer(grants: Vec<Grant>) -> Peer {
        Peer {
            id: "cloud-1".to_owned(),
            address: "100.64.0.9:7843".to_owned(),
            fingerprint: format!("sha256:{}", "a".repeat(64)),
            grants,
        }
    }

    fn admin(organization: &str, session: Option<&str>) -> Grant {
        Grant {
            context: false,
            organization: organization.to_owned(),
            capabilities: vec![Capability::Admin],
            expires: None,
            projects: Vec::new(),
            shares: Vec::new(),
            session: session.map(str::to_owned),
        }
    }

    #[test]
    fn context_tasks_need_an_active_tasks_grant_that_says_so() {
        let grant = |capabilities: Vec<Capability>, expires: Option<&str>| Grant {
            context: true,
            capabilities,
            expires: expires.map(str::to_owned),
            ..admin("acme", None)
        };
        let tasks = vec![Capability::Tasks];
        assert!(peer(vec![grant(tasks.clone(), None)]).allows_context("acme", NOW));
        assert!(!peer(vec![grant(tasks.clone(), None)]).allows_context("other", NOW));
        assert!(
            !peer(vec![grant(vec![Capability::Context], None)]).allows_context("acme", NOW),
            "context on a grant without tasks"
        );
        assert!(
            !peer(vec![grant(tasks.clone(), Some("2026-01-01T00:00:00Z"))])
                .allows_context("acme", NOW),
            "an expired grant"
        );
        let off = Grant {
            context: false,
            ..grant(tasks, None)
        };
        assert!(!peer(vec![off]).allows_context("acme", NOW));
    }

    #[test]
    fn admin_is_named_on_its_own_and_covers_its_organizations() {
        assert_eq!(Capability::parse("admin"), Ok(Capability::Admin));
        assert!(
            !Capability::ALL.contains(&Capability::Admin),
            "`all` never gives admin"
        );
        let one = peer(vec![admin("Gurren", None)]);
        assert!(one.administers("Gurren", NOW));
        assert!(!one.administers("OBAAS", NOW));
        assert!(!one.administers_all(NOW));
        let every = peer(vec![admin(ADMIN_ALL, None)]);
        assert!(every.administers("OBAAS", NOW) && every.administers_all(NOW));
        let session = peer(vec![admin(ADMIN_ALL, Some("t-20261224-100000-codex-3f2a"))]);
        assert!(!session.administers("Gurren", NOW), "admin is a node grant");
        let mut narrowed = admin("Gurren", None);
        narrowed.projects = vec!["billing".to_owned()];
        assert!(
            !peer(vec![narrowed]).administers("Gurren", NOW),
            "admin covers organizations"
        );
        let mut expired = admin("Gurren", None);
        expired.expires = Some("2026-01-01T00:00:00Z".to_owned());
        assert!(!peer(vec![expired]).administers("Gurren", NOW));
        assert!(Capability::Admin.person_only() && Capability::Control.person_only());
        assert!(!Capability::Tasks.person_only());
    }

    #[test]
    fn a_peer_without_grants_may_do_nothing() {
        let peer = peer(Vec::new());
        assert!(
            Capability::ALL
                .iter()
                .all(|c| !peer.allows("Gurren", "app", *c, NOW))
        );
    }

    #[test]
    fn grants_are_per_organization_and_capability() {
        let peer = peer(vec![Grant {
            context: false,
            organization: "Gurren".to_owned(),
            capabilities: vec![Capability::Context, Capability::Tasks],
            expires: None,
            projects: Vec::new(),
            shares: Vec::new(),
            session: None,
        }]);
        assert!(peer.allows("Gurren", "app", Capability::Context, NOW));
        assert!(!peer.allows("Gurren", "app", Capability::Control, NOW));
        assert!(!peer.allows("OBAAS", "app", Capability::Context, NOW));
        assert_eq!(peer.organizations(Capability::Tasks, NOW), ["Gurren"]);
    }

    #[test]
    fn an_expired_grant_gives_nothing() {
        let peer = peer(vec![Grant {
            context: false,
            organization: "Gurren".to_owned(),
            capabilities: vec![Capability::Tasks],
            expires: Some("2026-12-22T12:00:00Z".to_owned()),
            projects: Vec::new(),
            shares: Vec::new(),
            session: None,
        }]);
        assert!(peer.allows("Gurren", "app", Capability::Tasks, "2026-12-22T11:59:59Z"));
        assert!(
            !peer.allows("Gurren", "app", Capability::Tasks, NOW),
            "valid at its expiry time"
        );
        assert!(
            peer.organizations(Capability::Tasks, "2027-01-01T00:00:00Z")
                .is_empty()
        );
    }

    #[test]
    fn a_session_grant_applies_only_to_requests_of_that_session() {
        let grant = |session: Option<&str>, capability| Grant {
            context: false,
            organization: "Gurren".to_owned(),
            capabilities: vec![capability],
            expires: None,
            projects: Vec::new(),
            shares: Vec::new(),
            session: session.map(str::to_owned),
        };
        let peer = peer(vec![
            grant(Some("t-20261224-100000-hermes-3f2a"), Capability::Workspace),
            grant(None, Capability::Context),
        ]);
        let named = peer.for_session(Some("t-20261224-100000-hermes-3f2a"));
        assert!(named.allows("Gurren", "app", Capability::Workspace, NOW));
        assert!(named.allows("Gurren", "app", Capability::Context, NOW));
        for other in [Some("t-20261224-100000-hermes-9999"), None] {
            let other = peer.for_session(other);
            assert!(
                !other.allows("Gurren", "app", Capability::Workspace, NOW),
                "another session, or the node itself, used a session grant"
            );
            assert!(other.allows("Gurren", "app", Capability::Context, NOW));
        }
    }

    #[test]
    fn a_grant_narrowed_to_projects_covers_only_those() {
        let peer = peer(vec![Grant {
            context: false,
            organization: "Gurren".to_owned(),
            capabilities: vec![Capability::Workspace],
            expires: None,
            projects: vec!["igris".to_owned()],
            shares: Vec::new(),
            session: None,
        }]);
        assert!(peer.allows("Gurren", "igris", Capability::Workspace, NOW));
        assert!(!peer.allows("Gurren", "layoros", Capability::Workspace, NOW));
    }

    #[test]
    fn share_grants_name_shares_per_project_and_expire() {
        let grant = |shares: Vec<&str>, expires: Option<&str>| Grant {
            context: false,
            organization: "acme".to_owned(),
            capabilities: vec![Capability::Shares],
            expires: expires.map(str::to_owned),
            projects: vec!["billing".to_owned()],
            shares: shares.into_iter().map(str::to_owned).collect(),
            session: None,
        };
        let peer = peer(vec![grant(vec!["eng"], None)]);
        assert_eq!(
            peer.shares("acme", "billing", NOW),
            Some(vec!["eng".to_owned()])
        );
        assert_eq!(peer.shares("acme", "site", NOW), None);
        assert_eq!(peer.shares("other", "billing", NOW), None);
        let all = super::Peer {
            grants: vec![grant(Vec::new(), None)],
            ..peer.clone()
        };
        assert_eq!(
            all.shares("acme", "billing", NOW),
            Some(Vec::new()),
            "every share of the project"
        );
        let expired = super::Peer {
            grants: vec![grant(vec!["eng"], Some("2026-01-01T00:00:00Z"))],
            ..peer.clone()
        };
        assert_eq!(expired.shares("acme", "billing", NOW), None);
        let context_only = super::Peer {
            grants: vec![Grant {
                context: false,
                capabilities: vec![Capability::Context],
                ..grant(vec!["eng"], None)
            }],
            ..peer
        };
        assert_eq!(context_only.shares("acme", "billing", NOW), None);
        assert_eq!(Capability::parse("shares"), Ok(Capability::Shares));
    }

    #[test]
    fn expiries_are_durations_or_times() {
        let now = 1_766_404_800; // 2025-12-22T12:00:00Z
        assert_eq!(expiry_seconds("30m", now), Ok(now + 1800));
        assert_eq!(expiry_seconds("12h", now), Ok(now + 43_200));
        assert_eq!(expiry_seconds("7d", now), Ok(now + 604_800));
        assert_eq!(expiry_seconds("2025-12-22T12:00:00Z", 0), Ok(now));
        assert_eq!(expiry_seconds("1970-01-01T00:00:00Z", 5), Ok(0));
        for bad in ["", "0d", "7w", "d", "2025-13-01T00:00:00Z", "tomorrow"] {
            assert!(expiry_seconds(bad, now).is_err(), "{bad}");
        }
    }

    #[test]
    fn calendar_dates_are_checked() {
        assert_eq!(expiry_seconds("2028-02-29T00:00:00Z", 0), Ok(1_835_395_200));
        assert_eq!(expiry_seconds("2000-02-29T00:00:00Z", 0), Ok(951_782_400));
        assert_eq!(expiry_seconds("2026-04-30T00:00:00Z", 0), Ok(1_777_507_200));
        for bad in [
            "2027-02-29T00:00:00Z",
            "2100-02-29T00:00:00Z",
            "2026-04-31T00:00:00Z",
            "2027-02-31T00:00:00Z",
            "2026-06-31T00:00:00Z",
            "2026-09-31T00:00:00Z",
            "2026-11-31T00:00:00Z",
            "2026-01-00T00:00:00Z",
        ] {
            assert!(expiry_seconds(bad, 0).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_peer_is_mine_only_when_listed_and_on_the_same_workspace() {
        let listed = vec![format!("sha256:{}", "a".repeat(64))];
        let key = listed[0].as_str();
        let other = format!("sha256:{}", "b".repeat(64));
        assert_eq!(
            relation(Some("root1"), &listed, key, Some("root1")),
            Relation::Mine
        );
        assert_eq!(
            relation(Some("root1"), &listed, key, Some("root2")),
            Relation::Foreign,
            "another workspace"
        );
        assert_eq!(
            relation(Some("root1"), &listed, key, None),
            Relation::Foreign,
            "no identity said"
        );
        assert_eq!(
            relation(Some("root1"), &listed, &other, Some("root1")),
            Relation::Foreign,
            "not listed"
        );
        assert_eq!(
            relation(None, &listed, key, None),
            Relation::Foreign,
            "this node has no workspace"
        );
        assert_eq!(Relation::Mine.as_str(), "mine");
        assert_eq!(Relation::Foreign.as_str(), "foreign");
    }

    #[test]
    fn my_machine_holds_every_capability_without_stored_grants() {
        let peer = Peer {
            id: "laptop".to_owned(),
            address: "127.0.0.1:1".to_owned(),
            fingerprint: format!("sha256:{}", "a".repeat(64)),
            grants: vec![],
        };
        let mine = peer.as_mine(&["Gurren", "personal"]);
        let now = "2026-12-25T00:00:00Z";
        for capability in [
            Capability::Context,
            Capability::Workspace,
            Capability::Tasks,
            Capability::Control,
            Capability::Shares,
        ] {
            assert!(
                mine.allows("Gurren", "app", capability, now),
                "{capability:?}"
            );
            assert!(
                mine.allows("personal", "x", capability, now),
                "{capability:?}"
            );
        }
        assert!(mine.administers_all(now));
        assert!(
            !mine.allows("Elsewhere", "app", Capability::Tasks, now),
            "only this node's organizations"
        );
        assert!(peer.grants.is_empty(), "nothing is stored");
    }

    #[test]
    fn fingerprints_and_names_are_checked() {
        assert!(is_fingerprint(&format!("sha256:{}", "0f".repeat(32))));
        assert!(!is_fingerprint(&format!("sha256:{}", "0F".repeat(32))));
        assert!(!is_fingerprint("sha256:abc"));
        assert!(is_plain_name("cloud-1"));
        assert!(!is_plain_name("../x"));
        assert_eq!(Capability::parse("control"), Ok(Capability::Control));
        assert!(Capability::parse("root").is_err());
    }
}
