//! Kits (spec 0009, slice K1): typed `kit.toml` manifest and validation.
//! A kit bundles scripts and their declared runtime, functions, and uses.

use crate::domain::peer::is_plain_name;
use crate::domain::space::{SCHEMA, reserved_env, valid_env_name};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Default per-function execution time limit in seconds.
pub const DEFAULT_TIME_LIMIT: u64 = 300;

/// Maximum per-function execution time limit in seconds (24 hours).
pub const MAX_TIME_LIMIT: u64 = 86_400;

/// A validated `kit.toml` manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    #[serde(rename = "type")]
    pub file_type: String,
    pub schema: u32,
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub description: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub organizations: Vec<String>,
    pub runtime: Runtime,
    #[serde(default)]
    pub functions: Vec<Function>,
    #[serde(default)]
    pub uses: Uses,
    /// How a `docker` kit's container reaches the machine.
    #[serde(default, skip_serializing_if = "DockerOptions::is_default")]
    pub docker: DockerOptions,
}

/// What a `docker` kit's container may reach: the caller's working folder
/// (read-only unless it says otherwise) and the network (off unless it
/// says otherwise).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DockerOptions {
    #[serde(default)]
    pub workspace: WorkspaceMount,
    #[serde(default)]
    pub network: bool,
}

impl DockerOptions {
    fn is_default(&self) -> bool {
        *self == DockerOptions::default()
    }
}

/// How the caller's working folder is mounted in a `docker` kit.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceMount {
    #[default]
    Read,
    Write,
    None,
}

/// Which runtime executes a kit's functions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeKind {
    Mise,
    Docker,
    None,
}

impl RuntimeKind {
    pub fn name(self) -> &'static str {
        match self {
            RuntimeKind::Mise => "mise",
            RuntimeKind::Docker => "docker",
            RuntimeKind::None => "none",
        }
    }

    pub fn parse(text: &str) -> Result<RuntimeKind, String> {
        match text {
            "mise" => Ok(RuntimeKind::Mise),
            "docker" => Ok(RuntimeKind::Docker),
            "none" => Ok(RuntimeKind::None),
            _ => Err(format!(
                "unknown runtime kind `{text}`; use mise, docker, or none"
            )),
        }
    }
}

/// Runtime declaration for a kit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Runtime {
    pub kind: RuntimeKind,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub tools: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup: Vec<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

/// How function parameters are passed to the script.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum InputMode {
    #[default]
    Json,
    Args,
}

/// One callable function exposed by a kit.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Function {
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub run: Vec<String>,
    #[serde(default)]
    pub input: InputMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parameters: Option<serde_json::Value>,
    #[serde(default = "default_time_limit")]
    pub time_limit: u64,
}

fn default_time_limit() -> u64 {
    DEFAULT_TIME_LIMIT
}

/// Dependencies a kit declares.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Uses {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub kits: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub igris: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub env: Vec<String>,
    /// Igris secrets the kit receives, by id, where their scope covers the
    /// call (spec 0028 A2).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub secrets: Vec<String>,
    /// Servers of the workspace the kit reaches with `$IGRIS_EXE ssh`, by
    /// id, with `ssh` in `igris` (spec 0028 A3).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub servers: Vec<String>,
}

/// Parses and validates a `kit.toml` document, reporting every problem found.
/// The caller checks that `manifest.name` matches the kit folder name.
/// The Igris features a kit may declare in `uses.igris` and call through
/// `$IGRIS_EXE` (spec 0009 K4).
pub const FEATURES: &[&str] = &["context", "memory.search", "tasks", "ideas", "ssh"];

/// A model provider's credential: harness logins stay with the harness
/// (AGENTS.md), so no kit receives one.
fn model_credential(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    [
        "ANTHROPIC_",
        "CLAUDE_CODE_",
        "OPENAI_",
        "AZURE_OPENAI_",
        "GEMINI_",
        "OPENROUTER_",
    ]
    .iter()
    .any(|prefix| upper.starts_with(prefix))
        || matches!(
            upper.as_str(),
            "GOOGLE_API_KEY"
                | "GOOGLE_APPLICATION_CREDENTIALS"
                | "AWS_BEARER_TOKEN_BEDROCK"
                | "MISTRAL_API_KEY"
                | "GROQ_API_KEY"
                | "DEEPSEEK_API_KEY"
                | "XAI_API_KEY"
                | "NOUS_API_KEY"
        )
}

