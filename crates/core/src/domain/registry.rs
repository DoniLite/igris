use crate::domain::peer::{NodeConfig, Peer, is_fingerprint, is_plain_name};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub schema_version: u32,
    pub machine: Machine,
    pub control_plane: ControlPlane,
    #[serde(default)]
    pub projects: Vec<Project>,
    #[serde(default)]
    pub tools: Vec<Tool>,
    #[serde(default)]
    pub model_profiles: BTreeMap<String, ModelProfile>,
    #[serde(default)]
    pub models: ModelDefaults,
    #[serde(default)]
    pub memory: Option<MemoryConfig>,
    #[serde(default)]
    pub daemon: Option<DaemonConfig>,
    #[serde(default)]
    pub node: Option<NodeConfig>,
    #[serde(default)]
    pub peers: Vec<Peer>,
    /// The owner's settings per task executor, by harness id.
    #[serde(default)]
    pub executors: BTreeMap<String, ExecutorConfig>,
}

/// What the owner adds to a harness's task runs. These arguments may skip
/// approvals or widen a sandbox; only the owner sets them, never a request.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutorConfig {
    #[serde(default)]
    pub args: Vec<String>,
    /// Seconds before a task is ended; the default is two hours.
    #[serde(default)]
    pub time_limit: Option<u64>,
}

/// The local daemon. Without a port, the system picks a free one.
#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DaemonConfig {
    #[serde(default)]
    pub port: Option<u16>,
}

/// Where long memory (session records) lives on this machine, and the
/// document folders the memory index reads.
#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct MemoryConfig {
    #[serde(default)]
    pub path: Option<String>,
    #[serde(default)]
    pub docs: Vec<DocsSource>,
}

/// A folder of documents kept by the documentation convention. `scope` is
/// the organization it belongs to, or `shared` for every organization.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DocsSource {
    pub path: String,
    pub scope: String,
}

