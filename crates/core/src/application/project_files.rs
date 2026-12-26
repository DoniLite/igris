//! A project's own Igris files (spec 0008 §8, W6): `.igris/` in the
//! repository, read from the checkout so it follows the developer's branch.
//! It carries rules (`AGENTS.md`), deny and ask policies, documents, and
//! references for everyone who can read the repository, and may name an
//! organization node. It grants nothing and runs nothing; a node is
//! contacted only after the person accepts it, and the answer is kept per
//! node in machine state.

use crate::application::workspace::is_secret_like;
use crate::domain::path::normalize;
use crate::domain::peer::is_plain_name;
use crate::domain::policy::{Policy, PolicyRules};
use crate::domain::session::looks_like_secret;
use crate::domain::space::{FileType, Problem, Read, SCHEMA};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Files of `.igris/` Igris looks at; a repository carrying more is cut.
const FILE_LIMIT: usize = 500;

/// Bytes read from one file.
const READ_LIMIT: u64 = 64 * 1024;

/// The folder in a repository.
pub const DIR: &str = ".igris";

/// The organization node a project names.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Node {
    pub id: String,
    pub address: String,
    #[serde(default)]
    pub fingerprint: Option<String>,
}

/// `.igris/project.toml`, as read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectFiles {
    pub id: String,
    pub organization: Option<String>,
    pub node: Option<Node>,
    /// Shares the project asks its organization for.
    pub shares: Vec<String>,
}

/// What `init` writes.
#[derive(Debug, Clone, Default)]
pub struct Init {
    pub id: String,
    pub organization: Option<String>,
    pub node: Option<Node>,
    /// Also the skeleton for content carried in the repository.
    pub share: bool,
}

/// The person's answer about a node, kept in machine state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Consent {
    Accepted,
    Refused,
    /// Never asked: ask once before any contact.
    Unknown,
    /// Accepted with another address or fingerprint: ask again; never
    /// contacted meanwhile.
    Changed,
}

/// Reads `.igris/project.toml`, or `None` when the checkout has none.
pub fn read(checkout: &Path) -> Result<Option<ProjectFiles>, String> {
    if !real(checkout) {
        return Ok(None);
    }
    let path = checkout.join(DIR).join("project.toml");
    let Some(text) = read_file(&path) else {
        return Ok(None);
    };
    parse_project(&text)
        .map(Some)
        .map_err(|message| format!("{DIR}/project.toml: {message}"))
}

fn parse_project(text: &str) -> Result<ProjectFiles, String> {
    let table: toml::Table = toml::from_str(text).map_err(|error| error.message().to_owned())?;
    let text_of = |key: &str| table.get(key).and_then(toml::Value::as_str);
    if text_of("type") != Some("project") {
        return Err("needs `type = \"project\"`".to_owned());
    }
    if table.get("schema").and_then(toml::Value::as_integer) != Some(i64::from(SCHEMA)) {
        return Err(format!("needs `schema = {SCHEMA}`"));
    }
    let id = text_of("id").ok_or("needs an `id`")?.to_owned();
    if !is_plain_name(&id) {
        return Err(format!("id `{id}` must be a plain name"));
    }
    let organization = text_of("organization").map(str::to_owned);
    if let Some(organization) = &organization
        && !is_plain_name(organization)
    {
        return Err(format!("organization `{organization}` must be a plain id"));
    }
    let node = match table.get("organization_node") {
        None => None,
        Some(value) => {
            let node: Node = value.clone().try_into().map_err(|error: toml::de::Error| {
                format!("[organization_node]: {}", error.message())
            })?;
            check_node(&node)?;
            Some(node)
        }
    };
    let shares = match table
        .get("context")
        .and_then(|context| context.get("shares"))
    {
        None => Vec::new(),
        Some(toml::Value::Array(shares)) => shares
            .iter()
            .map(|share| match share.as_str() {
                Some(share) if is_plain_name(share) => Ok(share.to_owned()),
                _ => Err("[context] shares must be plain names".to_owned()),
            })
            .collect::<Result<_, _>>()?,
        Some(_) => return Err("[context] shares must be a list".to_owned()),
    };
    Ok(ProjectFiles {
        id,
        organization,
        node,
        shares,
    })
}