pub fn validate(text: &str) -> Result<Manifest, Vec<String>> {
    let manifest: Manifest = match toml::from_str(text) {
        Ok(value) => value,
        Err(error) => return Err(vec![format!("invalid kit manifest: {}", error.message())]),
    };
    let mut problems = Vec::new();
    if manifest.file_type != "kit" {
        problems.push("`type` must be \"kit\"".to_owned());
    }
    if manifest.schema != SCHEMA {
        problems.push(format!("`schema` must be {SCHEMA}"));
    }
    if !is_plain_name(&manifest.name) {
        problems.push("kit name must be a plain name".to_owned());
    }
    if !manifest.version.split('.').count().eq(&3)
        || manifest.version.split('.').any(|part| {
            part.is_empty()
                || !part.bytes().all(|b| b.is_ascii_digit())
                || (part.len() > 1 && part.starts_with('0'))
        })
    {
        problems.push("version must be MAJOR.MINOR.PATCH".to_owned());
    }
    if manifest.functions.is_empty() {
        problems.push("at least one function is required".to_owned());
    }
    for feature in &manifest.uses.igris {
        if !FEATURES.contains(&feature.as_str()) {
            problems.push(format!(
                "uses.igris: `{feature}` is not an Igris feature a kit may call; use {}",
                FEATURES.join(", ")
            ));
        }
    }
    if manifest
        .organizations
        .iter()
        .any(|v| v != "*" && !is_plain_name(v))
    {
        problems.push("organizations must be `*` or plain ids".to_owned());
    }
    match manifest.runtime.kind {
        RuntimeKind::Mise => {
            if manifest.runtime.image.is_some() || manifest.runtime.build.is_some() {
                problems.push("image and build are docker-only".to_owned());
            }
        }
        RuntimeKind::None => {
            if !manifest.runtime.tools.is_empty()
                || !manifest.runtime.setup.is_empty()
                || manifest.runtime.image.is_some()
                || manifest.runtime.build.is_some()
            {
                problems.push(
                    "tools, setup, image, and build are not valid for runtime none".to_owned(),
                );
            }
        }
        RuntimeKind::Docker => {
            if !manifest.runtime.tools.is_empty() || !manifest.runtime.setup.is_empty() {
                problems.push("tools and setup are mise-only".to_owned());
            }
            let pinned = manifest.runtime.image.as_deref().is_some_and(|image| {
                image.rsplit_once("@sha256:").is_some_and(|(repo, hash)| {
                    !repo.is_empty()
                        && hash.len() == 64
                        && hash.bytes().all(|b| b.is_ascii_hexdigit())
                })
            });
            let build_ok = manifest
                .runtime
                .build
                .as_deref()
                .is_some_and(safe_relative_path);
            if usize::from(pinned) + usize::from(build_ok) != 1 {
                problems.push(
                    "docker requires exactly one valid sha256-pinned image or relative build path"
                        .to_owned(),
                );
            }
        }
    }
    if manifest.runtime.kind == RuntimeKind::Docker {
        if !manifest.uses.kits.is_empty() || !manifest.uses.igris.is_empty() {
            problems.push(
                "a docker kit cannot call other kits or Igris: its container does not reach the machine's Igris"
                    .to_owned(),
            );
        }
    } else if !manifest.docker.is_default() {
        problems.push("[docker] is valid only for runtime docker".to_owned());
    }
    if manifest.runtime.setup.iter().any(Vec::is_empty) {
        problems.push("each setup entry must be a non-empty argv list".to_owned());
    }
    let mut names = HashSet::new();
    for function in &manifest.functions {
        if !is_plain_name(&function.name) {
            problems.push(format!("function name `{}` must be plain", function.name));
        }
        if !names.insert(&function.name) {
            problems.push(format!("duplicate function name `{}`", function.name));
        }
        if function.run.is_empty() {
            problems.push(format!(
                "function `{}` run must be a non-empty argv list",
                function.name
            ));
        }
        if !(1..=MAX_TIME_LIMIT).contains(&function.time_limit) {
            problems.push(format!(
                "function `{}` time_limit must be between 1 and {MAX_TIME_LIMIT}",
                function.name
            ));
        }
        if let Some(parameters) = &function.parameters
            && parameters.get("type").and_then(serde_json::Value::as_str) != Some("object")
        {
            problems.push(format!(
                "function `{}` parameters must be a JSON-schema object with type object",
                function.name
            ));
        }
    }
    for kit in &manifest.uses.kits {
        if !is_plain_name(kit) {
            problems.push(format!("uses.kits entry `{kit}` must be plain"));
        }
    }
    for env in &manifest.uses.env {
        if !valid_env_name(env) || reserved_env(env) {
            problems.push(format!("uses.env entry `{env}` is invalid or reserved"));
        } else if model_credential(env) {
            problems.push(format!(
                "uses.env entry `{env}` is a model provider credential, which Igris never passes to a kit; give the kit an Igris secret under another name"
            ));
        }
    }
    for secret in &manifest.uses.secrets {
        if !is_plain_name(secret) {
            problems.push(format!("uses.secrets entry `{secret}` must be a plain id"));
        }
    }
    for server in &manifest.uses.servers {
        if !is_plain_name(server) || server.starts_with('-') {
            problems.push(format!("uses.servers entry `{server}` must be a server id"));
        }
    }
    let ssh = manifest.uses.igris.iter().any(|feature| feature == "ssh");
    if ssh && manifest.uses.servers.is_empty() {
        problems
            .push("`ssh` in uses.igris needs uses.servers: the servers the kit reaches".to_owned());
    }
    if !ssh && !manifest.uses.servers.is_empty() {
        problems.push("uses.servers needs `ssh` in uses.igris".to_owned());
    }
    if problems.is_empty() {
        Ok(manifest)
    } else {
        Err(problems)
    }
}

