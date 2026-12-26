//! The Igris workspace ("space" in code, to keep it apart from project
//! checkouts): typed files and their validation. Every file Igris reads in
//! a workspace declares its type and schema, in TOML (`type = "project"`,
//! `schema = 1`) or in Markdown front matter (`type: rules`), so folders
//! can be laid out freely.

use crate::domain::peer::is_plain_name;
use crate::domain::skill;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The schema version of workspace files this build reads.
pub const SCHEMA: u32 = 1;

/// The root marker of a workspace.
pub const MARKER: &str = "igris.toml";

/// The catalog Igris generates at the workspace root.
pub const CATALOG: &str = "catalog.json";

/// The type a workspace file declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FileType {
    Workspace,
    Profile,
    Context,
    Organization,
    Project,
    Rules,
    Policy,
    Document,
    Reference,
    Recipe,
    Share,
    Kit,
    Idea,
    Secret,
    Skill,
    Mcp,
    Node,
    Model,
    Server,
}

/// The statuses of an idea (decision 0001 §12): captured and waiting for
/// review, ripe for framing, promoted into a spec, or dropped.
pub const IDEA_STATUSES: &[&str] = &["review", "ripe", "promoted", "dropped"];

/// Statuses of ideas still waiting for the owner.
pub const IDEAS_WAITING: &[&str] = &["review", "ripe"];

impl FileType {
    /// Whether every machine holds files of this type (spec 0025 R0):
    /// settings, rules, skills, MCP servers, model profiles, secret
    /// descriptions and kit manifests. Documents, ideas, references and
    /// recipes stay on the remote until someone reads them.
    pub fn essential(self) -> bool {
        !matches!(
            self,
            FileType::Document | FileType::Idea | FileType::Reference | FileType::Recipe
        )
    }

    pub fn parse(name: &str) -> Option<FileType> {
        Some(match name {
            "workspace" => FileType::Workspace,
            "profile" => FileType::Profile,
            "context" => FileType::Context,
            "organization" => FileType::Organization,
            "project" => FileType::Project,
            "rules" => FileType::Rules,
            "policy" => FileType::Policy,
            "document" => FileType::Document,
            "reference" => FileType::Reference,
            "recipe" => FileType::Recipe,
            "share" => FileType::Share,
            "kit" => FileType::Kit,
            "idea" => FileType::Idea,
            "secret" => FileType::Secret,
            "skill" => FileType::Skill,
            "mcp" => FileType::Mcp,
            "node" => FileType::Node,
            "model" => FileType::Model,
            "server" => FileType::Server,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            FileType::Workspace => "workspace",
            FileType::Profile => "profile",
            FileType::Context => "context",
            FileType::Organization => "organization",
            FileType::Project => "project",
            FileType::Rules => "rules",
            FileType::Policy => "policy",
            FileType::Document => "document",
            FileType::Reference => "reference",
            FileType::Recipe => "recipe",
            FileType::Share => "share",
            FileType::Kit => "kit",
            FileType::Idea => "idea",
            FileType::Secret => "secret",
            FileType::Skill => "skill",
            FileType::Mcp => "mcp",
            FileType::Node => "node",
            FileType::Model => "model",
            FileType::Server => "server",
        }
    }

    /// Whether files of this type carry an `id` other files refer to.
    fn has_id(self) -> bool {
        matches!(
            self,
            FileType::Context
                | FileType::Organization
                | FileType::Project
                | FileType::Reference
                | FileType::Recipe
                | FileType::Share
                | FileType::Kit
                | FileType::Idea
                | FileType::Secret
                | FileType::Skill
                | FileType::Mcp
                | FileType::Node
                | FileType::Model
                | FileType::Server
        )
    }

    /// Whether files of this type apply to a scope.
    fn scoped(self) -> bool {
        matches!(
            self,
            FileType::Rules
                | FileType::Policy
                | FileType::Document
                | FileType::Idea
                | FileType::Secret
                | FileType::Skill
                | FileType::Mcp
                | FileType::Server
        )
    }
}

/// What a file of one type holds, told to a harness that helps the user
/// fill the workspace; it follows docs/reference/formats/workspace.md.
pub struct Schema {
    pub file_type: FileType,
    pub format: &'static str,
    pub required: &'static str,
    pub optional: &'static str,
}

const fn schema(
    file_type: FileType,
    format: &'static str,
    required: &'static str,
    optional: &'static str,
) -> Schema {
    Schema {
        file_type,
        format,
        required,
        optional,
    }
}

/// The schema 1 of each type.
pub const SCHEMAS: &[Schema] = &[
    schema(
        FileType::Workspace,
        "TOML, only igris.toml at the root",
        "kind (personal or organization), owner",
        "nothing",
    ),
    schema(
        FileType::Profile,
        "TOML",
        "name",
        "languages, anything for the user's own use",
    ),
    schema(
        FileType::Context,
        "TOML",
        "id",
        "kind (employer, client, personal, community, other), name",
    ),
    schema(
        FileType::Organization,
        "TOML",
        "id",
        "name, [node] (id, address HOST:PORT, fingerprint)",
    ),
    schema(
        FileType::Project,
        "TOML",
        "id, remote, context or organization",
        "branch (default main), assets",
    ),
    schema(
        FileType::Rules,
        "Markdown",
        "nothing besides type and schema",
        "scope (default all); the body is given to agents verbatim",
    ),
    schema(
        FileType::Policy,
        "TOML",
        "nothing besides type and schema",
        "scope (default all), deny and ask rules",
    ),
    schema(
        FileType::Document,
        "Markdown",
        "nothing besides type and schema",
        "scope (default all), audience; agents see its path and first heading",
    ),
    schema(
        FileType::Reference,
        "TOML",
        "id, kind, location (never a secret value)",
        "name, sha256, size, note",
    ),
    schema(
        FileType::Recipe,
        "TOML",
        "id, command (a list) or kit",
        "output, sha256, size, note",
    ),
    schema(
        FileType::Share,
        "TOML",
        "id, audience (contributors)",
        "projects, include (workspace paths), cache",
    ),
    schema(FileType::Kit, "TOML", "id (or name)", "see spec 0009"),
    schema(
        FileType::Idea,
        "Markdown",
        "id, status (review, ripe, promoted, dropped)",
        "scope (default all), captured, from, promoted_to, reason",
    ),
    schema(
        FileType::Secret,
        "TOML",
        "id, env (a variable name)",
        "scope (default all), description; never a value",
    ),
    schema(
        FileType::Skill,
        "a folder: SKILL.md (Agent Skills: name, description) and its files; optional skill.toml beside it",
        "SKILL.md with name (equal to the folder name) and description",
        "skill.toml: scope (default all), imported_from, command (true, false, or the `/` command's name; default the skill's name)",
    ),
    schema(
        FileType::Mcp,
        "TOML",
        "id, command (a list) or url (https://)",
        "secrets (ids of declared secrets), env (plain values), scope (default all); never a secret value",
    ),
    schema(
        FileType::Server,
        "TOML, one server reached over SSH (servers/<id>.toml)",
        "id, host, user, key (the id of an ssh-key secret)",
        "port (default 22), scope (default all), host_key (pinned by `igris server pin`), description; never a key",
    ),
    schema(
        FileType::Node,
        "TOML, one machine of the workspace's owner (nodes/<id>.toml)",
        "id (the node id), fingerprint (sha256: and 64 lowercase hex digits)",
        "name",
    ),
    schema(
        FileType::Model,
        "TOML, one model profile for launched tasks (models/<id>.toml)",
        "id, [harnesses] harness = \"model string\" (1-200 characters, never starting with `-`)",
        "description",
    ),
];

/// Who owns a workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WorkspaceKind {
    Personal,
    Organization,
}

