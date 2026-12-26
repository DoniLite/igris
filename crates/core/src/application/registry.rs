use crate::adapters::registry_file;
use crate::domain::registry::Registry;
use std::path::Path;

pub fn default_path() -> Result<std::path::PathBuf, String> {
    if cfg!(windows) {
        let app_data = std::env::var_os("APPDATA")
            .ok_or_else(|| "APPDATA is not set; pass --path explicitly".to_owned())?;
        return Ok(std::path::PathBuf::from(app_data)
            .join("igris")
            .join("registry.toml"));
    }
    if let Some(config_home) = std::env::var_os("XDG_CONFIG_HOME") {
        return Ok(std::path::PathBuf::from(config_home)
            .join("igris")
            .join("registry.toml"));
    }
    let home = std::env::var_os("HOME")
        .ok_or_else(|| "HOME is not set; pass --path explicitly".to_owned())?;
    Ok(std::path::PathBuf::from(home)
        .join(".config")
        .join("igris")
        .join("registry.toml"))
}

pub fn load(path: &Path) -> Result<Registry, String> {
    let contents = registry_file::read(path)?;
    let mut registry: Registry = toml::from_str(&contents)
        .map_err(|error| format!("invalid registry {}: {error}", path.display()))?;
    registry.validate()?;
    add_workspace_projects(&mut registry)?;
    registry.validate()?;
    Ok(registry)
}

/// Adds the workspace's projects checked out on this machine, read from
/// its catalog; projects the registry still lists itself come first.
fn add_workspace_projects(registry: &mut Registry) -> Result<(), String> {
    let Some(workspace) = &registry.workspace else {
        return Ok(());
    };
    if registry.checkouts.is_empty() {
        return Ok(());
    }
    let root = std::path::Path::new(&workspace.path);
    if !root.join(crate::domain::space::MARKER).is_file() {
        return Ok(());
    }
    let checkouts = registry
        .checkouts
        .iter()
        .map(|checkout| (checkout.project.clone(), checkout.path.clone()))
        .collect();
    for project in crate::application::space::projects(root, &checkouts)? {
        if !registry.projects.iter().any(|known| known.id == project.id) {
            registry.projects.push(project);
        }
    }
    Ok(())
}

/// Points the registry at the workspace checked out at `root`.
pub fn attach_workspace(
    registry_path: &Path,
    root: &Path,
    remote: Option<&str>,
) -> Result<(), String> {
    let root = std::path::absolute(root)
        .map_err(|error| format!("cannot resolve {}: {error}", root.display()))?;
    if !root.join(crate::domain::space::MARKER).is_file() {
        return Err(format!("{} is not an Igris workspace", root.display()));
    }
    let path = root.display().to_string().replace('\\', "/");
    registry_file::update(registry_path, |document| {
        // Other settings of the table, such as `keep_days`, stay.
        let mut table = document
            .get("workspace")
            .and_then(toml_edit::Item::as_table)
            .cloned()
            .unwrap_or_default();
        table.insert("path", toml_edit::value(path));
        match remote {
            Some(remote) => {
                table.insert("remote", toml_edit::value(remote));
            }
            None => {
                table.remove("remote");
            }
        }
        document.insert("workspace", toml_edit::Item::Table(table));
        Ok(())
    })
}