/// A path inside the kit, the same on every system: parts separated by `/`
/// or `\\`, none empty, `.`, `..`, or holding a drive's `:`.
fn safe_relative_path(value: &str) -> bool {
    !value.is_empty()
        && value
            .split(['/', '\\'])
            .all(|part| !part.is_empty() && part != "." && part != ".." && !part.contains(':'))
}

/// Largest arguments a call may pass, as JSON.
pub const ARGUMENTS_LIMIT: usize = 64 * 1024;

/// Checks a call's arguments against a function's `parameters`: an object,
/// with every required property, and properties of the declared basic
/// types (`string`, `integer`, `number`, `boolean`, `object`, `array`).
/// A function without parameters takes none.
pub fn check_arguments(
    parameters: Option<&serde_json::Value>,
    arguments: &serde_json::Value,
) -> Result<(), String> {
    use serde_json::Value;
    let Value::Object(given) = arguments else {
        return Err("arguments must be a JSON object".to_owned());
    };
    if serde_json::to_string(arguments).map_or(0, |text| text.len()) > ARGUMENTS_LIMIT {
        return Err(format!("arguments are larger than {ARGUMENTS_LIMIT} bytes"));
    }
    let Some(parameters) = parameters else {
        return if given.is_empty() {
            Ok(())
        } else {
            Err("this function takes no arguments".to_owned())
        };
    };
    for name in parameters["required"].as_array().into_iter().flatten() {
        if let Some(name) = name.as_str()
            && !given.contains_key(name)
        {
            return Err(format!("`{name}` is required"));
        }
    }
    for (name, value) in given {
        let Some(expected) = parameters["properties"][name]["type"].as_str() else {
            continue;
        };
        let matches = match expected {
            "string" => value.is_string(),
            "integer" => value.is_i64() || value.is_u64(),
            "number" => value.is_number(),
            "boolean" => value.is_boolean(),
            "object" => value.is_object(),
            "array" => value.is_array(),
            _ => true,
        };
        if !matches {
            return Err(format!("`{name}` must be {expected}"));
        }
    }
    Ok(())
}

