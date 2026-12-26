use crate::domain::peer::{NodeConfig, Peer, is_fingerprint, is_plain_name};
use crate::domain::task::{Executor, Input, Output};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

pub const SCHEMA_VERSION: u32 = 1;
/// Lowest and highest lifetime, in hours, the owner may allow for a chat grant.
pub const MIN_CHAT_GRANT_HOURS: u64 = 1;
pub const MAX_CHAT_GRANT_HOURS: u64 = 720;
/// Default lifetime, in hours, of a peer grant made from chat.
pub const CHAT_GRANT_HOURS: u64 = 12;

/// Owner's settings for grants requested from chat (`[nodes]`).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct NodesConfig {
    /// Longest (and default) lifetime, in hours, of a grant made from chat.
    #[serde(default)]
    pub chat_grant_hours: Option<u64>,
}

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
    /// Owner's settings for grants requested from chat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub nodes: Option<NodesConfig>,
    #[serde(default)]
    pub peers: Vec<Peer>,
    /// The owner's settings per task executor, by harness id.
    #[serde(default)]
    pub executors: BTreeMap<String, ExecutorConfig>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub extensions: Option<ExtensionsConfig>,
    /// How the context package is built.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub context: Option<ContextConfig>,
    /// The owner's workspace (spec 0008), checked out on this machine.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workspace: Option<WorkspaceConfig>,
    /// Where the workspace's projects are checked out on this machine.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub checkouts: Vec<Checkout>,
}

/// Where this machine keeps the owner's workspace, and its remote.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct WorkspaceConfig {
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<String>,
    /// Days a file fetched on demand stays on this machine without being
    /// read before it goes back to the remote (spec 0025 R0; default 30).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keep_days: Option<u32>,
    /// `false` leaves local workspace changes to `igris space sync`
    /// instead of the daemon's automatic rounds (spec 0025 R1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub auto_sync: Option<bool>,
}

/// The default of `[workspace] keep_days`.
pub const KEEP_DAYS: u32 = 30;

/// A workspace project checked out on this machine.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Checkout {
    pub project: String,
    pub path: String,
}

/// What the owner adds to a harness's task runs. These arguments may skip
/// approvals or widen a sandbox; only the owner sets them, never a request.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutorConfig {
    /// Defines the executor as data: the program, then its arguments, with
    /// `{result_file}` and `{workdir}` filled at launch. Without it the
    /// name must be a built-in harness, which these settings adjust.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub command: Vec<String>,
    /// How the instruction reaches the program; default: standard input.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Input>,
    /// Where the final message is read; default: the last lines printed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<Output>,
    #[serde(default)]
    pub args: Vec<String>,
    /// Seconds before a task is ended; the default is two hours.
    #[serde(default)]
    pub time_limit: Option<u64>,
    /// The flag an executor defined here takes a model with (`--model`);
    /// without it, its tasks refuse a model profile (spec 0023).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model_flag: Option<String>,
}

impl ExecutorConfig {
    /// The executor `name` this entry defines, when it has a `command`.
    pub fn executor(&self, name: &str) -> Option<Executor> {
        let (program, args) = self.command.split_first()?;
        Some(Executor {
            harness: name.to_owned(),
            program: program.clone(),
            args: args.to_vec(),
            input: self.input.unwrap_or(Input::Stdin),
            output: self.output.unwrap_or(Output::Text),
            aliases: Vec::new(),
            refused: Vec::new(),
            policy_args: None,
            model_flag: self.model_flag.clone(),
        })
    }

    fn validate(&self, name: &str) -> Result<(), String> {
        if let Some(flag) = &self.model_flag {
            if self.command.is_empty() {
                return Err(format!(
                    "executor {name}: model_flag is for an executor defined with a command; a built-in harness knows its own"
                ));
            }
            let name_part = flag.trim_start_matches('-');
            if !flag.starts_with('-')
                || flag.len() > 64
                || name_part.is_empty()
                || !name_part
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
            {
                return Err(format!(
                    "executor {name}: model_flag `{flag}` must be one flag such as --model"
                ));
            }
        }
        if !is_plain_name(name) {
            return Err(format!("executor name `{name}` must be a plain name"));
        }
        let Some(program) = self.command.first() else {
            if self.input.is_some() || self.output.is_some() {
                return Err(format!(
                    "executor {name} sets input or output without a command"
                ));
            }
            return Ok(());
        };
        let bare = !program.contains(['/', '\\']);
        if program.trim().is_empty() || !(bare || looks_absolute(program)) {
            return Err(format!(
                "executor {name}: the program must be a name found on PATH or an absolute path, never a relative one"
            ));
        }
        if self.output == Some(Output::ResultFile)
            && !self.command.iter().any(|arg| arg.contains("{result_file}"))
        {
            return Err(format!(
                "executor {name} reads a result file but its command never names {{result_file}}"
            ));
        }
        Ok(())
    }
}

