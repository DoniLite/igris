use super::*;
use igris::application::{space, space_sync};
use igris::domain::space::WorkspaceKind;
use std::fs;

struct Fixture {
    dir: PathBuf,
    root: PathBuf,
    home: PathBuf,
    args: Vec<String>,
}

impl Fixture {
    /// A workspace, and a home where Codex and OpenCode were set up.
    fn new(name: &str) -> Fixture {
        let dir =
            std::env::temp_dir().join(format!("igris-reconcile-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        space_sync::init_repo(&root).expect("repo");
        let registry = dir.join("registry.toml");
        fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
                root.display()
            ),
        )
        .expect("registry");
        let home = dir.join("home");
        fs::create_dir_all(home.join(".codex")).expect("codex");
        fs::create_dir_all(home.join(".config/opencode")).expect("opencode");
        let args: Vec<String> = [
            "--path",
            &registry.display().to_string(),
            "--state",
            &dir.join("state").display().to_string(),
            "--home",
            &home.display().to_string(),
            "--exe",
            "C:/bin/igris.exe",
        ]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
        let mut setup_args = args.clone();
        setup_args
            .extend(["--harness", "codex", "--harness", "opencode", "--apply"].map(str::to_owned));
        crate::setup::run(&setup_args).expect("setup");
        Fixture {
            dir,
            root,
            home,
            args,
        }
    }

    fn server(&self, id: &str) {
        fs::create_dir_all(self.root.join("mcp")).expect("mcp");
        fs::write(
            self.root.join(format!("mcp/{id}.toml")),
            format!("type = \"mcp\"\nschema = 1\nid = \"{id}\"\ncommand = [\"npx\", \"{id}\"]\n"),
        )
        .expect("server");
    }

    fn codex(&self) -> String {
        fs::read_to_string(self.home.join(".codex/config.toml")).unwrap_or_default()
    }