fn check_node(node: &Node) -> Result<(), String> {
    if !is_plain_name(&node.id) {
        return Err(format!("node id `{}` must be a plain name", node.id));
    }
    let port = node
        .address
        .rsplit_once(':')
        .and_then(|(host, port)| (!host.is_empty()).then_some(port));
    if !port.is_some_and(|port| port.parse::<u16>().is_ok()) {
        return Err(format!("node address `{}` must be HOST:PORT", node.address));
    }
    if let Some(fingerprint) = &node.fingerprint {
        let hex = fingerprint.strip_prefix("sha256:").unwrap_or_default();
        if hex.len() != 64 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("node fingerprint must be `sha256:` and 64 hex digits".to_owned());
        }
    }
    Ok(())
}

/// Writes `.igris/project.toml` and, with `share`, the skeleton of content
/// carried in the repository; an existing file is never overwritten.
/// Returns the files written, relative to the checkout.
pub fn init(checkout: &Path, init: &Init) -> Result<Vec<String>, String> {
    if !is_plain_name(&init.id) {
        return Err(format!("id `{}` must be a plain name", init.id));
    }
    if fs::symlink_metadata(checkout.join(DIR)).is_ok() && !real(checkout) {
        return Err(format!(
            "{DIR} is a link or a file: Igris writes only in a real {DIR} folder"
        ));
    }
    if let Some(node) = &init.node {
        check_node(node)?;
    }
    let mut project = format!(
        "type = \"project\"\nschema = {SCHEMA}\n{}",
        line("id", &init.id)
    );
    if let Some(organization) = &init.organization {
        if !is_plain_name(organization) {
            return Err(format!("organization `{organization}` must be a plain id"));
        }
        project.push_str(&line("organization", organization));
    }
    if let Some(node) = &init.node {
        project.push_str("\n[organization_node]\n");
        project.push_str(&line("id", &node.id));
        project.push_str(&line("address", &node.address));
        if let Some(fingerprint) = &node.fingerprint {
            project.push_str(&line("fingerprint", fingerprint));
        }
    }
    let mut files = vec![("project.toml", project)];
    if init.share {
        files.push((
            "AGENTS.md",
            format!("# Rules for agents working on {}\n\nWrite here what any agent working on this project should know and follow. Igris shows it with the project's own instruction files, first and verbatim.\n", init.id),
        ));
        files.push((
            "documents/README.md",
            "# Documents\n\nArchitecture notes, a glossary, how to contribute: each Markdown file here reaches the context package of everyone working on this project with Igris, listed with its title.\n".to_owned(),
        ));
        files.push((
            "policies/project.toml",
            "# Deny and ask rules for this project; paths are relative to the repository root.\nschema_version = 1\n\n[paths]\ndeny = []\n\n[commands]\nask = []\ndeny = []\n".to_owned(),
        ));
    }
    let mut written = Vec::new();
    for (name, text) in files {
        let path = checkout.join(DIR).join(name);
        if fs::symlink_metadata(&path).is_ok() {
            continue;
        }
        fs::create_dir_all(path.parent().unwrap_or(checkout))
            .map_err(|error| format!("cannot create {}: {error}", path.display()))?;
        fs::write(&path, text)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
        written.push(format!("{DIR}/{name}"));
    }
    Ok(written)
}

