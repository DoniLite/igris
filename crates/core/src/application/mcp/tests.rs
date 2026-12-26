use super::*;
use crate::application::secrets::{self, Description, Keystore, StoreError};
use crate::application::{space, space_sync};
use crate::domain::space::WorkspaceKind;
use std::cell::RefCell;
use std::fs;
use std::path::PathBuf;

struct Machine {
    dir: PathBuf,
    root: PathBuf,
    state: PathBuf,
    os: Memory,
}

#[derive(Default)]
struct Memory(RefCell<BTreeMap<String, String>>);

impl Keystore for Memory {
    fn set(&self, id: &str, value: &str) -> Result<(), StoreError> {
        self.0.borrow_mut().insert(id.to_owned(), value.to_owned());
        Ok(())
    }
    fn get(&self, id: &str) -> Result<Option<String>, StoreError> {
        Ok(self.0.borrow().get(id).cloned())
    }
    fn remove(&self, id: &str) -> Result<(), StoreError> {
        self.0.borrow_mut().remove(id);
        Ok(())
    }
}

impl Drop for Machine {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

fn machine(name: &str) -> Machine {
    let dir = std::env::temp_dir().join(format!("igris-mcp-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("space");
    space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
    fs::create_dir_all(root.join("contexts/work/projects")).expect("work");
    fs::write(
        root.join("contexts/work/context.toml"),
        "type = \"context\"\nschema = 1\nid = \"work\"\nkind = \"employer\"\n",
    )
    .expect("work");
    for (id, context) in [("app", "personal"), ("job", "work")] {
        fs::write(
            root.join(format!("contexts/{context}/projects/{id}.toml")),
            format!("type = \"project\"\nschema = 1\nid = \"{id}\"\nremote = \"r\"\ncontext = \"{context}\"\n"),
        )
        .expect("project");
    }
    space_sync::init_repo(&root).expect("repo");
    space::check(&root).expect("check");
    let state = dir.join("state");
    Machine {
        dir,
        root,
        state,
        os: Memory::default(),
    }
}

fn secret(m: &Machine, id: &str, scope: Option<&str>, env: &str, value: &str) {
    secrets::set(
        &m.root,
        &m.state,
        &m.os,
        &Description {
            id: id.to_owned(),
            scope: scope.map(str::to_owned),
            env: Some(env.to_owned()),
            description: None,
            kind: None,
        },
        value,
        "m",
    )
    .expect("secret");
}

fn server(id: &str, secrets: &[&str], scope: Option<&str>) -> McpFile {
    McpFile {
        id: id.to_owned(),
        command: Some(vec!["npx".to_owned(), "-y".to_owned(), "server".to_owned()]),
        url: None,
        secrets: secrets.iter().map(|s| (*s).to_owned()).collect(),
        env: [("LOG_LEVEL".to_owned(), "info".to_owned())].into(),
        scope: scope.map(str::to_owned),
        headers: BTreeMap::new(),
    }
}

fn project(id: &str, context: &str) -> crate::domain::registry::Project {
    crate::domain::registry::Project {
        id: id.to_owned(),
        organization: context.to_owned(),
        remote: "r".to_owned(),
        revision: "main".to_owned(),
        path: format!("C:/code/{id}"),
        active: true,
    }
}

#[test]
fn servers_are_added_listed_and_removed() {
    let m = machine("cycle");
    secret(&m, "me.github", None, "GITHUB_TOKEN", "gh-v4lue-xyz");
    let path = add(&m.root, &server("github", &["me.github"], None), "m").expect("add");
    assert_eq!(path, "mcp/github.toml");
    let text = fs::read_to_string(m.root.join(&path)).expect("file");
    assert!(!text.contains("gh-v4lue-xyz"), "{text}");
    let listed = list(&m.root, &m.state, &m.os).expect("list");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, "github");
    assert_eq!(listed[0].scope, "all");
    assert_eq!(listed[0].secrets, vec![("me.github".to_owned(), true)]);
    assert!(
        add(&m.root, &server("github", &[], None), "m").is_err(),
        "duplicate"
    );
    remove(&m.root, "github", "m").expect("remove");
    assert!(!m.root.join(&path).exists());
    assert!(list(&m.root, &m.state, &m.os).expect("list").is_empty());
}

#[test]
fn a_server_names_declared_secrets_and_a_known_scope() {
    let m = machine("refused");
    let error = add(&m.root, &server("a", &["nope"], None), "m").unwrap_err();
    assert!(
        error.contains("nope") && error.contains("igris secret set"),
        "{error}"
    );
    let error = add(&m.root, &server("b", &[], Some("context:gone")), "m").unwrap_err();
    assert!(error.contains("context:gone"), "{error}");
    assert!(!m.root.join("mcp").exists());
}

#[test]
fn launch_gives_only_the_listed_secrets_of_the_project_s_scope() {
    let m = machine("launch");
    secret(&m, "me.github", None, "GITHUB_TOKEN", "gh-v4lue-xyz");
    secret(
        &m,
        "personal.key",
        Some("context:personal"),
        "PERSONAL_KEY",
        "p3rs0nal-v4lue",
    );
    secret(
        &m,
        "work.key",
        Some("context:work"),
        "WORK_KEY",
        "w0rk-v4lue-abc",
    );
    add(
        &m.root,
        &server(
            "tools",
            &["me.github", "personal.key"],
            Some("context:personal"),
        ),
        "m",
    )
    .expect("add");
    let os = &m.os;
    let launched = launch(
        &m.root,
        &m.state,
        os,
        "tools",
        Some(&project("app", "personal")),
    )
    .expect("launch");
    assert_eq!(launched.program, "npx");
    assert_eq!(launched.args, ["-y", "server"]);
    let env: BTreeMap<_, _> = launched.env.iter().cloned().collect();
    assert_eq!(
        env.get("GITHUB_TOKEN").map(String::as_str),
        Some("gh-v4lue-xyz")
    );
    assert_eq!(
        env.get("PERSONAL_KEY").map(String::as_str),
        Some("p3rs0nal-v4lue")
    );
    assert_eq!(env.get("LOG_LEVEL").map(String::as_str), Some("info"));
    assert!(!env.contains_key("WORK_KEY"));
    assert!(
        !format!("{launched:?}").contains("v4lue"),
        "Debug hides values"
    );

    let error = launch(
        &m.root,
        &m.state,
        os,
        "tools",
        Some(&project("job", "work")),
    )
    .unwrap_err();
    assert!(error.contains("context:personal"), "{error}");
    let error = launch(&m.root, &m.state, os, "tools", None).unwrap_err();
    assert!(error.contains("context:personal"), "{error}");
}

#[test]
fn a_missing_or_foreign_secret_stops_the_launch() {
    let m = machine("missing");
    secret(
        &m,
        "work.key",
        Some("context:work"),
        "WORK_KEY",
        "w0rk-v4lue-abc",
    );
    secret(&m, "me.github", None, "GITHUB_TOKEN", "gh-v4lue-xyz");
    add(
        &m.root,
        &server("mixed", &["me.github", "work.key"], None),
        "m",
    )
    .expect("add");
    let os = &m.os;
    let error = launch(
        &m.root,
        &m.state,
        os,
        "mixed",
        Some(&project("app", "personal")),
    )
    .unwrap_err();
    assert!(
        error.contains("work.key") && error.contains("igris secret set work.key"),
        "{error}"
    );
    assert!(!error.contains("w0rk-v4lue"), "{error}");
    // Outside any project, only `all` secrets are given.
    add(&m.root, &server("plain", &["me.github"], None), "m").expect("add");
    let launched = launch(&m.root, &m.state, os, "plain", None).expect("outside");
    assert!(launched.env.iter().any(|(name, _)| name == "GITHUB_TOKEN"));
    assert!(
        launch(&m.root, &m.state, os, "nope", None)
            .unwrap_err()
            .contains("nope")
    );
}

#[test]
fn a_server_id_cannot_leave_the_mcp_folder() {
    let m = machine("traversal");
    for id in ["../../victim", "a/b", "..", ".hidden", "C:x"] {
        let error = add(&m.root, &server(id, &[], None), "m").unwrap_err();
        assert!(error.contains("plain"), "{id}: {error}");
    }
    assert!(!m.dir.join("victim.toml").exists());
    assert!(!m.root.join("mcp").exists(), "nothing written");
}

#[test]
fn a_secret_value_written_in_the_command_stops_the_launch() {
    let m = machine("inargs");
    secret(&m, "me.deploy", None, "DEPLOY", "abc123");
    let mut file = server("deploy", &["me.deploy"], None);
    file.command = Some(vec!["server".to_owned(), "--token=abc123".to_owned()]);
    add(&m.root, &file, "m").expect("add");
    let error = launch(&m.root, &m.state, &m.os, "deploy", None).unwrap_err();
    assert!(error.contains("me.deploy"), "{error}");
    assert!(
        !error.contains("abc123"),
        "the value is not repeated: {error}"
    );
}

#[test]
fn a_url_is_one_plain_address() {
    let m = machine("url");
    for url in [
        "https://example.test/\"\n  command: \"evil",
        "https://example.test/a b",
        "https://example.test/\u{7}",
        "https://exa'mple.test/",
    ] {
        let mut file = server("remote", &[], None);
        file.command = None;
        file.url = Some(url.to_owned());
        file.env.clear();
        let error = add(&m.root, &file, "m").unwrap_err();
        assert!(error.contains("url"), "{url:?}: {error}");
    }
}

fn relayed(id: &str, scope: Option<&str>) -> McpFile {
    McpFile {
        id: id.to_owned(),
        command: None,
        url: Some(format!(
            "https://{id}.example.com/mcp?team={{secret:team.id}}"
        )),
        secrets: Vec::new(),
        env: BTreeMap::new(),
        scope: scope.map(str::to_owned),
        headers: [(
            "Authorization".to_owned(),
            "Bearer {secret:coolify.token}".to_owned(),
        )]
        .into(),
    }
}

#[test]
fn a_remote_server_with_secrets_is_relayed_with_their_values() {
    let m = machine("relay");
    secret(
        &m,
        "coolify.token",
        Some("context:work"),
        "COOLIFY_TOKEN",
        "c00l-v4lue/xyz",
    );
    secret(&m, "team.id", None, "TEAM_ID", "ops team");
    let path = add(&m.root, &relayed("coolify", Some("context:work")), "m").expect("add");
    let text = fs::read_to_string(m.root.join(&path)).expect("file");
    assert!(
        text.contains("{secret:coolify.token}") && !text.contains("v4lue"),
        "{text}"
    );
    let listed = list(&m.root, &m.state, &m.os).expect("list");
    assert_eq!(
        listed[0].secrets,
        vec![
            ("team.id".to_owned(), true),
            ("coolify.token".to_owned(), true)
        ]
    );
    let Start::Relay(relay) = start(
        &m.root,
        &m.state,
        &m.os,
        "coolify",
        Some(&project("job", "work")),
    )
    .expect("start") else {
        panic!("a relay");
    };
    assert_eq!(relay.url, "https://coolify.example.com/mcp?team=ops%20team");
    assert_eq!(
        relay.headers,
        vec![(
            "Authorization".to_owned(),
            "Bearer c00l-v4lue/xyz".to_owned()
        )]
    );
    assert_eq!(relay.secrets, ["team.id", "coolify.token"]);
    assert!(
        !format!("{relay:?}").contains("v4lue") && !format!("{relay:?}").contains("ops%20team"),
        "Debug hides values: {relay:?}"
    );
    let error = start(
        &m.root,
        &m.state,
        &m.os,
        "coolify",
        Some(&project("app", "personal")),
    )
    .unwrap_err();
    assert!(error.contains("context:work"), "{error}");
}

#[test]
fn a_relayed_server_without_its_secret_here_is_not_started() {
    let m = machine("relay-missing");
    secret(&m, "team.id", None, "TEAM_ID", "ops-team");
    let error = add(&m.root, &relayed("coolify", None), "m").unwrap_err();
    assert!(
        error.contains("coolify.token") && error.contains("igris secret set"),
        "a named secret is declared first: {error}"
    );
    secret(
        &m,
        "coolify.token",
        Some("context:work"),
        "COOLIFY_TOKEN",
        "c00l-v4lue",
    );
    add(&m.root, &relayed("coolify", None), "m").expect("add");
    let error = start(
        &m.root,
        &m.state,
        &m.os,
        "coolify",
        Some(&project("app", "personal")),
    )
    .unwrap_err();
    assert!(
        error.contains("coolify.token") && error.contains("igris secret set coolify.token"),
        "{error}"
    );
    assert!(matches!(
        start(
            &m.root,
            &m.state,
            &m.os,
            "coolify",
            Some(&project("job", "work"))
        ),
        Ok(Start::Relay(_))
    ));
}

#[test]
fn a_plain_remote_server_or_a_command_starts_as_before() {
    let m = machine("start");
    let mut plain = server("direct", &[], None);
    plain.command = None;
    plain.env = BTreeMap::new();
    plain.url = Some("https://direct.example.com/mcp".to_owned());
    add(&m.root, &plain, "m").expect("add");
    let error = start(&m.root, &m.state, &m.os, "direct", None).unwrap_err();
    assert!(error.contains("the harness connects"), "{error}");
    add(&m.root, &server("local", &[], None), "m").expect("add");
    assert!(matches!(
        start(&m.root, &m.state, &m.os, "local", None),
        Ok(Start::Command(launch)) if launch.program == "npx"
    ));
}

fn shared(id: &str, command: &str, secrets: &[&str]) -> crate::application::org::SharedServer {
    let listed: Vec<String> = secrets.iter().map(|s| format!("\"{s}\"")).collect();
    let text = format!(
        "type = \"mcp\"\nschema = 1\nid = \"{id}\"\ncommand = [\"{command}\", \"--stdio\"]\nsecrets = [{}]\n",
        listed.join(", ")
    );
    let variables: BTreeMap<String, String> = secrets
        .iter()
        .map(|s| ((*s).to_owned(), format!("{}_TOKEN", s.to_uppercase())))
        .collect();
    crate::application::org::SharedServer {
        id: id.to_owned(),
        digest: crate::application::org::server_digest(&text, &variables),
        text,
        variables,
    }
}

fn acme_project(m: &Machine) -> crate::domain::registry::Project {
    fs::create_dir_all(m.root.join("organizations")).expect("organizations");
    fs::write(
        m.root.join("organizations/acme.toml"),
        "type = \"organization\"\nschema = 1\nid = \"acme\"\n",
    )
    .expect("acme");
    fs::write(
        m.root.join("contexts/work/projects/billing.toml"),
        "type = \"project\"\nschema = 1\nid = \"billing\"\nremote = \"r\"\norganization = \"acme\"\n",
    )
    .expect("billing");
    space::check(&m.root).expect("check");
    project("billing", "acme")
}

#[test]
fn a_shared_server_runs_with_the_contributor_s_organization_secrets_only() {
    let m = machine("shared-run");
    let billing = acme_project(&m);
    secret(
        &m,
        "penpot",
        Some("organization:acme"),
        "MY_PENPOT",
        "tok-1",
    );
    secret(&m, "personal", None, "PERSONAL", "mine-2");
    let Start::Command(launch) = start_shared(
        &m.root,
        &m.state,
        &m.os,
        &shared("penpot", "npx", &["penpot"]),
        "acme",
        &billing,
    )
    .expect("start") else {
        panic!("a command server");
    };
    assert_eq!(launch.program, "npx");
    assert_eq!(launch.args, ["--stdio"]);
    assert_eq!(
        launch.env,
        [("PENPOT_TOKEN".to_owned(), "tok-1".to_owned())],
        "the organization's variable, the contributor's value"
    );
    let error = start_shared(
        &m.root,
        &m.state,
        &m.os,
        &shared("leaky", "npx", &["personal"]),
        "acme",
        &billing,
    )
    .expect_err("a secret scoped all");
    assert!(
        error.contains("leaky") && error.contains("personal") && error.contains("all"),
        "{error}"
    );
    let error = start_shared(
        &m.root,
        &m.state,
        &m.os,
        &shared("other", "npx", &["figma"]),
        "acme",
        &billing,
    )
    .expect_err("not declared here");
    assert!(error.contains("igris secret set figma"), "{error}");
    let error = start_shared(
        &m.root,
        &m.state,
        &m.os,
        &shared("local", "./run.sh", &[]),
        "acme",
        &billing,
    )
    .expect_err("a relative program");
    assert!(error.contains("./run.sh"), "{error}");
    let error = start_shared(
        &m.root,
        &m.state,
        &m.os,
        &shared("written", "tok-1-cli", &["penpot"]),
        "acme",
        &billing,
    )
    .expect_err("the value in the command");
    assert!(error.contains("written in its command"), "{error}");
}

#[test]
fn accepting_a_shared_server_shows_what_runs_and_the_secrets_to_set() {
    let m = machine("shared-lines");
    acme_project(&m);
    secret(
        &m,
        "penpot",
        Some("organization:acme"),
        "MY_PENPOT",
        "tok-1",
    );
    secret(&m, "personal", None, "PERSONAL", "mine-2");
    secret(&m, "beta", Some("context:work"), "BETA", "beta-3");
    let held = held_for(&m.root, &m.state, &m.os, "acme").expect("held");
    assert_eq!(held, ["penpot"], "only secrets scoped to the organization");
    let server = shared("penpot", "npx", &["penpot", "figma"]);
    let lines = shared_lines(&server, "acme", &held).expect("lines");
    let text = lines.join("\n");
    assert!(text.contains("runs: npx --stdio"), "{text}");
    assert!(text.contains(&server.digest), "{text}");
    assert!(text.contains("penpot as $PENPOT_TOKEN: set here"), "{text}");
    assert!(
        text.contains("figma as $FIGMA_TOKEN: igris secret set figma --env FIGMA_TOKEN --scope organization:acme"),
        "{text}"
    );
    let remote = crate::application::org::SharedServer {
        id: "docs".to_owned(),
        digest: "sha256:1".to_owned(),
        text: "type = \"mcp\"\nschema = 1\nid = \"docs\"\nurl = \"https://docs.example/mcp\"\n[headers]\nAuthorization = \"Bearer {secret:docs}\"\n".to_owned(),
        variables: BTreeMap::new(),
    };
    let text = shared_lines(&remote, "acme", &[])
        .expect("remote")
        .join("\n");
    assert!(
        text.contains("connects to: https://docs.example/mcp"),
        "{text}"
    );
    assert!(
        text.contains("igris secret set docs --scope organization:acme"),
        "{text}"
    );
    let broken = crate::application::org::SharedServer {
        id: "x".to_owned(),
        digest: "sha256:2".to_owned(),
        text: "type = \"mcp\"\n".to_owned(),
        variables: BTreeMap::new(),
    };
    assert!(shared_lines(&broken, "acme", &[]).is_err());
}