/// Where `igris <name>` finds `igris-<name>` programs before `PATH`, and
/// the time they may run.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ExtensionsConfig {
    #[serde(default)]
    pub dirs: Vec<String>,
    /// Seconds before an extension is ended; the default is two hours.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub time_limit: Option<u64>,
}

/// The context package's settings.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ContextConfig {
    /// The package size in kilobytes, 4 to 64; smaller for models with a
    /// small context window. The default is 16.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub package_kb: Option<usize>,
}

/// Whether `path` is absolute on any system the registry may serve: `/x`,
/// `C:/x`, `C:\x`, or `\\server\share`.
pub fn looks_absolute(path: &str) -> bool {
    let bytes = path.as_bytes();
    path.starts_with('/')
        || path.starts_with(r"\\")
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\'))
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

    /// The workspace root, when one is attached.
    pub fn space_root(&self) -> Option<&std::path::Path> {
        self.workspace
            .as_ref()
            .map(|workspace| std::path::Path::new(&workspace.path))
    }

    /// The context package size, in bytes.
    pub fn package_limit(&self) -> usize {
        self.context
            .as_ref()
            .and_then(|context| context.package_kb)
            .map_or(crate::domain::context::PACKAGE_LIMIT, |size| size * 1024)
    }

    /// Longest (and default) lifetime, in seconds, of a peer grant made from
    /// chat; the owner may raise it in `[nodes]`.
    pub fn chat_grant_seconds(&self) -> u64 {
        self.nodes
            .as_ref()
            .and_then(|nodes| nodes.chat_grant_hours)
            .unwrap_or(CHAT_GRANT_HOURS)
            * 3600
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
            if project.id == crate::domain::context::CONTEXT_PLACE {
                return Err(format!(
                    "project id `{}` is reserved for working in a context folder of the workspace",
                    project.id
                ));
            }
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
        if let Some(hours) = self.nodes.as_ref().and_then(|nodes| nodes.chat_grant_hours)
            && !(MIN_CHAT_GRANT_HOURS..=MAX_CHAT_GRANT_HOURS).contains(&hours)
        {
            return Err(format!(
                "nodes.chat_grant_hours is {hours}; use {MIN_CHAT_GRANT_HOURS} to {MAX_CHAT_GRANT_HOURS}"
            ));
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

        if let Some(workspace) = &self.workspace
            && !looks_absolute(&workspace.path)
        {
            return Err(format!(
                "workspace path `{}` must be an absolute path",
                workspace.path
            ));
        }
        let mut checkout_ids = HashSet::new();
        for checkout in &self.checkouts {
            if !is_plain_name(&checkout.project) || !checkout_ids.insert(&checkout.project) {
                return Err(format!(
                    "checkout `{}` must name a project once, by its plain id",
                    checkout.project
                ));
            }
            if !looks_absolute(&checkout.path) {
                return Err(format!(
                    "checkout of {} must be an absolute path",
                    checkout.project
                ));
            }
        }

        for (name, executor) in &self.executors {
            executor.validate(name)?;
        }
        if let Some(size) = self.context.as_ref().and_then(|context| context.package_kb) {
            let (min, max) = (
                crate::domain::context::MIN_LIMIT / 1024,
                crate::domain::context::MAX_LIMIT / 1024,
            );
            if !(min..=max).contains(&size) {
                return Err(format!("context.package_kb is {size}; use {min} to {max}"));
            }
        }
        for dir in self
            .extensions
            .iter()
            .flat_map(|extensions| &extensions.dirs)
        {
            if !looks_absolute(dir) {
                return Err(format!("extension folder `{dir}` must be an absolute path"));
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
    fn the_context_place_id_is_no_project_s() {
        let taken = registry(&[(crate::domain::context::CONTEXT_PLACE, "gurren", "C:/x")]);
        let error = taken.validate().expect_err("reserved");
        assert!(error.contains("reserved"), "{error}");
        registry(&[("context", "gurren", "C:/x")])
            .validate()
            .expect("an ordinary id");
    }

    #[test]
    fn an_executor_defined_as_data_becomes_a_runnable_executor() {
        let base = "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n";
        let registry: Registry = toml::from_str(&format!(
            "{base}[executors.aider]\ncommand = [\"aider\", \"--yes\", \"--message\"]\ninput = \"argument\"\noutput = \"text\"\ntime_limit = 600\n[executors.codex]\nargs = [\"--sandbox\", \"workspace-write\"]\n"
        ))
        .expect("parses");
        registry.validate().expect("valid");
        let executor = registry.executors["aider"]
            .executor("aider")
            .expect("data executor");
        assert_eq!(executor.harness, "aider");
        assert_eq!(executor.program, "aider");
        assert_eq!(executor.args, ["--yes", "--message"]);
        assert_eq!(executor.input, crate::domain::task::Input::LastArgument);
        assert_eq!(executor.output, crate::domain::task::Output::Text);
        assert!(
            registry.executors["codex"].executor("codex").is_none(),
            "settings only"
        );
        for (bad, why) in [
            ("[executors.\"a b\"]\ncommand = [\"x\"]\n", "name"),
            ("[executors.x]\ncommand = [\"./x\"]\n", "relative program"),
            ("[executors.x]\ncommand = [\"bin/x\"]\n", "relative program"),
            ("[executors.x]\ncommand = [\"\"]\n", "empty program"),
            (
                "[executors.x]\ninput = \"stdin\"\n",
                "input without command",
            ),
            (
                "[executors.x]\ncommand = [\"x\"]\noutput = \"result-file\"\n",
                "result file never named",
            ),
        ] {
            let registry: Registry = toml::from_str(&format!("{base}{bad}")).expect("parses");
            assert!(registry.validate().is_err(), "accepted a {why}: {bad}");
        }
        let registry: Registry = toml::from_str(&format!(
            "{base}[executors.x]\ncommand = [\"C:/tools/x.exe\", \"-o\", \"{{result_file}}\"]\noutput = \"result-file\"\n"
        ))
        .expect("parses");
        registry
            .validate()
            .expect("an absolute program writing a result file");
    }

    #[test]
    fn an_owner_executor_may_take_a_model_with_one_flag() {
        let base = "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n";
        let registry: Registry = toml::from_str(&format!(
            "{base}[executors.aider]\ncommand = [\"aider\"]\nmodel_flag = \"--model\"\n"
        ))
        .expect("parses");
        registry.validate().expect("valid");
        let executor = registry.executors["aider"]
            .executor("aider")
            .expect("executor");
        assert_eq!(executor.model_flag.as_deref(), Some("--model"));
        for bad in [
            "[executors.codex]\nmodel_flag = \"--model\"\n",
            "[executors.x]\ncommand = [\"x\"]\nmodel_flag = \"model\"\n",
            "[executors.x]\ncommand = [\"x\"]\nmodel_flag = \"--model x\"\n",
            "[executors.x]\ncommand = [\"x\"]\nmodel_flag = \"--\"\n",
        ] {
            let registry: Registry = toml::from_str(&format!("{base}{bad}")).expect("parses");
            assert!(registry.validate().is_err(), "accepted {bad}");
        }
    }

    #[test]
    fn extension_folders_are_absolute() {
        let base = "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n";
        let registry: Registry = toml::from_str(&format!(
            "{base}[extensions]\ndirs = [\"C:/igris/ext\", \"/opt/igris\"]\ntime_limit = 60\n"
        ))
        .expect("parses");
        registry.validate().expect("valid");
        assert_eq!(
            registry.extensions.as_ref().expect("extensions").time_limit,
            Some(60)
        );
        let registry: Registry =
            toml::from_str(&format!("{base}[extensions]\ndirs = [\"ext\"]\n")).expect("parses");
        assert!(registry.validate().is_err(), "a relative extension folder");
    }

    #[test]
    fn the_context_package_size_is_set_in_kilobytes_within_bounds() {
        let base = "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n";
        let registry: Registry = toml::from_str(base).expect("parses");
        assert_eq!(
            registry.package_limit(),
            crate::domain::context::PACKAGE_LIMIT
        );
        let registry: Registry =
            toml::from_str(&format!("{base}[context]\npackage_kb = 6\n")).expect("parses");
        registry.validate().expect("valid");
        assert_eq!(registry.package_limit(), 6 * 1024);
        for size in [2, 100] {
            let registry: Registry =
                toml::from_str(&format!("{base}[context]\npackage_kb = {size}\n")).expect("parses");
            assert!(registry.validate().is_err(), "package_kb = {size}");
        }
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
    fn chat_grant_hours_is_validated() {
        let base = "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n";
        let with: Registry =
            toml::from_str(&format!("{base}[nodes]\nchat_grant_hours = 24\n")).expect("parses");
        with.validate().expect("valid");
        for hours in [0, 721] {
            let bad: Registry =
                toml::from_str(&format!("{base}[nodes]\nchat_grant_hours = {hours}\n"))
                    .expect("parses");
            assert!(bad.validate().is_err(), "chat_grant_hours = {hours}");
        }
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