/// Every problem in `.igris/`, with its file: an invalid project file,
/// policy, or reference, a secret, a link (never followed).
pub fn check(checkout: &Path) -> Result<Vec<Problem>, String> {
    let mut problems = Vec::new();
    let problem = |path: &str, message: String| Problem {
        path: path.to_owned(),
        line: None,
        message,
    };
    if fs::symlink_metadata(checkout.join(DIR)).is_ok() && !real(checkout) {
        problems.push(problem(
            DIR,
            "a link or a file: Igris does not follow it, so nothing in it is used".to_owned(),
        ));
        return Ok(problems);
    }
    for (path, file) in files(checkout) {
        let Ok(metadata) = fs::symlink_metadata(&file) else {
            continue;
        };
        if !metadata.is_file() {
            problems.push(problem(
                &path,
                "a link: Igris does not follow it".to_owned(),
            ));
            continue;
        }
        let name = path.rsplit('/').next().unwrap_or_default();
        if is_secret_like(name) {
            problems.push(problem(
                &path,
                "a secret-like file: it does not belong in a repository's .igris/".to_owned(),
            ));
            continue;
        }
        let text = read_file(&file).unwrap_or_default();
        if looks_like_secret(&text) {
            problems.push(problem(&path, "it looks like it holds a secret".to_owned()));
            continue;
        }
        let relative = &path[DIR.len() + 1..];
        let result = if relative == "project.toml" {
            parse_project(&text).map(|_| ())
        } else if relative.starts_with("policies/") && relative.ends_with(".toml") {
            policy(checkout, &text).map(|_| ())
        } else if relative.starts_with("references/") && relative.ends_with(".toml") {
            match crate::domain::space::read(&path, &text) {
                Read::Typed(entry) if entry.file_type == FileType::Reference => Ok(()),
                Read::Invalid(invalid) => Err(invalid.message),
                _ => Err("a reference file needs `type = \"reference\"`".to_owned()),
            }
        } else {
            Ok(())
        };
        if let Err(message) = result {
            problems.push(problem(&path, message));
        }
    }
    Ok(problems)
}

/// The project's deny and ask policies, every path pattern anchored at the
/// checkout. An invalid file is left out (`check` reports it) so the
/// others still apply.
pub fn policies(checkout: &Path) -> Result<Vec<Policy>, String> {
    Ok(policy_rules(checkout, checkout)
        .rules
        .iter()
        .filter_map(|rules| Policy::compile(rules).ok())
        .collect())
}

/// The policies a project carries, for harnesses that translate rules
/// into their own configuration.
#[derive(Debug, Default)]
pub struct ProjectRules {
    /// The valid ones, their path patterns anchored at the root asked for.
    pub rules: Vec<PolicyRules>,
    /// The files not applied, and why.
    pub skipped: Vec<String>,
}

/// The policies of the project in `checkout`, their path patterns
/// anchored at `root` (the checkout, or a task's worktree of it).
pub fn policy_rules(checkout: &Path, root: &Path) -> ProjectRules {
    let mut found = ProjectRules::default();
    for (path, file) in files(checkout) {
        if !(path.starts_with(&format!("{DIR}/policies/")) && path.ends_with(".toml")) {
            continue;
        }
        let Some(text) = regular(&file).then(|| read_file(&file)).flatten() else {
            found.skipped.push(format!(
                "`{path}` not applied: not a regular file, too large, or unreadable"
            ));
            continue;
        };
        match anchored(root, &text).and_then(|rules| Policy::compile(&rules).map(|_| rules)) {
            Ok(rules) => found.rules.push(rules),
            Err(error) => found.skipped.push(format!("`{path}` not applied: {error}")),
        }
    }
    found
}

/// A policy an organization's share carries (spec 0029 O3), for the
/// project in `checkout`: a workspace `policy` file, whose path patterns
/// are relative to the repository, as a project's own policies are.
pub fn shared_policy(checkout: &Path, text: &str) -> Result<Policy, String> {
    let mut table: toml::Table =
        toml::from_str(text).map_err(|error| error.message().to_owned())?;
    for key in ["type", "schema", "scope"] {
        table.remove(key);
    }
    table
        .entry("schema_version")
        .or_insert(toml::Value::Integer(i64::from(
            crate::domain::policy::SCHEMA_VERSION,
        )));
    let text = toml::to_string(&table).map_err(|error| error.to_string())?;
    policy(checkout, &text)
}

