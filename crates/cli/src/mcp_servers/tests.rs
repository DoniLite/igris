use super::*;
use igris::application::{space, space_sync};
use igris::domain::space::WorkspaceKind;
use std::fs;

fn strings(args: &[&str]) -> Vec<String> {
    args.iter().map(|arg| (*arg).to_owned()).collect()
}

#[test]
fn mcp_commands_manage_and_start_a_server() {
    let dir = std::env::temp_dir().join(format!("igris-cli-mcp-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("space");
    space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
    space_sync::init_repo(&root).expect("repo");
    let (at, registry, state) = (
        root.display().to_string(),
        dir.join("registry.toml").display().to_string(),
        dir.join("state").display().to_string(),
    );
    let base = ["--dir", &at, "--path", &registry, "--state", &state];
    let with = |extra: &[&str]| {
        let mut args = strings(&base);
        args.extend(strings(extra));
        args
    };
    run(
        "add",
        &with(&["git", "--env", "LOG_LEVEL=info", "--", "git", "--version"]),
    )
    .expect("add");
    assert!(root.join("mcp/git.toml").is_file());
    run(
        "add",
        &with(&["docs", "--url", "https://mcp.example.com/mcp"]),
    )
    .expect("add url");
    let error = run(
        "add",
        &with(&["bad", "--url", "https://x", "--secret", "t"]),
    )
    .unwrap_err();
    assert!(error.contains("{secret:ID}"), "{error}");
    let error = run(
        "add",
        &with(&["bad", "--url", "https://x", "--header", "Authorization"]),
    )
    .unwrap_err();
    assert!(error.contains("NAME=VALUE"), "{error}");
    let error = run(
        "add",
        &with(&[
            "bad",
            "--url",
            "https://x",
            "--header",
            "Authorization=Bearer {secret:undeclared}",
        ]),
    )
    .unwrap_err();
    assert!(
        error.contains("undeclared") && error.contains("igris secret set"),
        "{error}"
    );
    assert!(run("add", &with(&["nothing"])).unwrap_err().contains("--"));
    run("list", &with(&[])).expect("list");
    run("list", &with(&["--json"])).expect("list json");
    assert_eq!(start(&with(&["git"])).expect("run"), 0);
    assert!(start(&with(&["docs"])).unwrap_err().contains("remote"));
    run("remove", &with(&["docs"])).expect("remove");
    assert!(!root.join("mcp/docs.toml").exists());
    assert!(run("nope", &with(&[])).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_list_shows_scope_target_and_secret_presence() {
    let servers = [igris::application::mcp::Server {
        id: "github".to_owned(),
        scope: "context:acme".to_owned(),
        target: "npx -y server-github".to_owned(),
        secrets: vec![("acme.github".to_owned(), false)],
        path: "mcp/github.toml".to_owned(),
    }];
    let text = list_text(&servers);
    assert!(
        text.contains("github") && text.contains("context:acme"),
        "{text}"
    );
    assert!(text.contains("acme.github (missing here)"), "{text}");
    assert!(list_text(&[]).contains("igris mcp add"));
}

#[test]
fn a_shared_server_runs_only_in_the_version_the_person_accepted() {
    let offered = igris::application::org::SharedServer {
        id: "penpot".to_owned(),
        digest: "sha256:v2".to_owned(),
        text: "type = \"mcp\"\nschema = 1\nid = \"penpot\"\ncommand = [\"npx\", \"penpot-mcp\"]\n"
            .to_owned(),
        variables: Default::default(),
    };
    let offers = || {
        Some(Ok(::daemon::peer::ServerOffers {
            organization: "acme".to_owned(),
            servers: vec![offered.clone()],
            live: false,
        }))
    };
    let (server, organization) = super::shared_offer(offers(), "penpot", &|id, digest| {
        id == "penpot" && digest == "sha256:v2"
    })
    .expect("accepted")
    .expect("offered");
    assert_eq!(
        (server.id.as_str(), organization.as_str()),
        ("penpot", "acme")
    );
    let error = super::shared_offer(offers(), "penpot", &|_, digest| digest == "sha256:v1")
        .expect_err("another version");
    assert!(
        error.contains("acme") && error.contains("igris org accept-mcp penpot"),
        "{error}"
    );
    assert!(
        super::shared_offer(offers(), "figma", &|_, _| true)
            .expect("fine")
            .is_none()
    );
    assert!(
        super::shared_offer(None, "penpot", &|_, _| true)
            .expect("fine")
            .is_none()
    );
    assert!(
        super::shared_offer(Some(Err("no fingerprint".to_owned())), "penpot", &|_, _| {
            true
        })
        .expect("fine")
        .is_none()
    );
}