/// The scope of documents every organization may read.
pub const SHARED_SCOPE: &str = "shared";

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Machine {
    pub id: String,
    pub os: String,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ControlPlane {
    pub remote: String,
    pub revision: String,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Project {
    pub id: String,
    pub organization: String,
    pub remote: String,
    pub revision: String,
    pub path: String,
    #[serde(default)]
    pub active: bool,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub id: String,
    pub repository: String,
    pub revision: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub platforms: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelDefaults {
    #[serde(default)]
    pub defaults: BTreeMap<String, String>,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ModelProfile {
    pub provider: String,
    pub model: String,
    #[serde(default)]
    pub endpoint: Option<String>,
    #[serde(default = "default_credential_ref")]
    pub credential_ref: String,
}

fn default_credential_ref() -> String {
    "none".to_owned()
}

impl Registry {
    /// The daemon's loopback port; 0 lets the system choose.
    pub fn daemon_port(&self) -> u16 {
        self.daemon
            .as_ref()
            .and_then(|daemon| daemon.port)
            .unwrap_or(0)
    }

    /// Returns the registered project whose checkout contains `path`.
    /// When projects are nested, the deepest one wins.
    /// The peer whose certificate has `fingerprint`.
    pub fn peer_with_fingerprint(&self, fingerprint: &str) -> Option<&Peer> {
        self.peers
            .iter()
            .find(|peer| peer.fingerprint == fingerprint)
    }

    pub fn peer(&self, id: &str) -> Option<&Peer> {
        self.peers.iter().find(|peer| peer.id == id)
    }

    pub fn project_containing(&self, path: &str) -> Option<&Project> {
        self.projects
            .iter()
            .filter(|project| crate::domain::path::is_within(&project.path, path))
            .max_by_key(|project| crate::domain::path::normalize(&project.path).len())
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "unsupported registry schema {}; this build supports {}",
                self.schema_version, SCHEMA_VERSION
            ));
        }
        require_text("machine.id", &self.machine.id)?;
        require_text("machine.os", &self.machine.os)?;
        require_text("control_plane.remote", &self.control_plane.remote)?;
        require_text("control_plane.revision", &self.control_plane.revision)?;

        let mut project_ids = HashSet::new();
        for project in &self.projects {
            require_text("project.id", &project.id)?;
            require_text("project.organization", &project.organization)?;
            require_text("project.remote", &project.remote)?;
            require_text("project.revision", &project.revision)?;
            require_text("project.path", &project.path)?;
            if !project_ids.insert(&project.id) {
                return Err(format!("duplicate project id: {}", project.id));
            }
        }

        let mut tool_ids = HashSet::new();
        for tool in &self.tools {
            require_text("tool.id", &tool.id)?;
            require_text("tool.repository", &tool.repository)?;
            require_text("tool.revision", &tool.revision)?;
            if !tool_ids.insert(&tool.id) {
                return Err(format!("duplicate tool id: {}", tool.id));
            }
        }

        for (profile_id, profile) in &self.model_profiles {
            require_text("model profile id", profile_id)?;
            require_text("model profile provider", &profile.provider)?;
            require_text("model profile model", &profile.model)?;
            validate_credential_ref(&profile.credential_ref)?;
            if let Some(endpoint) = &profile.endpoint {
                validate_endpoint(endpoint)?;
            }
        }

        for (harness, profile_id) in &self.models.defaults {
            require_text("model default harness", harness)?;
            if !self.model_profiles.contains_key(profile_id) {
                return Err(format!(
                    "model default for {harness} references missing profile {profile_id}"
                ));
            }
        }

        if let Some(node) = &self.node
            && !is_plain_name(&node.id)
        {
            return Err(format!("node id `{}` must be a plain name", node.id));
        }
        let mut peer_ids = HashSet::new();
        let mut fingerprints = HashSet::new();
        for peer in &self.peers {
            if !is_plain_name(&peer.id) {
                return Err(format!("peer id `{}` must be a plain name", peer.id));
            }
            if !peer_ids.insert(&peer.id) {
                return Err(format!("duplicate peer id: {}", peer.id));
            }
            if !is_fingerprint(&peer.fingerprint) {
                return Err(format!(
                    "peer {} has an invalid fingerprint; expected sha256: and 64 lowercase hex digits",
                    peer.id
                ));
            }
            if !fingerprints.insert(&peer.fingerprint) {
                return Err(format!(
                    "peer {} repeats another peer's fingerprint",
                    peer.id
                ));
            }
            require_text("peer address", &peer.address)?;
            for grant in &peer.grants {
                if !is_plain_name(&grant.organization) {
                    return Err(format!(
                        "peer {} grant organization `{}` must be a plain name",
                        peer.id, grant.organization
                    ));
                }
            }
        }

        for source in self.memory.iter().flat_map(|memory| &memory.docs) {
            require_text("memory docs path", &source.path)?;
            let plain = !source.scope.is_empty()
                && source
                    .scope
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
                && !source.scope.starts_with('.');
            if !plain {
                return Err(format!(
                    "memory docs scope `{}` must be an organization id or `{SHARED_SCOPE}`",
                    source.scope
                ));
            }
        }
        Ok(())
    }
}

fn require_text(name: &str, value: &str) -> Result<(), String> {
    if value.trim().is_empty() {
        return Err(format!("{name} must not be empty"));
    }
    Ok(())
}

fn validate_endpoint(endpoint: &str) -> Result<(), String> {
    let Some((scheme, remainder)) = endpoint.split_once("://") else {
        return Err("model endpoint must use an http:// or https:// URL".to_owned());
    };
    if !matches!(scheme, "http" | "https") || remainder.is_empty() {
        return Err("model endpoint must use an http:// or https:// URL".to_owned());
    }
    let authority = remainder.split('/').next().unwrap_or_default();
    if authority.is_empty()
        || authority.contains('@')
        || endpoint.contains('?')
        || endpoint.contains('#')
    {
        return Err("model endpoint must not embed credentials".to_owned());
    }
    Ok(())
}

fn validate_credential_ref(value: &str) -> Result<(), String> {
    if value == "none" {
        return Ok(());
    }
    if let Some(name) = value.strip_prefix("env:")
        && !name.is_empty()
        && name.chars().all(|character| {
            character.is_ascii_uppercase() || character.is_ascii_digit() || character == '_'
        })
    {
        return Ok(());
    }
    if let Some(reference) = value.strip_prefix("keyring:")
        && reference
            .split_once('/')
            .is_some_and(|(service, account)| !service.is_empty() && !account.is_empty())
    {
        return Ok(());
    }
    Err("credential_ref must be 'none', 'env:VARIABLE', or 'keyring:SERVICE/ACCOUNT'".to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn registry(projects: &[(&str, &str, &str)]) -> Registry {
        let mut text = String::from(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n\
             [control_plane]\nremote = \"r\"\nrevision = \"main\"\n",
        );
        for (id, organization, path) in projects {
            text.push_str(&format!(
                "[[projects]]\nid = \"{id}\"\norganization = \"{organization}\"\n\
                 remote = \"r\"\nrevision = \"main\"\npath = \"{path}\"\n"
            ));
        }
        toml::from_str(&text).expect("test registry parses")
    }

    #[test]
    fn memory_docs_are_declared_with_a_scope() {
        let base = "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n";
        let registry: Registry = toml::from_str(&format!(
            "{base}[memory]\n[[memory.docs]]\npath = \"C:/docs\"\nscope = \"shared\"\n"
        ))
        .expect("parses");
        registry.validate().expect("valid");
        let memory = registry.memory.as_ref().expect("memory");
        assert_eq!(memory.path, None);
        assert_eq!(memory.docs[0].scope, SHARED_SCOPE);
        let registry: Registry = toml::from_str(&format!(
            "{base}[[memory.docs]]\npath = \"C:/docs\"\nscope = \"../x\"\n"
        ))
        .expect("parses");
        assert!(registry.validate().is_err());
    }

    #[test]
    fn the_daemon_port_is_optional() {
        let base = "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n";
        let without: Registry = toml::from_str(base).expect("parses");
        assert_eq!(without.daemon_port(), 0);
        let with: Registry =
            toml::from_str(&format!("{base}[daemon]\nport = 7419\n")).expect("parses");
        assert_eq!(with.daemon_port(), 7419);
    }

    #[test]
    fn finds_the_project_containing_a_path() {
        let registry = registry(&[
            ("app", "Gurren", "C:/Projects/Gurren/app"),
            ("api", "OBAAS", "C:/Projects/OBAAS/api"),
        ]);
        let project = registry
            .project_containing(r"C:\Projects\OBAAS\api\src")
            .expect("path belongs to a project");
        assert_eq!(project.id, "api");
    }

    #[test]
    fn a_path_outside_every_project_has_no_project() {
        let registry = registry(&[("app", "Gurren", "C:/Projects/Gurren/app")]);
        assert!(registry.project_containing("C:/Users/me/notes").is_none());
    }

    #[test]
    fn the_deepest_nested_project_wins() {
        let registry = registry(&[
            ("mono", "Gurren", "C:/Projects/Gurren/mono"),
            ("web", "Personal", "C:/Projects/Gurren/mono/web"),
        ]);
        let project = registry
            .project_containing("C:/Projects/Gurren/mono/web/src/app.ts")
            .expect("path belongs to a project");
        assert_eq!(project.id, "web");
    }
}