/// Moves the projects the registry lists itself into the workspace: a
/// project file each (under the context named by its organization, created
/// when missing) and a checkout entry for this machine. Returns what it
/// does, or would do without `apply`.
pub fn migrate_projects(registry_path: &Path, apply: bool) -> Result<Vec<String>, String> {
    use crate::domain::space::{FileType, SCHEMA, WorkspaceKind};
    let registry = load(registry_path)?;
    let workspace = registry.workspace.as_ref().ok_or(
        "no workspace in the registry: run `igris space init` or `igris space attach` first",
    )?;
    let root = Path::new(&workspace.path);
    let scan = crate::application::space::scan(root)?;
    let kind = scan
        .kind
        .ok_or("the workspace marker is invalid; run `igris space check`")?;
    let known = |file_type: FileType, id: &str| {
        scan.entries
            .iter()
            .any(|entry| entry.file_type == file_type && entry.id.as_deref() == Some(id))
    };
    let checked_out: std::collections::HashSet<&str> = registry
        .checkouts
        .iter()
        .map(|checkout| checkout.project.as_str())
        .collect();
    let raw: Registry = toml::from_str(&registry_file::read(registry_path)?)
        .map_err(|error| format!("invalid registry: {error}"))?;
    let mut steps = Vec::new();
    let mut files: Vec<(std::path::PathBuf, String)> = Vec::new();
    for project in &raw.projects {
        let owner = if crate::domain::peer::is_plain_name(&project.organization) {
            project.organization.clone()
        } else {
            crate::application::space::slug(&project.organization)
        };
        if !known(FileType::Project, &project.id) {
            let (relative, link) = match kind {
                WorkspaceKind::Personal => (
                    format!("contexts/{owner}/projects/{}.toml", project.id),
                    format!("context = \"{owner}\""),
                ),
                WorkspaceKind::Organization => (
                    format!("projects/{}.toml", project.id),
                    format!("organization = \"{owner}\""),
                ),
            };
            if kind == WorkspaceKind::Personal
                && !known(FileType::Context, &owner)
                && !files
                    .iter()
                    .any(|(path, _)| path.ends_with(format!("contexts/{owner}/context.toml")))
            {
                files.push((
                    root.join(format!("contexts/{owner}/context.toml")),
                    format!("type = \"context\"\nschema = {SCHEMA}\nid = \"{owner}\"\nkind = \"other\"\nname = \"{}\"\n", project.organization.replace('"', "")),
                ));
                steps.push(format!("create context `{owner}`"));
            }
            files.push((
                root.join(&relative),
                format!(
                    "type = \"project\"\nschema = {SCHEMA}\nid = \"{}\"\nremote = \"{}\"\nbranch = \"{}\"\n{link}\n",
                    project.id,
                    project.remote.replace('"', ""),
                    project.revision.replace('"', "")
                ),
            ));
            steps.push(format!("write project `{}` to {relative}", project.id));
        }
        if !checked_out.contains(project.id.as_str()) {
            steps.push(format!(
                "record checkout of `{}` at {}",
                project.id, project.path
            ));
        }
    }
    if !apply || raw.projects.is_empty() {
        return Ok(steps);
    }
    for (path, text) in &files {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        }
        std::fs::write(path, text)
            .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    }
    crate::application::space::check(root)?;
    registry_file::update(registry_path, |document| {
        let mut checkouts = match document.remove("checkouts") {
            Some(toml_edit::Item::ArrayOfTables(tables)) => tables,
            _ => toml_edit::ArrayOfTables::new(),
        };
        for project in &raw.projects {
            if checked_out.contains(project.id.as_str()) {
                continue;
            }
            let mut table = toml_edit::Table::new();
            table.insert("project", toml_edit::value(project.id.clone()));
            table.insert("path", toml_edit::value(project.path.clone()));
            checkouts.push(table);
        }
        document.remove("projects");
        document.insert("checkouts", toml_edit::Item::ArrayOfTables(checkouts));
        Ok(())
    })?;
    Ok(steps)
}

/// Loads the registry, or returns `None` when the file does not exist.
pub fn load_if_exists(path: &Path) -> Result<Option<Registry>, String> {
    if !path.exists() {
        return Ok(None);
    }
    load(path).map(Some)
}