fn policy(checkout: &Path, text: &str) -> Result<Policy, String> {
    Policy::compile(&anchored(checkout, text)?)
}

fn anchored(root: &Path, text: &str) -> Result<PolicyRules, String> {
    let mut rules: PolicyRules =
        toml::from_str(text).map_err(|error| error.message().to_owned())?;
    let root = globset::escape(&normalize(&root.display().to_string()));
    for pattern in &mut rules.paths.deny {
        let clean = pattern.replace('\\', "/");
        if clean.starts_with('/') || clean.as_bytes().get(1) == Some(&b':') {
            return Err(format!(
                "`{pattern}` is an absolute path: a project's policy covers only its repository, so write it relative to the root"
            ));
        }
        if clean.split('/').any(|part| part == "..") {
            return Err(format!(
                "`{pattern}` leaves the repository: a project's policy covers only its repository"
            ));
        }
        // `**/x` too stays inside the repository.
        *pattern = format!("{root}/{}", clean.trim_start_matches("./"));
    }
    Ok(rules)
}

/// What the project carries for the context package: documents with their
/// title, references, and policies, one line each.
pub fn listed(checkout: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    for (path, file) in files(checkout) {
        if !regular(&file) {
            continue;
        }
        let relative = &path[DIR.len() + 1..];
        if relative.starts_with("documents/") && relative.ends_with(".md") {
            let text = read_file(&file).unwrap_or_default();
            if looks_like_secret(&text) {
                continue;
            }
            let title = crate::domain::space::body(&text)
                .lines()
                .find_map(|line| line.strip_prefix("# "))
                .map(|title| format!(": {}", title.trim()))
                .unwrap_or_default();
            lines.push(format!("- `{path}`{title}"));
        } else if relative.starts_with("references/") && relative.ends_with(".toml") {
            let text = read_file(&file).unwrap_or_default();
            if let Ok(table) = toml::from_str::<toml::Table>(&text)
                && let (Some(kind), Some(location)) = (
                    table.get("kind").and_then(toml::Value::as_str),
                    table.get("location").and_then(toml::Value::as_str),
                )
                && !looks_like_secret(location)
            {
                lines.push(format!("- reference `{path}`: {kind} at {location}"));
            }
        } else if relative.starts_with("policies/") && relative.ends_with(".toml") {
            lines.push(format!(
                "- policy `{path}` (Igris applies it to this project)"
            ));
        }
    }
    lines
}

/// The rules file of the project, when it is a regular file.
pub fn rules_path(checkout: &Path) -> Option<String> {
    let path = format!("{DIR}/AGENTS.md");
    (real(checkout) && regular(&checkout.join(&path))).then_some(path)
}

/// The machine's answers about organization nodes, beside the registry.
pub fn nodes_path(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("nodes.toml")
}

/// The person's answer about `node`, from the machine's `nodes` file.
pub fn consent(nodes: &Path, node: &Node) -> Result<Consent, String> {
    let known = load_nodes(nodes)?;
    Ok(match known.nodes.iter().find(|known| known.id == node.id) {
        None => Consent::Unknown,
        Some(known) if known.decision == "refused" => Consent::Refused,
        Some(known)
            if known.address == node.address
                && (node.fingerprint.is_none() || known.fingerprint == node.fingerprint) =>
        {
            Consent::Accepted
        }
        Some(_) => Consent::Changed,
    })
}