/// Where a rules, policy, or document file applies.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(into = "String", try_from = "String")]
pub enum Scope {
    All,
    Context(String),
    Organization(String),
    Project(String),
}

impl Scope {
    pub fn parse(text: &str) -> Result<Scope, String> {
        if text == "all" {
            return Ok(Scope::All);
        }
        let (kind, id) = text.split_once(':').ok_or_else(|| {
            format!("scope `{text}`: use all, context:ID, organization:ID, or project:ID")
        })?;
        if !is_plain_name(id) {
            return Err(format!("scope `{text}`: `{id}` is not a plain id"));
        }
        match kind {
            "context" => Ok(Scope::Context(id.to_owned())),
            "organization" => Ok(Scope::Organization(id.to_owned())),
            "project" => Ok(Scope::Project(id.to_owned())),
            _ => Err(format!(
                "scope `{text}`: use all, context:ID, organization:ID, or project:ID"
            )),
        }
    }

    /// The file type and id this scope refers to, if any.
    pub fn target(&self) -> Option<(FileType, &str)> {
        match self {
            Scope::All => None,
            Scope::Context(id) => Some((FileType::Context, id)),
            Scope::Organization(id) => Some((FileType::Organization, id)),
            Scope::Project(id) => Some((FileType::Project, id)),
        }
    }
}

impl From<Scope> for String {
    fn from(scope: Scope) -> String {
        match scope {
            Scope::All => "all".to_owned(),
            Scope::Context(id) => format!("context:{id}"),
            Scope::Organization(id) => format!("organization:{id}"),
            Scope::Project(id) => format!("project:{id}"),
        }
    }
}

impl TryFrom<String> for Scope {
    type Error = String;
    fn try_from(text: String) -> Result<Scope, String> {
        Scope::parse(&text)
    }
}

/// What the catalog records of one typed file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    #[serde(rename = "type")]
    pub file_type: FileType,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub scope: Option<Scope>,
    /// Relative to the workspace root, with `/`.
    pub path: String,
    /// For a document or an idea, which may stay on the remote (spec 0025
    /// R0): its title (front matter `title`, else its first `# ` heading),
    /// its `description`, and an idea's `status`, so it can be listed and
    /// searched without its content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