/// This machine's name: `COMPUTERNAME`, `HOSTNAME`, then, since neither
/// is exported over SSH or to a systemd service, `/etc/hostname` and
/// `uname -n`.
pub fn machine_name() -> String {
    let unix = !cfg!(windows);
    let etc_hostname = || {
        unix.then(|| std::fs::read_to_string("/etc/hostname").ok())
            .flatten()
    };
    let uname = || {
        unix.then(|| {
            std::process::Command::new("uname")
                .arg("-n")
                .stdin(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .filter(|output| output.status.success())
                .and_then(|output| String::from_utf8(output.stdout).ok())
        })
        .flatten()
    };
    let environment = |name: &str| std::env::var(name).ok();
    if let Some(name) = environment("COMPUTERNAME").filter(|name| !name.trim().is_empty()) {
        return pick_machine_name([Some(name), None, None, None]);
    }
    if let Some(name) = environment("HOSTNAME").filter(|name| !name.trim().is_empty()) {
        return pick_machine_name([None, Some(name), None, None]);
    }
    match etc_hostname().filter(|name| !name.trim().is_empty()) {
        Some(name) => pick_machine_name([None, None, Some(name), None]),
        None => pick_machine_name([None, None, None, uname()]),
    }
}

/// The first non-blank candidate, as a plain name (`this-machine` when
/// none is).
fn pick_machine_name(candidates: [Option<String>; 4]) -> String {
    let name = candidates
        .into_iter()
        .flatten()
        .map(|candidate| candidate.trim().to_owned())
        .find(|candidate| !candidate.is_empty())
        .unwrap_or_default()
        .chars()
        .map(|character| {
            if character.is_ascii_alphanumeric() || matches!(character, '-' | '_') {
                character
            } else {
                '_'
            }
        })
        .collect::<String>();
    if name.is_empty() {
        "this-machine".to_owned()
    } else {
        name
    }
}

pub fn init_template() -> String {
    let machine_id = machine_name();
    let os = if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    };
    format!(
        r#"schema_version = 1

[machine]
id = "{machine_id}"
os = "{os}"

[control_plane]
remote = "https://github.com/DoniLite/igris.git"
revision = "main"

[models.defaults]
# Map harness ids to model profile ids, for example:
# codex = "ollama_local"

# Long memory (session records). Point it at a private folder you can
# synchronize, for example your workbench:
# [memory]
# path = "C:/Projects/.workspace/memory"

# [model_profiles.ollama_local]
# provider = "ollama"
# model = "qwen3.5"
# endpoint = "http://127.0.0.1:11434"
# credential_ref = "none"
"#
    )
}

