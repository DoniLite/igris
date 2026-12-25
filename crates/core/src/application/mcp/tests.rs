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