/// The longest title or description the catalog keeps, in characters.
pub const SUMMARY_LIMIT: usize = 160;

/// One line of at most `SUMMARY_LIMIT` characters, control characters
/// turned into spaces; `None` when nothing is left.
fn summary_line(text: &str) -> Option<String> {
    let line: String = text
        .trim()
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(SUMMARY_LIMIT)
        .collect();
    let line = line.trim().to_owned();
    (!line.is_empty()).then_some(line)
}

/// A problem with one file: its path, the line when known, and what is
/// wrong.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Problem {
    pub path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
    pub message: String,
}

/// A project file.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ProjectFile {
    pub id: String,
    pub remote: String,
    #[serde(default = "default_branch")]
    pub branch: String,
    #[serde(default)]
    pub context: Option<String>,
    #[serde(default)]
    pub organization: Option<String>,
    /// What the project brings: names of references, recipes, or files.
    #[serde(default)]
    pub assets: Vec<String>,
}

fn default_branch() -> String {
    "main".to_owned()
}

impl ProjectFile {
    /// The context or organization the project belongs to; Igris scopes
    /// its tasks, memory, and policies by it.
    pub fn owner(&self) -> &str {
        self.organization
            .as_deref()
            .or(self.context.as_deref())
            .unwrap_or_default()
    }
}

/// What reading one file gave: nothing (not a typed file), an entry, or a
/// problem.
#[derive(Debug, PartialEq, Eq)]
pub enum Read {
    Untyped,
    Typed(Entry),
    Invalid(Problem),
}

/// Reads a typed file: `.toml` with top-level `type`, or `.md` with front
/// matter. `path` is relative to the workspace root.
pub fn read(path: &str, text: &str) -> Read {
    if let Some(line) = unresolved_merge(text) {
        return Read::Invalid(Problem {
            path: path.to_owned(),
            line: Some(line),
            message: "unresolved merge: keep what you want and remove the <<<<<<<, =======, and >>>>>>> lines".to_owned(),
        });
    }
    let invalid = |line: Option<usize>, message: String| {
        Read::Invalid(Problem {
            path: path.to_owned(),
            line,
            message,
        })
    };
    let fields: BTreeMap<String, toml::Value> = if path.ends_with(".toml") {
        match toml::from_str::<toml::Table>(text) {
            Ok(table) if !table.contains_key("type") => return Read::Untyped,
            Ok(table) => table.into_iter().collect(),
            Err(error) => {
                if !text
                    .lines()
                    .any(|line| line.trim_start().starts_with("type"))
                {
                    return Read::Untyped;
                }
                let line = error
                    .span()
                    .map(|span| text[..span.start.min(text.len())].lines().count().max(1));
                return invalid(line, format!("not valid TOML: {}", error.message()));
            }
        }
    } else if path.ends_with(".md") {
        match front_matter(text) {
            Some(Ok(fields)) if fields.contains_key("type") => fields,
            Some(Ok(_)) | None => return Read::Untyped,
            Some(Err((line, message))) => return invalid(Some(line), message),
        }
    } else {
        return Read::Untyped;
    };
    let text_of = |key: &str| {
        fields
            .get(key)
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
    };
    let Some(type_name) = text_of("type") else {
        return invalid(Some(1), "`type` must be a string".to_owned());
    };
    let Some(file_type) = FileType::parse(&type_name) else {
        return invalid(None, format!("unknown type `{type_name}`"));
    };
    if file_type == FileType::Skill {
        return invalid(
            None,
            format!(
                "a skill is a folder holding a {}; its settings go in a {} beside it",
                skill::SKILL_FILE,
                skill::SKILL_SETTINGS
            ),
        );
    }
    let schema = match fields.get("schema") {
        Some(toml::Value::Integer(schema)) => *schema,
        Some(toml::Value::String(schema)) => schema.parse().unwrap_or(-1),
        _ => {
            return invalid(
                None,
                format!("a {type_name} file needs `schema = {SCHEMA}`"),
            );
        }
    };
    if schema != i64::from(SCHEMA) {
        return invalid(
            None,
            format!("schema {schema} is not one this Igris reads (it reads {SCHEMA})"),
        );
    }
    let id = if file_type.has_id() {
        match text_of("id").or_else(|| {
            (file_type == FileType::Kit)
                .then(|| text_of("name"))
                .flatten()
        }) {
            Some(id) if is_plain_name(&id) => Some(id),
            Some(id) => return invalid(None, format!("id `{id}` must be a plain name")),
            None => return invalid(None, format!("a {type_name} file needs an `id`")),
        }
    } else {
        None
    };
    let scope = if file_type.scoped() {
        match text_of("scope").as_deref().map(Scope::parse) {
            None => Some(Scope::All),
            Some(Ok(scope)) => Some(scope),
            Some(Err(message)) => return invalid(None, message),
        }
    } else {
        None
    };
    if let Err(message) = check_fields(file_type, &fields, text) {
        return invalid(None, message);
    }
    let about = matches!(file_type, FileType::Document | FileType::Idea);
    let title = about
        .then(|| {
            text_of("title").or_else(|| {
                body(text)
                    .lines()
                    .find_map(|line| line.strip_prefix("# "))
                    .map(str::to_owned)
            })
        })
        .flatten()
        .and_then(|title| summary_line(&title));
    let description = about
        .then(|| text_of("description"))
        .flatten()
        .and_then(|description| summary_line(&description));
    let status = (file_type == FileType::Idea)
        .then(|| text_of("status"))
        .flatten();
    Read::Typed(Entry {
        file_type,
        id,
        scope,
        path: path.to_owned(),
        title,
        description,
        status,
    })
}