pub fn create(path: &Path) -> Result<(), String> {
    registry_file::write_new(path, &init_template())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn projects_come_from_the_workspace_joined_with_this_machine_s_checkouts() {
        use crate::domain::space::WorkspaceKind;
        let dir = std::env::temp_dir().join(format!("igris-registry-space-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let space = dir.join("space");
        crate::application::space::init(&space, WorkspaceKind::Personal, "Doni").expect("init");
        std::fs::write(
            space.join("contexts/personal/projects/app.toml"),
            "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"https://x/app.git\"\ncontext = \"personal\"\n",
        )
        .expect("project");
        crate::application::space::check(&space).expect("check");
        let checkout = dir.join("app").display().to_string().replace('\\', "/");
        let registry_path = dir.join("registry.toml");
        std::fs::write(
            &registry_path,
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[[projects]]\nid = \"legacy\"\norganization = \"acme\"\nremote = \"r\"\nrevision = \"main\"\npath = \"C:/legacy\"\n[workspace]\npath = '{}'\n[[checkouts]]\nproject = \"app\"\npath = '{checkout}'\n",
                space.display()
            ),
        )
        .expect("registry");
        let registry = load(&registry_path).expect("load");
        let ids: Vec<&str> = registry.projects.iter().map(|p| p.id.as_str()).collect();
        assert_eq!(ids, ["legacy", "app"]);
        let app = &registry.projects[1];
        assert_eq!(app.organization, "personal");
        assert_eq!(app.path, checkout);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn attaching_the_workspace_again_keeps_its_other_settings() {
        use crate::domain::space::WorkspaceKind;
        let dir =
            std::env::temp_dir().join(format!("igris-registry-attach-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let space = dir.join("space");
        crate::application::space::init(&space, WorkspaceKind::Personal, "Doni").expect("init");
        let registry_path = dir.join("registry.toml");
        std::fs::write(
            &registry_path,
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = \"C:/old\"\nremote = \"https://x/old.git\"\nkeep_days = 7\n",
        )
        .expect("registry");
        attach_workspace(&registry_path, &space, Some("https://x/ws.git")).expect("attach");
        let workspace = load(&registry_path)
            .expect("load")
            .workspace
            .expect("workspace");
        assert_eq!(workspace.remote.as_deref(), Some("https://x/ws.git"));
        assert_eq!(workspace.keep_days, Some(7));
        attach_workspace(&registry_path, &space, None).expect("attach without remote");
        let workspace = load(&registry_path)
            .expect("load")
            .workspace
            .expect("workspace");
        assert_eq!(workspace.remote, None);
        assert_eq!(workspace.keep_days, Some(7));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn legacy_projects_move_into_the_workspace_and_load_the_same() {
        use crate::domain::space::WorkspaceKind;
        let dir =
            std::env::temp_dir().join(format!("igris-registry-migrate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let space = dir.join("space");
        crate::application::space::init(&space, WorkspaceKind::Personal, "Doni").expect("init");
        let registry_path = dir.join("registry.toml");
        std::fs::write(
            &registry_path,
            "# my machine\nschema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[[projects]]\nid = \"app\"\norganization = \"acme\"\nremote = \"https://x/app.git\"\nrevision = \"dev\"\npath = \"C:/Projects/app\"\n[[projects]]\nid = \"notes\"\norganization = \"personal\"\nremote = \"https://x/notes.git\"\nrevision = \"main\"\npath = \"C:/Projects/notes\"\n",
        )
        .expect("registry");
        attach_workspace(&registry_path, &space, None).expect("attach");
        let before: Vec<(String, String, String, String, String)> = load(&registry_path)
            .expect("load")
            .projects
            .iter()
            .map(|p| {
                (
                    p.id.clone(),
                    p.organization.clone(),
                    p.remote.clone(),
                    p.revision.clone(),
                    p.path.clone(),
                )
            })
            .collect();
        let preview = migrate_projects(&registry_path, false).expect("preview");
        assert_eq!(preview.len(), 5, "{preview:?}");
        assert!(preview[0].contains("context `acme`"), "{preview:?}");
        assert!(
            !space.join("contexts/acme").exists(),
            "a preview wrote files"
        );
        migrate_projects(&registry_path, true).expect("apply");
        let text = std::fs::read_to_string(&registry_path).expect("text");
        assert!(text.starts_with("# my machine"), "comments were lost");
        assert!(!text.contains("[[projects]]"), "{text}");
        assert!(text.contains("[[checkouts]]"), "{text}");
        assert!(space.join("contexts/acme/context.toml").is_file());
        assert!(space.join("contexts/acme/projects/app.toml").is_file());
        assert!(
            space
                .join("contexts/personal/projects/notes.toml")
                .is_file()
        );
        let after: Vec<(String, String, String, String, String)> = load(&registry_path)
            .expect("load")
            .projects
            .iter()
            .map(|p| {
                (
                    p.id.clone(),
                    p.organization.clone(),
                    p.remote.clone(),
                    p.revision.clone(),
                    p.path.clone(),
                )
            })
            .collect();
        assert_eq!(after, before);
        assert_eq!(
            crate::application::space::check(&space)
                .expect("check")
                .problems,
            []
        );
        assert!(
            migrate_projects(&registry_path, true)
                .expect("again")
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_machine_name_falls_back_to_etc_hostname_then_uname() {
        // Over SSH or under systemd, neither COMPUTERNAME nor HOSTNAME is set.
        let name = pick_machine_name([
            None,
            None,
            Some("mini-pc\n".to_owned()),
            Some("other".to_owned()),
        ]);
        assert_eq!(name, "mini-pc");
        assert_eq!(
            pick_machine_name([None, Some(" ".to_owned()), None, Some("box\n".to_owned())]),
            "box"
        );
        assert_eq!(pick_machine_name([None, None, None, None]), "this-machine");
        assert_eq!(
            pick_machine_name([Some("DONI LAPTOP".to_owned()), None, None, None]),
            "DONI_LAPTOP"
        );
    }

    #[test]
    fn a_missing_registry_is_not_an_error() {
        let path =
            std::env::temp_dir().join(format!("igris-no-registry-{}.toml", std::process::id()));
        assert!(load_if_exists(&path).expect("no error").is_none());
    }

    #[test]
    fn an_existing_registry_is_loaded() {
        let path = std::env::temp_dir().join(format!("igris-registry-{}.toml", std::process::id()));
        std::fs::write(&path, init_template()).expect("write registry");
        let loaded = load_if_exists(&path);
        let _ = std::fs::remove_file(&path);
        assert!(loaded.expect("valid").is_some());
    }

    #[test]
    fn a_malformed_registry_is_still_an_error() {
        let path =
            std::env::temp_dir().join(format!("igris-bad-registry-{}.toml", std::process::id()));
        std::fs::write(&path, "schema_version = 99\n").expect("write registry");
        let loaded = load_if_exists(&path);
        let _ = std::fs::remove_file(&path);
        assert!(loaded.is_err());
    }
}
