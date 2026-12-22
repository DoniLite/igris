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
}

impl Capability {
    pub const ALL: [Capability; 4] = [
        Capability::Context,
        Capability::Workspace,
        Capability::Tasks,
        Capability::Control,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Capability::Context => "context",
            Capability::Workspace => "workspace",
            Capability::Tasks => "tasks",
            Capability::Control => "control",
        }
    }

    pub fn parse(text: &str) -> Result<Capability, String> {
        Capability::ALL
            .into_iter()
            .find(|capability| capability.name() == text)
            .ok_or_else(|| {
                let names: Vec<_> = Capability::ALL.iter().map(|c| c.name()).collect();
                format!("unknown capability `{text}`; known: {}", names.join(", "))
            })
    }
}

impl Peer {
    /// Whether this peer may use `capability` for `organization`.
    pub fn allows(&self, organization: &str, capability: Capability) -> bool {
        self.grants.iter().any(|grant| {
            grant.organization == organization && grant.capabilities.contains(&capability)
        })
    }

    /// The organizations this peer may use `capability` for.
    pub fn organizations(&self, capability: Capability) -> Vec<&str> {
        self.grants
            .iter()
            .filter(|grant| grant.capabilities.contains(&capability))
            .map(|grant| grant.organization.as_str())
            .collect()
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

    fn peer(grants: Vec<Grant>) -> Peer {
        Peer {
            id: "cloud-1".to_owned(),
            address: "100.64.0.9:7843".to_owned(),
            fingerprint: format!("sha256:{}", "a".repeat(64)),
            grants,
        }
    }

    #[test]
    fn a_peer_without_grants_may_do_nothing() {
        let peer = peer(Vec::new());
        assert!(Capability::ALL.iter().all(|c| !peer.allows("Gurren", *c)));
    }

    #[test]
    fn grants_are_per_organization_and_capability() {
        let peer = peer(vec![Grant {
            organization: "Gurren".to_owned(),
            capabilities: vec![Capability::Context, Capability::Tasks],
        }]);
        assert!(peer.allows("Gurren", Capability::Context));
        assert!(!peer.allows("Gurren", Capability::Control));
        assert!(!peer.allows("OBAAS", Capability::Context));
        assert_eq!(peer.organizations(Capability::Tasks), ["Gurren"]);
    }

    #[test]
    fn fingerprints_and_names_are_checked() {
        assert!(is_fingerprint(&format!("sha256:{}", "0f".repeat(32))));
        assert!(!is_fingerprint(&format!("sha256:{}", "0F".repeat(32))));
        assert!(!is_fingerprint("sha256:abc"));
        assert!(is_plain_name("cloud-1"));
        assert!(!is_plain_name("../x"));
        assert_eq!(Capability::parse("control"), Ok(Capability::Control));
        assert!(Capability::parse("admin").is_err());
    }
}