/// The argv a call runs, with `{kit}` standing for the kit's folder, and
/// what goes to its standard input: the arguments as JSON, or appended as
/// `--name value` pairs in name order (strings as they are, other values
/// as JSON).
pub fn command(
    function: &Function,
    kit_dir: &str,
    arguments: &serde_json::Value,
) -> (Vec<String>, Option<String>) {
    let mut argv: Vec<String> = function
        .run
        .iter()
        .map(|part| part.replace("{kit}", kit_dir))
        .collect();
    match function.input {
        InputMode::Json => (argv, Some(arguments.to_string())),
        InputMode::Args => {
            if let Some(given) = arguments.as_object() {
                let mut names: Vec<&String> = given.keys().collect();
                names.sort();
                for name in names {
                    argv.push(format!("--{name}"));
                    argv.push(match &given[name] {
                        serde_json::Value::String(text) => text.clone(),
                        other => other.to_string(),
                    });
                }
            }
            (argv, None)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_checked_against_the_parameters() {
        let parameters: serde_json::Value = serde_json::json!({
            "type": "object",
            "required": ["path"],
            "properties": {"path": {"type": "string"}, "pages": {"type": "integer"}, "all": {"type": "boolean"}}
        });
        let ok = |value: serde_json::Value| check_arguments(Some(&parameters), &value);
        assert!(ok(serde_json::json!({"path": "a.pdf", "pages": 3, "all": true})).is_ok());
        assert!(
            ok(serde_json::json!({"pages": 3}))
                .unwrap_err()
                .contains("`path`")
        );
        assert!(
            ok(serde_json::json!({"path": 3}))
                .unwrap_err()
                .contains("string")
        );
        assert!(
            ok(serde_json::json!({"path": "a", "pages": 1.5}))
                .unwrap_err()
                .contains("integer")
        );
        assert!(ok(serde_json::json!(["a"])).unwrap_err().contains("object"));
        assert!(check_arguments(None, &serde_json::json!({})).is_ok());
        assert!(
            check_arguments(None, &serde_json::json!({"x": 1})).is_err(),
            "no parameters, none given"
        );
    }

    #[test]
    fn a_call_runs_its_argv_with_the_kit_folder_and_its_input() {
        let function = Function {
            name: "f".to_owned(),
            description: String::new(),
            run: vec![
                "python".to_owned(),
                "{kit}/main.py".to_owned(),
                "--fast".to_owned(),
            ],
            input: InputMode::Json,
            parameters: None,
            time_limit: 30,
        };
        let arguments = serde_json::json!({"path": "a b.pdf", "pages": 2});
        let (argv, stdin) = command(&function, "/k/pdf", &arguments);
        assert_eq!(argv, ["python", "/k/pdf/main.py", "--fast"]);
        let given: serde_json::Value =
            serde_json::from_str(stdin.as_deref().expect("stdin")).expect("json stdin");
        assert_eq!(given, arguments);
        let args = Function {
            input: InputMode::Args,
            ..function
        };
        let (argv, stdin) = command(&args, "/k/pdf", &arguments);
        assert_eq!(
            argv,
            [
                "python",
                "/k/pdf/main.py",
                "--fast",
                "--pages",
                "2",
                "--path",
                "a b.pdf"
            ]
        );
        assert_eq!(stdin, None);
    }

    const VALID_MISE: &str = r#"
type = "kit"
schema = 1
name = "pdf-extract"
version = "0.2.0"
description = "Extract text and tables from PDF files."
organizations = ["*"]

[runtime]
kind = "mise"
tools = { python = "3.12", uv = "0.5" }
setup = [["uv", "sync", "--frozen"]]

[[functions]]
name = "extract"
description = "Text of a PDF file, page by page."
run = ["uv", "run", "extract.py"]
input = "json"
parameters = { type = "object", required = ["path"], properties = { path = { type = "string" }, pages = { type = "string" } } }
time_limit = 300

[uses]
kits = ["ocr"]
igris = ["context", "memory.search"]
env = ["OCR_LANG"]
"#;

    #[test]
    fn valid_mise_kit_parses() {
        let manifest = validate(VALID_MISE).expect("valid mise kit");
        assert_eq!(manifest.name, "pdf-extract");
        assert_eq!(manifest.version, "0.2.0");
        assert_eq!(manifest.runtime.kind, RuntimeKind::Mise);
        assert_eq!(
            manifest.runtime.tools.get("python").map(String::as_str),
            Some("3.12")
        );
        assert_eq!(manifest.functions.len(), 1);
        assert_eq!(manifest.functions[0].name, "extract");
        assert_eq!(manifest.functions[0].input, InputMode::Json);
        assert_eq!(manifest.functions[0].time_limit, 300);
        assert_eq!(manifest.uses.kits, ["ocr"]);
        assert_eq!(manifest.uses.igris, ["context", "memory.search"]);
        assert_eq!(manifest.uses.env, ["OCR_LANG"]);
    }

    #[test]
    fn a_kit_lists_the_igris_secrets_it_receives_by_id() {
        let listing = VALID_MISE.replace(
            "env = [\"OCR_LANG\"]",
            "env = [\"OCR_LANG\"]\nsecrets = [\"coolify-gurren\", \"telegram.alerts\"]",
        );
        let manifest = validate(&listing).expect("valid");
        assert_eq!(manifest.uses.secrets, ["coolify-gurren", "telegram.alerts"]);
        let bad = VALID_MISE.replace(
            "env = [\"OCR_LANG\"]",
            "env = [\"OCR_LANG\"]\nsecrets = [\"../keys\"]",
        );
        let problems = validate(&bad).expect_err("not a plain id");
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("uses.secrets")),
            "{problems:?}"
        );
        assert!(validate(VALID_MISE).expect("valid").uses.secrets.is_empty());
    }

    #[test]
    fn a_kit_lists_the_servers_it_reaches_through_igris_ssh() {
        let listing = VALID_MISE
            .replace(
                r#"igris = ["context", "memory.search"]"#,
                r#"igris = ["context", "ssh"]"#,
            )
            .replace(
                "env = [\"OCR_LANG\"]",
                "env = [\"OCR_LANG\"]\nservers = [\"stalwart\"]",
            );
        let manifest = validate(&listing).expect("valid");
        assert_eq!(manifest.uses.servers, ["stalwart"]);
        for (from, to, expected) in [
            (
                r#""context", "ssh""#,
                r#""context""#,
                "uses.servers needs `ssh`",
            ),
            (
                r#"servers = ["stalwart"]"#,
                "",
                "`ssh` in uses.igris needs uses.servers",
            ),
            (
                r#"servers = ["stalwart"]"#,
                r#"servers = ["-oX"]"#,
                "uses.servers entry `-oX`",
            ),
        ] {
            let problems = validate(&listing.replace(from, to)).expect_err(expected);
            assert!(
                problems.iter().any(|problem| problem.contains(expected)),
                "{expected}: {problems:?}"
            );
        }
        assert!(validate(VALID_MISE).expect("valid").uses.servers.is_empty());
    }

    #[test]
    fn a_kit_never_receives_a_model_provider_credential() {
        for name in [
            "ANTHROPIC_API_KEY",
            "anthropic_auth_token",
            "CLAUDE_CODE_OAUTH_TOKEN",
            "OPENAI_API_KEY",
            "GEMINI_API_KEY",
            "GOOGLE_API_KEY",
            "GOOGLE_APPLICATION_CREDENTIALS",
            "OPENROUTER_API_KEY",
            "AZURE_OPENAI_API_KEY",
            "AWS_BEARER_TOKEN_BEDROCK",
        ] {
            let text = VALID_MISE.replace(r#"env = ["OCR_LANG"]"#, &format!(r#"env = ["{name}"]"#));
            assert!(validate(&text).is_err(), "{name} was accepted");
        }
        // A forge login stays possible.
        let text = VALID_MISE.replace(r#"env = ["OCR_LANG"]"#, r#"env = ["GH_TOKEN"]"#);
        assert!(validate(&text).is_ok());
    }

    #[test]
    fn a_kit_declares_only_igris_features_that_exist() {
        let with = |features: &str| {
            VALID_MISE.replace(r#"igris = ["context", "memory.search"]"#, features)
        };
        let all = with(r#"igris = ["context", "memory.search", "tasks", "ideas"]"#);
        assert!(validate(&all).is_ok());
        let problems = validate(&with(r#"igris = ["secrets"]"#)).expect_err("unknown feature");
        assert!(
            problems.iter().any(|problem| problem.contains("secrets")),
            "{problems:?}"
        );
    }

    #[test]
    fn valid_docker_image_and_build_kits_parse() {
        let hex = "a".repeat(64);
        let with_image = format!(
            r#"
type = "kit"
schema = 1
name = "img-kit"
version = "1.0.0"
description = "Docker image kit."
organizations = ["acme", "gurren"]

[runtime]
kind = "docker"
image = "ghcr.io/example/tool@sha256:{hex}"

[[functions]]
name = "run"
description = "Runs the tool."
run = ["tool", "--json"]
input = "args"
"#
        );
        let m = validate(&with_image).expect("valid docker image kit");
        assert_eq!(m.runtime.kind, RuntimeKind::Docker);
        assert_eq!(m.functions[0].input, InputMode::Args);
        assert_eq!(m.functions[0].time_limit, DEFAULT_TIME_LIMIT);

        let with_build = r#"
type = "kit"
schema = 1
name = "build-kit"
version = "0.0.1"
description = "Docker build kit."

[runtime]
kind = "docker"
build = "docker/Dockerfile"

[[functions]]
name = "run"
run = ["app"]
"#;
        let m = validate(with_build).expect("valid docker build kit");
        assert_eq!(m.runtime.build.as_deref(), Some("docker/Dockerfile"));
    }

    #[test]
    fn a_docker_kit_has_no_network_and_reads_the_working_folder_unless_it_says_so() {
        let kit = |extra: &str| {
            format!(
                "type = \"kit\"\nschema = 1\nname = \"d\"\nversion = \"1.0.0\"\n[runtime]\nkind = \"docker\"\nbuild = \"Dockerfile\"\n{extra}\n[[functions]]\nname = \"run\"\nrun = [\"app\"]\n"
            )
        };
        let plain = validate(&kit("")).expect("defaults");
        assert_eq!(plain.docker, DockerOptions::default());
        assert_eq!(plain.docker.workspace, WorkspaceMount::Read);
        assert!(!plain.docker.network);
        let open =
            validate(&kit("[docker]\nworkspace = \"write\"\nnetwork = true\n")).expect("open");
        assert_eq!(open.docker.workspace, WorkspaceMount::Write);
        assert!(open.docker.network);
        let hidden = validate(&kit("[docker]\nworkspace = \"none\"\n")).expect("hidden");
        assert_eq!(hidden.docker.workspace, WorkspaceMount::None);
        assert!(validate(&kit("[docker]\nworkspace = \"all\"\n")).is_err());
        let mise = VALID_MISE.replace("[uses]", "[docker]\nnetwork = true\n\n[uses]");
        let problems = validate(&mise).expect_err("docker options on mise");
        assert!(
            problems.iter().any(|problem| problem.contains("[docker]")),
            "{problems:?}"
        );
        // A container cannot reach the Igris program of the machine.
        let calling = format!("{}[uses]\nigris = [\"tasks\"]\n", kit(""));
        let problems = validate(&calling).expect_err("docker kit calling Igris");
        assert!(
            problems
                .iter()
                .any(|problem| problem.contains("docker kit")),
            "{problems:?}"
        );
    }

    #[test]
    fn valid_none_kit_parses() {
        let text = r#"
type = "kit"
schema = 1
name = "hello"
version = "1.2.3"
description = "Says hello."

[runtime]
kind = "none"

[[functions]]
name = "greet"
run = ["sh", "main.sh"]
"#;
        let m = validate(text).expect("valid none kit");
        assert_eq!(m.runtime.kind, RuntimeKind::None);
        assert!(m.uses.kits.is_empty());
        assert!(m.uses.env.is_empty());
    }

    #[test]
    fn reports_every_validation_problem() {
        let bad = r#"
type = "other"
schema = 2
name = "../bad"
version = "1.2"
organizations = ["*", "bad/org"]

[runtime]
kind = "none"
tools = { python = "3.12" }
setup = [[]]
image = "alpine:latest"
build = "../Dockerfile"

[[functions]]
name = "bad/name"
run = []
parameters = { type = "array" }
time_limit = 0

[[functions]]
name = "dup"
run = ["ok"]
time_limit = 90000

[[functions]]
name = "dup"
run = ["ok"]

[uses]
kits = ["../evil"]
env = ["IGRIS_TOKEN", "PATH", "1BAD"]
"#;
        let problems = validate(bad).expect_err("should fail");
        let joined = problems.join("\n");
        for expected in [
            "type",
            "schema",
            "name",
            "version",
            "organizations",
            "tools",
            "setup",
            "image",
            "build",
            "run",
            "parameters",
            "time_limit",
            "duplicate",
            "kits",
            "IGRIS_TOKEN",
            "PATH",
            "1BAD",
        ] {
            assert!(
                joined.contains(expected),
                "missing `{expected}` in problems:\n{joined}"
            );
        }
    }

    #[test]
    fn docker_runtime_rules_are_enforced() {
        let hex = "0f".repeat(32);
        let neither = r#"
type = "kit"
schema = 1
name = "dk"
version = "1.0.0"
[runtime]
kind = "docker"
[[functions]]
name = "f"
run = ["x"]
"#;
        assert!(validate(neither).is_err());

        let both = format!(
            r#"
type = "kit"
schema = 1
name = "dk"
version = "1.0.0"
[runtime]
kind = "docker"
image = "repo/app@sha256:{hex}"
build = "Dockerfile"
[[functions]]
name = "f"
run = ["x"]
"#
        );
        assert!(validate(&both).is_err());

        for bad_image in [
            "repo/app:latest",
            "repo/app@sha256:short",
            "@sha256:0000000000000000000000000000000000000000000000000000000000000000",
        ] {
            let text = format!(
                r#"
type = "kit"
schema = 1
name = "dk"
version = "1.0.0"
[runtime]
kind = "docker"
image = "{bad_image}"
[[functions]]
name = "f"
run = ["x"]
"#
            );
            assert!(validate(&text).is_err(), "{bad_image} accepted");
        }

        for bad_build in [
            "/etc/Dockerfile",
            "../Dockerfile",
            "sub/../Dockerfile",
            "C:/Dockerfile",
            "C:Dockerfile",
            "sub\\..\\Dockerfile",
            "/Dockerfile",
            "",
        ] {
            let text = format!(
                r#"
type = "kit"
schema = 1
name = "dk"
version = "1.0.0"
[runtime]
kind = "docker"
build = "{bad_build}"
[[functions]]
name = "f"
run = ["x"]
"#
            );
            assert!(validate(&text).is_err(), "{bad_build} accepted");
        }
    }

    #[test]
    fn requires_at_least_one_function_and_rejects_unknown_fields() {
        let no_fn = r#"
type = "kit"
schema = 1
name = "empty"
version = "0.1.0"
[runtime]
kind = "none"
"#;
        let problems = validate(no_fn).expect_err("no functions");
        assert!(
            problems.iter().any(|p| p.contains("function")),
            "{problems:?}"
        );

        let unknown = format!("{VALID_MISE}\nextra = true\n");
        assert!(validate(&unknown).is_err());
    }

    #[test]
    fn version_rejects_non_semver_triples() {
        for bad in [
            "1",
            "1.2",
            "1.2.3.4",
            "1.2.x",
            "v1.2.3",
            "01.2.3",
            "1.2.3-beta",
        ] {
            let text = VALID_MISE.replace("0.2.0", bad);
            assert!(validate(&text).is_err(), "version {bad} accepted");
        }
    }
}