    fn opencode(&self) -> String {
        fs::read_to_string(self.home.join(".config/opencode/opencode.json")).unwrap_or_default()
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_new_mcp_server_reaches_every_connected_harness_and_leaves_with_its_file() {
    let fixture = Fixture::new("mcp");
    assert!(!fixture.codex().contains("context7"));
    fixture.server("context7");
    let outcome = reconcile(&fixture.args).expect("reconcile");
    assert!(
        fixture.codex().contains("[mcp_servers.context7]"),
        "{}",
        fixture.codex()
    );
    assert!(
        fixture.opencode().contains("context7"),
        "{}",
        fixture.opencode()
    );
    assert!(
        outcome
            .changed
            .iter()
            .any(|line| line.starts_with("codex: ")),
        "{:?}",
        outcome.changed
    );
    assert!(
        outcome
            .changed
            .iter()
            .any(|line| line.starts_with("opencode: ")),
        "{:?}",
        outcome.changed
    );
    assert!(outcome.problems.is_empty(), "{:?}", outcome.problems);
    // Nothing new: nothing changes.
    assert!(reconcile(&fixture.args).expect("again").changed.is_empty());
    fs::remove_file(fixture.root.join("mcp/context7.toml")).expect("remove");
    reconcile(&fixture.args).expect("after removal");
    assert!(!fixture.codex().contains("context7"), "{}", fixture.codex());
    assert!(
        fixture.codex().contains("mcp_servers.igris"),
        "Igris's own entry stays"
    );
}

#[test]
fn a_harness_installed_since_setup_is_only_reported() {
    let fixture = Fixture::new("new-harness");
    fs::create_dir_all(fixture.home.join(".gemini")).expect("antigravity");
    fixture.server("context7");
    let outcome = reconcile(&fixture.args).expect("reconcile");
    let problem = outcome
        .problems
        .iter()
        .find(|problem| problem.id == "setup:connect:antigravity")
        .expect("reported");
    assert!(
        problem
            .fix
            .contains("igris setup --harness antigravity --apply"),
        "{problem:?}"
    );
    let written: Vec<_> = fs::read_dir(fixture.home.join(".gemini"))
        .expect("dir")
        .collect();
    assert!(
        written.is_empty(),
        "nothing written for a harness not connected"
    );
}

#[test]
fn hooks_follow_the_igris_program_when_it_moves() {
    let fixture = Fixture::new("moved");
    let mut moved = fixture.args.clone();
    let at = moved
        .iter()
        .position(|arg| arg == "C:/bin/igris.exe")
        .expect("exe");
    moved[at] = "D:/igris/igris.exe".to_owned();
    let outcome = reconcile(&moved).expect("reconcile");
    assert!(
        fixture.codex().contains("D:/igris/igris.exe"),
        "{}",
        fixture.codex()
    );
    assert!(
        !fixture.codex().contains("C:/bin/igris.exe"),
        "{}",
        fixture.codex()
    );
    assert!(!outcome.changed.is_empty());
}

#[test]
fn lines_hermes_needs_by_hand_are_a_problem_until_marked_done() {
    let fixture = Fixture::new("hermes");
    fs::create_dir_all(fixture.home.join(".hermes")).expect("hermes");
    let mut hermes = fixture.args.clone();
    hermes.extend(["--harness", "hermes", "--apply"].map(str::to_owned));
    crate::setup::run(&hermes).expect("setup hermes");
    let quiet = reconcile(&fixture.args).expect("reconcile");
    assert!(
        !quiet
            .problems
            .iter()
            .any(|problem| problem.id == "setup:manual:hermes"),
        "the lines setup showed are not a problem: {:?}",
        quiet.problems
    );
    fixture.server("context7");
    let outcome = reconcile(&fixture.args).expect("reconcile");
    let problem = outcome
        .problems
        .iter()
        .find(|problem| problem.id == "setup:manual:hermes")
        .expect("new lines to paste");
    assert!(problem.message.contains("context7"), "{problem:?}");
    assert!(!problem.message.contains('\n'), "one line: {problem:?}");
    crate::setup::run(&hermes).expect("marked done");
    assert!(
        !reconcile(&fixture.args)
            .expect("after")
            .problems
            .iter()
            .any(|problem| problem.id == "setup:manual:hermes")
    );
}

#[test]
fn a_scoped_server_reaches_the_checkouts_it_covers() {
    let fixture = Fixture::new("checkout");
    fs::create_dir_all(fixture.root.join("contexts/personal/projects")).expect("projects");
    fs::write(
        fixture.root.join("contexts/personal/projects/app.toml"),
        "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"r\"\ncontext = \"personal\"\n",
    )
    .expect("project");
    let checkout = fixture.dir.join("app");
    fs::create_dir_all(&checkout).expect("checkout");
    assert!(
        std::process::Command::new("git")
            .arg("-C")
            .arg(&checkout)
            .args(["init", "-q"])
            .status()
            .expect("git")
            .success()
    );
    let registry = fixture.dir.join("registry.toml");
    let mut text = fs::read_to_string(&registry).expect("registry");
    text.push_str(&format!(
        "[[checkouts]]\nproject = \"app\"\npath = '{}'\n",
        checkout.display()
    ));
    fs::write(&registry, text).expect("registry");
    fs::create_dir_all(fixture.root.join("mcp")).expect("mcp");
    fs::write(
        fixture.root.join("mcp/notes.toml"),
        "type = \"mcp\"\nschema = 1\nid = \"notes\"\ncommand = [\"x\"]\nscope = \"context:personal\"\n",
    )
    .expect("scoped");
    space::check(&fixture.root).expect("check");

    let outcome = reconcile(&fixture.args).expect("reconcile");

    assert!(
        outcome
            .changed
            .iter()
            .any(|line| line.starts_with("checkout: ")),
        "{:?}",
        outcome.changed
    );
    let written = fs::read_to_string(checkout.join("opencode.json"))
        .or_else(|_| fs::read_to_string(checkout.join(".codex/config.toml")))
        .expect("the checkout's project file");
    assert!(written.contains("notes"), "{written}");
}