/// The fingerprint pinned for `node` when the person accepted it.
pub fn pinned(nodes: &Path, node: &Node) -> Option<String> {
    if consent(nodes, node).ok()? != Consent::Accepted {
        return None;
    }
    load_nodes(nodes)
        .ok()?
        .nodes
        .into_iter()
        .find(|known| known.id == node.id)
        .and_then(|known| known.fingerprint)
}

/// Keeps the person's answer about `node` in the machine's `nodes` file.
pub fn remember(nodes: &Path, node: &Node, accepted: bool) -> Result<(), String> {
    check_node(node)?;
    let mut known = load_nodes(nodes)?;
    known.nodes.retain(|known| known.id != node.id);
    known.nodes.push(Known {
        id: node.id.clone(),
        address: node.address.clone(),
        fingerprint: node.fingerprint.clone(),
        decision: if accepted { "accepted" } else { "refused" }.to_owned(),
    });
    let text = toml::to_string(&known).map_err(|error| error.to_string())?;
    if let Some(parent) = nodes.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    fs::write(
        nodes,
        format!("# Organization nodes this machine was asked about; Igris contacts only accepted ones.\n{text}"),
    )
    .map_err(|error| format!("cannot write {}: {error}", nodes.display()))
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Nodes {
    #[serde(default)]
    nodes: Vec<Known>,
}

#[derive(Debug, Serialize, Deserialize)]
struct Known {
    id: String,
    address: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fingerprint: Option<String>,
    decision: String,
}

fn load_nodes(nodes: &Path) -> Result<Nodes, String> {
    match fs::read_to_string(nodes) {
        Ok(text) => toml::from_str(&text).map_err(|error| format!("{}: {error}", nodes.display())),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Nodes::default()),
        Err(error) => Err(format!("cannot read {}: {error}", nodes.display())),
    }
}

/// The files of `.igris/`, at most `FILE_LIMIT`, as (`/` path relative to
/// the checkout, file), without entering links.
fn files(checkout: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    if !real(checkout) {
        return found;
    }
    let mut stack = vec![(DIR.to_owned(), checkout.join(DIR))];
    while let Some((relative, dir)) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        let mut entries: Vec<_> = entries.flatten().collect();
        entries.sort_by_key(|entry| entry.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = format!("{relative}/{name}");
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => stack.push((path, entry.path())),
                Ok(_) if found.len() < FILE_LIMIT => found.push((path, entry.path())),
                _ => {}
            }
        }
    }
    found.sort();
    found
}

/// Whether the checkout's `.igris` is a real folder, not a link.
fn real(checkout: &Path) -> bool {
    fs::symlink_metadata(checkout.join(DIR)).is_ok_and(|metadata| metadata.is_dir())
}

fn regular(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|metadata| metadata.is_file())
}