/// Reads a skill: `path` is its `SKILL.md`, relative to the workspace root,
/// `text` its content, and `settings` the `skill.toml` beside it, if any.
/// The skill's id is its name; its path is the `SKILL.md`'s.
pub fn read_skill(path: &str, text: &str, settings: Option<&str>) -> Read {
    let invalid = |line: Option<usize>, message: String| {
        Read::Invalid(Problem {
            path: path.to_owned(),
            line,
            message,
        })
    };
    let header = match skill::header(text) {
        Ok(header) => header,
        Err((line, message)) => return invalid(line, message),
    };
    if !skill::valid_name(&header.name) {
        return invalid(
            None,
            format!(
                "skill name `{}` must be lowercase letters, digits, and -, at most {} characters",
                header.name,
                skill::MAX_NAME
            ),
        );
    }
    let folder = path.rsplit('/').nth(1).unwrap_or_default();
    if header.name != folder {
        return invalid(
            None,
            format!(
                "skill name `{}` must equal its folder name `{folder}`",
                header.name
            ),
        );
    }
    let mut scope = Scope::All;
    if let Some(settings) = settings {
        let table = match toml::from_str::<toml::Table>(settings) {
            Ok(table) => table,
            Err(error) => {
                return invalid(
                    None,
                    format!(
                        "{}: not valid TOML: {}",
                        skill::SKILL_SETTINGS,
                        error.message()
                    ),
                );
            }
        };
        if table.get("type").and_then(toml::Value::as_str) != Some("skill")
            || table.get("schema").and_then(toml::Value::as_integer) != Some(i64::from(SCHEMA))
        {
            return invalid(
                None,
                format!(
                    "{} needs `type = \"skill\"` and `schema = {SCHEMA}`",
                    skill::SKILL_SETTINGS
                ),
            );
        }
        if let Err(message) = skill::command(&table, &header.name) {
            return invalid(None, message);
        }
        match table
            .get("scope")
            .map(|value| value.as_str().map(Scope::parse))
        {
            None => {}
            Some(Some(Ok(parsed))) => scope = parsed,
            Some(Some(Err(message))) => {
                return invalid(None, format!("{}: {message}", skill::SKILL_SETTINGS));
            }
            Some(None) => {
                return invalid(
                    None,
                    format!("{}: `scope` must be a string", skill::SKILL_SETTINGS),
                );
            }
        }
    }
    Read::Typed(Entry {
        file_type: FileType::Skill,
        id: Some(header.name),
        scope: Some(scope),
        path: path.to_owned(),
        title: None,
        description: None,
        status: None,
    })
}

/// The folder of a skill entry: its path without `/SKILL.md`.
pub fn skill_folder(entry: &Entry) -> &str {
    entry
        .path
        .strip_suffix(skill::SKILL_FILE)
        .map(|folder| folder.trim_end_matches('/'))
        .unwrap_or(&entry.path)
}

