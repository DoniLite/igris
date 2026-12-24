use crate::application::{registry, start};
use crate::domain::space::{FileType, ProjectFile};
use std::fs;
use std::path::Path;
use std::process::Command;

/// Clone a project declared by the configured workspace and register its path.
pub fn clone_project(registry_path: &Path, id: &str, target: &Path) -> Result<(), String> {
    if target.exists() {
        let metadata = fs::symlink_metadata(target).map_err(|e| e.to_string())?;
        if metadata.file_type().is_symlink() {
            return Err(format!("{} is a symbolic link", target.display()));
        }
        if !metadata.is_dir()
            || fs::read_dir(target)
                .map_err(|e| e.to_string())?
                .next()
                .is_some()
        {
            return Err(format!("{} exists and is not empty", target.display()));
        }
    }
    let state = registry::load(registry_path)?;
    let workspace = state.workspace.ok_or("registry has no [workspace] path")?;
    let root = Path::new(&workspace.path);
    let entry = crate::application::space::entries(root)?
        .into_iter()
        .find(|entry| entry.file_type == FileType::Project && entry.id.as_deref() == Some(id))
        .ok_or_else(|| {
            format!(
                "unknown project `{id}` in the workspace catalog (run `igris space check` after adding its file)"
            )
        })?;
    let text = fs::read_to_string(root.join(entry.path)).map_err(|e| e.to_string())?;
    let project: ProjectFile = toml::from_str(&text).map_err(|e| e.to_string())?;
    // Registered projects, from the registry and the workspace's checkouts.
    if let Some(existing) = state.projects.iter().find(|project| project.id == id) {
        return Err(format!(
            "project `{id}` is already registered at {}",
            existing.path
        ));
    }
    if crate::application::kit_sources::holds_password(&project.remote) {
        return Err("project remote URL must not contain a password".to_owned());
    }
    let parent = target.parent().ok_or("target folder has no parent")?;
    fs::create_dir_all(parent).map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    let output = Command::new("git")
        .args([
            "-c",
            "protocol.ext.allow=never",
            "clone",
            "-q",
            "--branch",
            project.branch.as_str(),
            "--",
            project.remote.as_str(),
        ])
        .arg(target)
        .output()
        .map_err(|e| format!("cannot run git: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "git clone failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    start::record_checkouts(
        registry_path,
        &[(id, &target.display().to_string().replace('\\', "/"))],
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::space::WorkspaceKind;
    use std::path::PathBuf;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .current_dir(dir)
            .args(args)
            .status()
            .expect("git");
        assert!(status.success(), "git {args:?}");
    }

    /// A scratch folder with a bare remote holding one commit, a workspace
    /// declaring project `app` on `remote`, and a registry using it.
    struct Fixture {
        root: PathBuf,
        registry: PathBuf,
        workspace: PathBuf,
        remote: String,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root = std::env::temp_dir()
                .join(format!("igris-project-clone-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            let seed = root.join("seed");
            fs::create_dir_all(&seed).expect("seed");
            git(&seed, &["init", "-q", "-b", "main"]);
            git(&seed, &["config", "user.email", "test@example.com"]);
            git(&seed, &["config", "user.name", "Test"]);
            fs::write(seed.join("README.md"), "test").expect("readme");
            git(&seed, &["add", "."]);
            git(&seed, &["commit", "-qm", "init"]);
            let remote = root.join("remote.git");
            git(&root, &["clone", "-q", "--bare", "seed", "remote.git"]);
            let workspace = root.join("workspace");
            crate::application::space::init(&workspace, WorkspaceKind::Personal, "Test")
                .expect("workspace");
            let registry = root.join("registry.toml");
            fs::write(
                &registry,
                format!(
                    "{}\n[workspace]\npath = '{}'\n",
                    crate::application::registry::init_template(),
                    workspace.display()
                ),
            )
            .expect("registry");
            let fixture = Self {
                remote: remote.display().to_string().replace('\\', "/"),
                root,
                registry,
                workspace,
            };
            fixture.declare(&fixture.remote.clone());
            fixture
        }

        fn declare(&self, remote: &str) {
            fs::write(
                self.workspace.join("contexts/personal/projects/app.toml"),
                format!("type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"{remote}\"\ncontext = \"personal\"\nbranch = \"main\"\n"),
            )
            .expect("project");
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn clones_workspace_project_and_registers_checkout() {
        let fixture = Fixture::new("ok");
        crate::application::space::check(&fixture.workspace).expect("check");
        let target = fixture.root.join("checkout");
        clone_project(&fixture.registry, "app", &target).expect("clone");
        assert!(target.join("README.md").is_file());
        let loaded = registry::load(&fixture.registry).expect("load");
        let project = loaded
            .projects
            .iter()
            .find(|project| project.id == "app")
            .expect("registered");
        assert_eq!(
            project.path,
            target.display().to_string().replace('\\', "/")
        );
        // Cloning it again elsewhere says where it already is.
        let again = clone_project(&fixture.registry, "app", &fixture.root.join("other"))
            .expect_err("registered elsewhere");
        assert!(again.contains("already registered at"), "{again}");
        assert!(!fixture.root.join("other").exists());
    }

    #[test]
    fn an_unknown_project_a_full_folder_and_a_password_are_refused() {
        let fixture = Fixture::new("refused");
        let unknown =
            clone_project(&fixture.registry, "nope", &fixture.root.join("x")).expect_err("unknown");
        assert!(unknown.contains("unknown project `nope`"), "{unknown}");
        let full = fixture.root.join("full");
        fs::create_dir_all(&full).expect("full");
        fs::write(full.join("keep.txt"), "mine").expect("file");
        let refused = clone_project(&fixture.registry, "app", &full).expect_err("not empty");
        assert!(refused.contains("not empty"), "{refused}");
        assert_eq!(
            fs::read_to_string(full.join("keep.txt")).expect("kept"),
            "mine"
        );
        fixture.declare("https://ada:hunter2@example.com/app.git");
        let password =
            clone_project(&fixture.registry, "app", &fixture.root.join("y")).expect_err("password");
        // The workspace already refuses such a file; nothing is cloned and
        // the password is never repeated.
        assert!(!password.contains("hunter2"), "{password}");
        assert!(!fixture.root.join("y").exists());
        assert!(crate::application::kit_sources::holds_password(
            "https://ada:hunter2@example.com/app.git"
        ));
        // A port is not a password: the clone is tried, and fails on the
        // unreachable host rather than being refused.
        fixture.declare("https://127.0.0.1:1/app.git");
        let port = clone_project(&fixture.registry, "app", &fixture.root.join("z"))
            .expect_err("unreachable");
        assert!(!port.contains("password"), "{port}");
    }
}