/// The start of a file, at most `READ_LIMIT` bytes, not through a link.
fn read_file(path: &Path) -> Option<String> {
    if !regular(path) {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(path)
        .ok()?
        .take(READ_LIMIT)
        .read_to_end(&mut bytes)
        .ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

fn line(key: &str, value: &str) -> String {
    format!("{key} = {}\n", toml::Value::String(value.to_owned()))
}

/// Whether Igris may contact `node`: only once the person accepted it as
/// it is now.
pub fn may_contact(nodes: &Path, node: &Node) -> bool {
    matches!(consent(nodes, node), Ok(Consent::Accepted))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::policy::{Action, Decision};
    use std::fs;

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp(name: &str) -> TempDir {
        let dir =
            std::env::temp_dir().join(format!("igris-project-files-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        TempDir(dir)
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        fs::write(path, text).expect("write");
    }

    fn node() -> Node {
        Node {
            id: "acme-hq".to_owned(),
            address: "igris.acme.example:7443".to_owned(),
            fingerprint: Some(format!("sha256:{}", "ab".repeat(32))),
        }
    }

    #[test]
    fn init_writes_a_skeleton_that_checks_and_never_overwrites() {
        let dir = temp("init");
        let request = Init {
            id: "billing-api".to_owned(),
            organization: Some("acme".to_owned()),
            node: Some(node()),
            share: true,
        };
        let written = init(&dir.0, &request).expect("init");
        for path in [
            ".igris/project.toml",
            ".igris/AGENTS.md",
            ".igris/documents/README.md",
            ".igris/policies/project.toml",
        ] {
            assert!(
                written.iter().any(|file| file == path),
                "{path}: {written:?}"
            );
        }
        assert_eq!(check(&dir.0).expect("check"), Vec::new());
        let read = read(&dir.0).expect("read").expect("present");
        assert_eq!(read.id, "billing-api");
        assert_eq!(read.organization.as_deref(), Some("acme"));
        assert_eq!(read.node, Some(node()));

        put(&dir.0.join(".igris/AGENTS.md"), "# Ours\n");
        let again = init(&dir.0, &request).expect("again");
        assert!(again.is_empty(), "{again:?}");
        assert_eq!(
            fs::read_to_string(dir.0.join(".igris/AGENTS.md")).expect("kept"),
            "# Ours\n"
        );
    }

    #[test]
    fn check_reports_each_problem_with_its_file() {
        let dir = temp("check");
        assert_eq!(read(&dir.0).expect("absent"), None);
        put(
            &dir.0.join(".igris/project.toml"),
            "type = \"project\"\nschema = 1\nid = \"../x\"\n",
        );
        put(
            &dir.0.join(".igris/documents/ops.md"),
            "# Ops\n\ntoken: ghp_abcdefghijklmnopqrstuvwxyz0123456789\n",
        );
        put(
            &dir.0.join(".igris/policies/bad.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"[\"]\n",
        );
        put(
            &dir.0.join(".igris/references/data.toml"),
            "type = \"reference\"\nschema = 1\nid = \"data\"\n",
        );
        let problems = check(&dir.0).expect("check");
        for path in [
            ".igris/project.toml",
            ".igris/documents/ops.md",
            ".igris/policies/bad.toml",
            ".igris/references/data.toml",
        ] {
            assert!(
                problems.iter().any(|problem| problem.path == path),
                "{path}: {problems:#?}"
            );
        }
    }

    #[test]
    fn project_policies_are_anchored_at_the_checkout() {
        let dir = temp("policy");
        put(
            &dir.0.join(".igris/policies/data.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"data/prod/**\", \"**/*.sqlite\"]\n[commands]\nask = [\"terraform apply*\"]\n",
        );
        let policies = policies(&dir.0).expect("policies");
        assert_eq!(policies.len(), 1);
        let root = dir.0.display().to_string();
        let decide = |action| Decision::strictest(policies.iter().map(|p| p.evaluate(action)));
        let inside = format!("{root}/data/prod/a.csv");
        assert!(matches!(decide(Action::Read(&inside)), Decision::Deny(_)));
        assert_eq!(
            decide(Action::Read("C:/elsewhere/data/prod/a.csv")),
            Decision::NoObjection
        );
        assert_eq!(
            decide(Action::Read("C:/elsewhere/cache.sqlite")),
            Decision::NoObjection,
            "a project's policy reached another project's files"
        );
        let nested = format!("{root}/sub/cache.sqlite");
        assert!(matches!(decide(Action::Read(&nested)), Decision::Deny(_)));
        assert!(matches!(
            decide(Action::Command("terraform apply -auto-approve")),
            Decision::Ask(_)
        ));
    }

    #[test]
    fn project_policy_rules_come_anchored_for_harnesses_that_translate_them() {
        let dir = temp("policy-rules");
        put(
            &dir.0.join(".igris/policies/data.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"./data/prod/**\", \"**/*.sqlite\"]\n[commands]\nask = [\"terraform apply*\"]\n",
        );
        put(
            &dir.0.join(".igris/policies/broken.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"/etc/**\"]\n",
        );
        put(
            &dir.0.join(".igris/policies/escape.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"src/../../other/**\"]\n",
        );
        let worktree = dir.0.join("tasks/t-1/worktree");
        let found = policy_rules(&dir.0, &worktree);
        let rules = &found.rules;
        assert_eq!(rules.len(), 1, "only the valid file applies");
        assert_eq!(found.skipped.len(), 2, "{:?}", found.skipped);
        assert!(
            found
                .skipped
                .iter()
                .any(|skip| skip.contains("escape.toml"))
                && found
                    .skipped
                    .iter()
                    .any(|skip| skip.contains("broken.toml")),
            "{:?}",
            found.skipped
        );
        let root = normalize(&worktree.display().to_string());
        assert_eq!(
            rules[0].paths.deny,
            [
                format!("{root}/data/prod/**"),
                format!("{root}/**/*.sqlite")
            ]
        );
        assert_eq!(rules[0].commands.ask, ["terraform apply*"]);
    }

    #[test]
    fn a_broken_or_absolute_policy_is_reported_and_the_others_still_apply() {
        let dir = temp("policy-broken");
        put(
            &dir.0.join(".igris/policies/a.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"secret/**\"]\n",
        );
        put(
            &dir.0.join(".igris/policies/b.toml"),
            "schema_version = [\n",
        );
        put(
            &dir.0.join(".igris/policies/c.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"C:/Users/me/**\"]\n",
        );
        let policies = policies(&dir.0).expect("policies");
        assert_eq!(policies.len(), 1, "only the valid file applies");
        let problems = check(&dir.0).expect("check");
        for path in [".igris/policies/b.toml", ".igris/policies/c.toml"] {
            assert!(
                problems.iter().any(|problem| problem.path == path),
                "{path}: {problems:#?}"
            );
        }
    }

    #[test]
    fn a_linked_igris_folder_is_never_read() {
        let dir = temp("linked");
        let outside = temp("linked-outside");
        put(&outside.0.join("AGENTS.md"), "Outside rules.");
        put(
            &outside.0.join("policies/p.toml"),
            "schema_version = 1\n[commands]\ndeny = [\"rm*\"]\n",
        );
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside.0, dir.0.join(DIR)).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&outside.0, dir.0.join(DIR)).is_ok();
        if !linked {
            return; // this machine does not allow links
        }
        assert_eq!(rules_path(&dir.0), None);
        assert!(policies(&dir.0).expect("policies").is_empty());
        assert!(listed(&dir.0).is_empty());
        assert!(
            check(&dir.0)
                .expect("check")
                .iter()
                .any(|problem| problem.path == DIR && problem.message.contains("link"))
        );
        assert!(init(&dir.0, &Init::default()).is_err());
        assert!(!outside.0.join("project.toml").exists());
    }

    #[test]
    fn a_node_is_asked_once_and_a_changed_node_asked_again() {
        let dir = temp("consent");
        let nodes = dir.0.join("nodes.toml");
        assert_eq!(consent(&nodes, &node()).expect("unknown"), Consent::Unknown);
        assert!(!may_contact(&nodes, &node()));
        remember(&nodes, &node(), false).expect("refuse");
        assert_eq!(consent(&nodes, &node()).expect("refused"), Consent::Refused);
        assert!(!may_contact(&nodes, &node()));
        remember(&nodes, &node(), true).expect("accept");
        assert!(may_contact(&nodes, &node()));
        let mut moved = node();
        moved.fingerprint = Some(format!("sha256:{}", "cd".repeat(32)));
        assert_eq!(consent(&nodes, &moved).expect("changed"), Consent::Changed);
        assert!(!may_contact(&nodes, &moved));
        // A project file without a fingerprint uses the one pinned here.
        let unpinned = Node {
            fingerprint: None,
            ..node()
        };
        assert!(may_contact(&nodes, &unpinned));
        assert_eq!(pinned(&nodes, &unpinned), node().fingerprint);
    }
}