/// What each type requires beyond its header.
fn check_fields(
    file_type: FileType,
    fields: &BTreeMap<String, toml::Value>,
    text: &str,
) -> Result<(), String> {
    let text_of = |key: &str| fields.get(key).and_then(toml::Value::as_str);
    let required = |key: &str| {
        text_of(key)
            .filter(|value| !value.trim().is_empty())
            .map(|_| ())
            .ok_or_else(|| format!("a {} file needs `{key}`", file_type.name()))
    };
    match file_type {
        FileType::Kit => crate::domain::kit::validate(text)
            .map(|_| ())
            .map_err(|problems| problems.join("; ")),
        FileType::Workspace => {
            required("owner")?;
            match text_of("kind") {
                Some("personal" | "organization") => Ok(()),
                _ => Err("`kind` must be personal or organization".to_owned()),
            }
        }
        FileType::Profile => required("name"),
        FileType::Context => match text_of("kind") {
            None | Some("employer" | "client" | "personal" | "community" | "other") => Ok(()),
            Some(kind) => Err(format!(
                "context kind `{kind}`: use employer, client, personal, community, or other"
            )),
        },
        FileType::Project => {
            let project: ProjectFile =
                toml::from_str(text).map_err(|error| format!("project: {}", error.message()))?;
            required("remote")?;
            match (&project.context, &project.organization) {
                (None, None) => Err("a project names its `context` or `organization`".to_owned()),
                (Some(context), _) if !is_plain_name(context) => {
                    Err(format!("context `{context}` must be a plain id"))
                }
                (_, Some(organization)) if !is_plain_name(organization) => {
                    Err(format!("organization `{organization}` must be a plain id"))
                }
                _ => Ok(()),
            }
        }
        FileType::Reference => {
            required("kind")?;
            required("location")?;
            if text_of("location").is_some_and(crate::domain::session::looks_like_secret) {
                return Err("a reference holds a location, never a secret value".to_owned());
            }
            Ok(())
        }
        FileType::Recipe => match (fields.get("command"), text_of("kit")) {
            (Some(toml::Value::Array(command)), _) if !command.is_empty() => Ok(()),
            (_, Some(_)) => Ok(()),
            _ => Err("a recipe names a `command` (a list) or a `kit`".to_owned()),
        },
        FileType::Share => required("audience"),
        FileType::Idea => match text_of("status") {
            Some(status) if IDEA_STATUSES.contains(&status) => Ok(()),
            Some(status) => Err(format!(
                "idea status `{status}`: use {}",
                IDEA_STATUSES.join(", ")
            )),
            None => Err("an idea file needs `status`".to_owned()),
        },
        FileType::Mcp => crate::domain::mcp::validate(text).map(|_| ()),
        FileType::Server => crate::domain::server::validate(text).map(|_| ()),
        FileType::Model => crate::domain::task_model::parse(text).map(|_| ()),
        FileType::Node => {
            let id = text_of("id").unwrap_or_default();
            if !crate::domain::peer::is_plain_name(id) {
                return Err(format!(
                    "node id `{id}`: use letters, digits, `-`, `_`, or `.`"
                ));
            }
            match text_of("fingerprint") {
                Some(fingerprint) if crate::domain::peer::is_fingerprint(fingerprint) => Ok(()),
                _ => Err(
                    "a node file needs `fingerprint`: sha256: and 64 lowercase hex digits"
                        .to_owned(),
                ),
            }
        }
        FileType::Secret => {
            match text_of("kind") {
                None | Some("value") => {
                    let env = text_of("env")
                        .filter(|value| !value.trim().is_empty())
                        .ok_or_else(|| "a secret file needs `env`".to_owned())?;
                    if !valid_env_name(env) {
                        return Err("`env` must be a valid environment variable name".to_owned());
                    }
                    if reserved_env(env) {
                        return Err(format!(
                            "`env = \"{env}\"`: Igris, the system, or a program loader relies on this variable; choose another name"
                        ));
                    }
                }
                Some("ssh-key") => {
                    if fields.contains_key("env") {
                        return Err(
                            "an ssh-key secret is never a variable: remove `env`; `igris ssh` uses it"
                                .to_owned(),
                        );
                    }
                }
                Some(other) => {
                    return Err(format!(
                        "kind `{other}`: a secret is a `value` (the default) or an `ssh-key`"
                    ));
                }
            }
            for key in ["value", "secret", "token", "password", "key"] {
                if fields.contains_key(key) {
                    return Err(format!(
                        "a secret file holds no value; remove `{key}` and keep only where it lives"
                    ));
                }
            }
            for (key, value) in fields {
                if let Some(text) = value.as_str()
                    && crate::domain::session::looks_like_secret(text)
                {
                    return Err(format!(
                        "field `{key}` looks like a secret value; a secret file describes a secret, it never holds one"
                    ));
                }
            }
            Ok(())
        }
        _ => Ok(()),
    }
}

/// A variable that Igris sets itself, or that changes which program runs,
/// what it loads, or where its network goes: never a secret's variable.
pub fn reserved_env(name: &str) -> bool {
    let upper = name.to_ascii_uppercase();
    upper.starts_with("IGRIS_")
        || upper.starts_with("LD_")
        || upper.starts_with("DYLD_")
        || upper.ends_with("_PROXY")
        || matches!(
            upper.as_str(),
            "PATH"
                | "PATHEXT"
                | "HOME"
                | "USERPROFILE"
                | "SHELL"
                | "COMSPEC"
                | "SYSTEMROOT"
                | "TEMP"
                | "TMP"
                | "TMPDIR"
                | "NODE_OPTIONS"
                | "PYTHONPATH"
                | "PYTHONSTARTUP"
                | "PERL5OPT"
                | "RUBYOPT"
                | "BASH_ENV"
                | "ENV"
                | "GIT_SSH_COMMAND"
        )
}

pub fn valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !(first.is_ascii_alphabetic() || first == '_') {
        return false;
    }
    if name.len() > 64 {
        return false;
    }
    chars.all(|character| character.is_ascii_alphanumeric() || character == '_')
}

/// The line of the first conflict marker when `text` holds both ends of a
/// merge left for a person to resolve.
fn unresolved_merge(text: &str) -> Option<usize> {
    let start = text.lines().position(|line| line.starts_with("<<<<<<< "))?;
    text.lines()
        .skip(start)
        .any(|line| line.starts_with(">>>>>>> "))
        .then_some(start + 1)
}

/// The text of a Markdown file without its front matter.
pub fn body(text: &str) -> &str {
    let Some(rest) = text.strip_prefix("---") else {
        return text;
    };
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        offset += line.len();
        if offset > line.len() && line.trim_end() == "---" {
            return &rest[offset..];
        }
    }
    text
}

/// The front matter of a Markdown file: `---` lines around `key: value`
/// pairs. `None` without front matter; an error with its line otherwise.
#[allow(clippy::type_complexity)]
fn front_matter(text: &str) -> Option<Result<BTreeMap<String, toml::Value>, (usize, String)>> {
    let mut lines = text.lines();
    if lines.next()?.trim_end() != "---" {
        return None;
    }
    let mut fields = BTreeMap::new();
    for (index, line) in lines.enumerate() {
        let number = index + 2;
        let line = line.trim_end();
        if line == "---" {
            return Some(Ok(fields));
        }
        if line.trim().is_empty() || line.trim_start().starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(':') else {
            return Some(Err((
                number,
                format!("front matter line `{line}` is not `key: value`"),
            )));
        };
        let value = value.trim().trim_matches('"');
        let value = value
            .parse::<i64>()
            .map(toml::Value::Integer)
            .unwrap_or_else(|_| toml::Value::String(value.to_owned()));
        fields.insert(key.trim().to_owned(), value);
    }
    Some(Err((1, "front matter is not closed by `---`".to_owned())))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(path: &str, text: &str) -> Entry {
        match read(path, text) {
            Read::Typed(entry) => entry,
            other => panic!("{path}: {other:?}"),
        }
    }

    fn problem(path: &str, text: &str) -> Problem {
        match read(path, text) {
            Read::Invalid(problem) => problem,
            other => panic!("{path} was accepted: {other:?}"),
        }
    }

    #[test]
    fn toml_and_markdown_files_declare_their_type() {
        let project = typed(
            "contexts/gurren/projects/app.toml",
            "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"https://x/app.git\"\ncontext = \"gurren\"\n",
        );
        assert_eq!(project.file_type, FileType::Project);
        assert_eq!(project.id.as_deref(), Some("app"));
        let rules = typed(
            "contexts/gurren/AGENTS.md",
            "---\ntype: rules\nschema: 1\nscope: context:gurren\n---\n# Rules\n",
        );
        assert_eq!(rules.scope, Some(Scope::Context("gurren".to_owned())));
        let note = typed("me/notes/x.md", "---\ntype: document\nschema: 1\n---\nbody");
        assert_eq!(note.scope, Some(Scope::All));
        let idea = typed(
            "contexts/gurren/ideas/kit.md",
            "---\ntype: idea\nschema: 1\nid: kit\nstatus: review\nscope: context:gurren\n---\n# A kit\n",
        );
        assert_eq!(idea.file_type, FileType::Idea);
        assert_eq!(idea.scope, Some(Scope::Context("gurren".to_owned())));
        let wrong = problem(
            "ideas/x.md",
            "---\ntype: idea\nschema: 1\nid: x\nstatus: someday\n---\n",
        );
        assert!(wrong.message.contains("status"), "{wrong:?}");
        assert_eq!(body("---\ntype: rules\n---\n# Rules\n"), "# Rules\n");
        assert_eq!(body("# Plain\n---\n"), "# Plain\n---\n");
        assert_eq!(read("README.md", "# Hello"), Read::Untyped);
        assert_eq!(read("data.toml", "a = 1"), Read::Untyped);
        assert_eq!(read("photo.png", ""), Read::Untyped);
    }

    #[test]
    fn the_catalog_knows_what_a_document_or_an_idea_is_about() {
        let decision = typed(
            "contexts/p/decisions/0001.md",
            "---\ntype: document\nschema: 1\ndescription: Why the system is built this way\n---\n\n# 0001 — Principles\n\nBody.\n",
        );
        assert_eq!(decision.title.as_deref(), Some("0001 — Principles"));
        assert_eq!(
            decision.description.as_deref(),
            Some("Why the system is built this way")
        );
        assert_eq!(decision.status, None);
        let titled = typed(
            "me/notes/x.md",
            "---\ntype: document\nschema: 1\ntitle: \"From the header\"\n---\n# From the body\n",
        );
        assert_eq!(titled.title.as_deref(), Some("From the header"));
        let idea = typed(
            "ideas/kit.md",
            "---\ntype: idea\nschema: 1\nid: kit\nstatus: ripe\n---\n# A kit for Calendary\n",
        );
        assert_eq!(idea.title.as_deref(), Some("A kit for Calendary"));
        assert_eq!(idea.status.as_deref(), Some("ripe"));
        // Other files carry none: their content is always on the machine.
        let rules = typed(
            "me/AGENTS.md",
            "---\ntype: rules\nschema: 1\n---\n# My rules\n",
        );
        assert_eq!(
            (rules.title, rules.description, rules.status),
            (None, None, None)
        );
        // A title is one bounded line.
        let long = format!(
            "---\ntype: document\nschema: 1\n---\n# {}\n",
            "x".repeat(400)
        );
        assert_eq!(
            typed("me/long.md", &long).title.map(|t| t.chars().count()),
            Some(160)
        );
    }

    #[test]
    fn invalid_files_are_problems_with_a_reason() {
        let unknown = problem("x.toml", "type = \"thing\"\nschema = 1\n");
        assert!(unknown.message.contains("unknown type"), "{unknown:?}");
        let schema = problem("x.toml", "type = \"profile\"\nschema = 9\nname = \"A\"\n");
        assert!(schema.message.contains("schema 9"), "{schema:?}");
        let broken = problem("x.toml", "type = \"profile\"\nschema = 1\nname = \n");
        assert_eq!(broken.line, Some(3), "{broken:?}");
        let orphan = problem(
            "p.toml",
            "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"r\"\n",
        );
        assert!(orphan.message.contains("context"), "{orphan:?}");
        let secret = problem(
            "r.toml",
            "type = \"reference\"\nschema = 1\nid = \"k\"\nkind = \"env\"\nlocation = \"sk-proj-abcdefghijklmnopqrstu\"\n",
        );
        assert!(secret.message.contains("secret"), "{secret:?}");
        let scope = problem("a.md", "---\ntype: rules\nschema: 1\nscope: team:x\n---\n");
        assert!(scope.message.contains("scope"), "{scope:?}");
        let open = problem("a.md", "---\ntype: rules\nschema: 1\n");
        assert!(open.message.contains("not closed"), "{open:?}");
        let id = problem("c.toml", "type = \"context\"\nschema = 1\nid = \"../x\"\n");
        assert!(id.message.contains("plain"), "{id:?}");
        let kit = problem(
            "kits/k/kit.toml",
            "type = \"kit\"\nschema = 1\nname = \"k\"\nversion = \"1\"\n[runtime]\nkind = \"none\"\n",
        );
        assert!(kit.message.contains("MAJOR.MINOR.PATCH"), "{kit:?}");
        assert!(kit.message.contains("function"), "{kit:?}");
    }

    #[test]
    fn a_project_belongs_to_its_organization_or_context() {
        let project: ProjectFile = toml::from_str(
            "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"r\"\ncontext = \"gurren\"\n",
        )
        .expect("project");
        assert_eq!(project.owner(), "gurren");
        assert_eq!(project.branch, "main");
    }

    #[test]
    fn an_ssh_key_secret_has_a_kind_and_no_variable() {
        let key = typed(
            "secrets/mail.toml",
            "type = \"secret\"\nschema = 1\nid = \"mail\"\nkind = \"ssh-key\"\n",
        );
        assert_eq!(key.file_type, FileType::Secret, "an ssh-key needs no `env`");
        for (text, expected) in [
            ("kind = \"ssh-key\"\nenv = \"KEY\"\n", "never a variable"),
            ("kind = \"password\"\nenv = \"KEY\"\n", "ssh-key"),
            ("", "needs `env`"),
        ] {
            let found = problem(
                "secrets/mail.toml",
                &format!("type = \"secret\"\nschema = 1\nid = \"mail\"\n{text}"),
            );
            assert!(found.message.contains(expected), "{text}: {found:?}");
        }
    }

    #[test]
    fn a_server_file_is_checked_like_any_typed_file() {
        let found = problem(
            "servers/mail.toml",
            "type = \"server\"\nschema = 1\nid = \"mail\"\nhost = \"-oProxyCommand=x\"\nuser = \"u\"\nkey = \"k\"\n",
        );
        assert!(found.message.contains("host"), "{found:?}");
        assert_eq!(FileType::parse("server"), Some(FileType::Server));
        assert_eq!(FileType::Server.name(), "server");
    }

    #[test]
    fn an_mcp_file_declares_one_server_without_secret_values() {
        let stdio = typed(
            "mcp/github.toml",
            "type = \"mcp\"\nschema = 1\nid = \"github\"\ncommand = [\"npx\", \"-y\", \"server-github\"]\nsecrets = [\"acme.github\"]\nenv = { LOG_LEVEL = \"info\" }\nscope = \"context:acme\"\n",
        );
        assert_eq!(stdio.file_type, FileType::Mcp);
        assert_eq!(stdio.id.as_deref(), Some("github"));
        assert_eq!(stdio.scope, Some(Scope::Context("acme".to_owned())));
        let remote = typed(
            "mcp/docs.toml",
            "type = \"mcp\"\nschema = 1\nid = \"docs\"\nurl = \"https://mcp.example.com/mcp\"\n",
        );
        assert_eq!(remote.scope, Some(Scope::All));
        for (text, expected) in [
            ("id = \"x\"\n", "command"),
            (
                "id = \"x\"\ncommand = [\"a\"]\nurl = \"https://x\"\n",
                "not both",
            ),
            ("id = \"x\"\ncommand = []\n", "command"),
            ("id = \"x\"\nurl = \"ftp://x\"\n", "http"),
            (
                "id = \"x\"\nurl = \"https://x\"\nsecrets = [\"t\"]\n",
                "{secret:ID}",
            ),
            (
                "id = \"x\"\ncommand = [\"a\"]\nenv = { PATH = \"/x\" }\n",
                "PATH",
            ),
            (
                "id = \"x\"\ncommand = [\"a\"]\nenv = { \"1X\" = \"v\" }\n",
                "variable",
            ),
            (
                "id = \"x\"\ncommand = [\"a\"]\nsecrets = [\"../t\"]\n",
                "secret",
            ),
            ("id = \"igris\"\ncommand = [\"a\"]\n", "Igris's own"),
        ] {
            let found = problem("m.toml", &format!("type = \"mcp\"\nschema = 1\n{text}"));
            assert!(found.message.contains(expected), "{text}: {found:?}");
        }
        let leaked = problem(
            "m.toml",
            "type = \"mcp\"\nschema = 1\nid = \"x\"\ncommand = [\"a\"]\nenv = { TOKEN = \"ghp_abcdefghijklmnopqrstuvwxyz0123456789\" }\n",
        );
        assert!(leaked.message.contains("secret"), "{leaked:?}");
        assert!(!leaked.message.contains("ghp_"), "{leaked:?}");
    }

    #[test]
    fn a_model_file_is_a_typed_profile_whose_values_are_checked() {
        let model = typed(
            "models/kimi.toml",
            "type = \"model\"\nschema = 1\nid = \"kimi\"\n[harnesses]\nopencode = \"moonshotai/kimi-k2\"\n",
        );
        assert_eq!(model.file_type, FileType::Model);
        assert_eq!(model.id.as_deref(), Some("kimi"));
        let found = problem(
            "models/bad.toml",
            "type = \"model\"\nschema = 1\nid = \"bad\"\n[harnesses]\ncodex = \"--yolo\"\n",
        );
        assert!(found.message.contains("codex"), "{found:?}");
    }

    #[test]
    fn a_node_file_lists_one_machine_by_its_key() {
        let fingerprint = format!("sha256:{}", "0f".repeat(32));
        let node = typed(
            "nodes/laptop.toml",
            &format!(
                "type = \"node\"\nschema = 1\nid = \"laptop\"\nfingerprint = \"{fingerprint}\"\nname = \"Work laptop\"\n"
            ),
        );
        assert_eq!(node.file_type, FileType::Node);
        assert_eq!(node.id.as_deref(), Some("laptop"));
        for (text, expected) in [
            ("id = \"laptop\"\n".to_owned(), "fingerprint"),
            (
                "id = \"laptop\"\nfingerprint = \"sha256:abc\"\n".to_owned(),
                "fingerprint",
            ),
            (
                format!("id = \"../x\"\nfingerprint = \"{fingerprint}\"\n"),
                "id",
            ),
        ] {
            let found = problem("n.toml", &format!("type = \"node\"\nschema = 1\n{text}"));
            assert!(found.message.contains(expected), "{text}: {found:?}");
        }
    }

    #[test]
    fn a_secret_file_is_typed_and_never_holds_a_value() {
        let secret = typed(
            "secrets/coolify.toml",
            "type = \"secret\"\nschema = 1\nid = \"acme.coolify\"\nscope = \"organization:acme\"\nenv = \"COOLIFY_TOKEN\"\ndescription = \"Coolify API token for Acme's deployments\"\n",
        );
        assert_eq!(secret.file_type, FileType::Secret);
        assert_eq!(secret.id.as_deref(), Some("acme.coolify"));
        assert_eq!(secret.scope, Some(Scope::Organization("acme".to_owned())));

        let missing = problem(
            "s.toml",
            "type = \"secret\"\nschema = 1\nid = \"acme.token\"\n",
        );
        assert!(missing.message.contains("env"), "{missing:?}");

        let bad = problem(
            "s.toml",
            "type = \"secret\"\nschema = 1\nid = \"acme.token\"\nenv = \"1BAD-NAME\"\n",
        );
        assert!(bad.message.contains("env"), "{bad:?}");

        let value = problem(
            "s.toml",
            "type = \"secret\"\nschema = 1\nid = \"acme.token\"\nenv = \"TOKEN\"\nvalue = \"x\"\n",
        );
        assert!(value.message.contains("value"), "{value:?}");
        assert!(!value.message.contains("\"x\""), "{value:?}");

        let leaked = problem(
            "s.toml",
            "type = \"secret\"\nschema = 1\nid = \"acme.token\"\nenv = \"TOKEN\"\ndescription = \"use ghp_abcdefghijklmnopqrstuvwxyz0123456789\"\n",
        );
        assert!(leaked.message.contains("secret"), "{leaked:?}");
        assert!(
            !leaked
                .message
                .contains("ghp_abcdefghijklmnopqrstuvwxyz0123456789"),
            "message leaked the secret: {leaked:?}"
        );
    }
}
