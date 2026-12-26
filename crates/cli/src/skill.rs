//! `igris skill add|update|scope|list|remove|sync`: skills kept in the
//! workspace (spec 0018 S1), installed into harnesses (S2), and followed
//! from a Git repository (S4).

use igris::application::skill_sources;
use igris::application::skills::{self, Skill};
use std::path::Path;

use super::{option_value, parse_path};

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    if command == "sync" {
        return super::skill_install::sync(args);
    }
    let registry_path = parse_path(args)?;
    let root = super::space::root(&registry_path, args)?;
    let machine = super::space::machine(&registry_path);
    let words = positionals(args);
    match command {
        "add" => {
            let folder = words.first().ok_or(
                "skill add needs the skill's folder: igris skill add PATH [--scope SCOPE]",
            )?;
            let scope = option_value(args, "--scope");
            if args.iter().any(|arg| arg == "--scope")
                && scope.as_deref().is_none_or(|value| value.starts_with("--"))
            {
                return Err(
                    "--scope needs a value: all, context:ID, organization:ID, or project:ID"
                        .to_owned(),
                );
            }
            let folder_in = value_of(args, "--folder")?;
            let git_ref = value_of(args, "--ref")?;
            let skill = if skill_sources::is_url(folder) {
                skill_sources::add(
                    &root,
                    folder,
                    folder_in.as_deref(),
                    git_ref.as_deref(),
                    scope.as_deref(),
                    &machine,
                )?
            } else if folder_in.is_some() || git_ref.is_some() {
                return Err(
                    "--folder and --ref apply to a repository address, not to a local folder"
                        .to_owned(),
                );
            } else {
                skills::add(&root, Path::new(folder), scope.as_deref(), &machine)?
            };
            println!(
                "skill {} added: {} (scope {})",
                skill.name,
                skill.path,
                String::from(skill.scope)
            );
            let style = super::style::current();
            println!(
                "next: {} installs it in your harnesses (the daemon also does after each workspace change)",
                style.act("`igris skill sync --apply`")
            );
            Ok(())
        }
        "update" => {
            let name = words.first().ok_or(
                "skill update needs the skill's name: igris skill update NAME [--apply] [--force]",
            )?;
            let apply = args.iter().any(|arg| arg == "--apply");
            let force = args.iter().any(|arg| arg == "--force");
            let update = skill_sources::update(&root, name, apply, force, &machine)?;
            print!("{}", update_text(&update, apply));
            Ok(())
        }
        "scope" => {
            let [name, scope] = words.as_slice() else {
                return Err(
                    "skill scope needs the skill and its scope: igris skill scope NAME SCOPE"
                        .to_owned(),
                );
            };
            let skill = skills::set_scope(&root, name, scope, &machine)?;
            println!(
                "skill {} now has scope {}",
                skill.name,
                String::from(skill.scope)
            );
            Ok(())
        }
        "list" => {
            let listed = skills::list(&root)?;
            if args.iter().any(|arg| arg == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&listed).map_err(|error| error.to_string())?
                );
            } else {
                print!("{}", list_text(&listed));
            }
            Ok(())
        }
        "remove" => {
            let name = words
                .first()
                .ok_or("skill remove needs the skill's name: igris skill remove NAME")?;
            let folder = skills::remove(&root, name, &machine)?;
            println!("skill {name} removed: {folder}");
            Ok(())
        }
        other => Err(format!(
            "unknown command `skill {other}`: use skill add, update, scope, list, remove, or sync"
        )),
    }
}

/// The arguments that are neither options nor option values.
fn positionals(args: &[String]) -> Vec<String> {
    let mut words = Vec::new();
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
        } else if matches!(
            arg.as_str(),
            "--scope" | "--dir" | "--path" | "--folder" | "--ref"
        ) {
            skip = true;
        } else if !arg.starts_with("--") {
            words.push(arg.clone());
        }
    }
    words
}

/// The value of `option`, refusing the option without one.
fn value_of(args: &[String], option: &str) -> Result<Option<String>, String> {
    let value = option_value(args, option);
    if args.iter().any(|arg| arg == option)
        && value.as_deref().is_none_or(|value| value.starts_with("--"))
    {
        return Err(format!("{option} needs a value"));
    }
    Ok(value)
}

/// What `skill update` found, and what it did or would do.
fn update_text(update: &skill_sources::Update, apply: bool) -> String {
    let short = |commit: &str| commit.chars().take(12).collect::<String>();
    if update.from == update.to && update.changed.is_empty() {
        return format!(
            "skill {} is up to date ({})\n",
            update.name,
            short(&update.to)
        );
    }
    let mut text = format!(
        "skill {}: {} -> {}\n",
        update.name,
        short(&update.from),
        short(&update.to)
    );
    for line in &update.changed {
        text.push_str(&format!("  {line}\n"));
    }
    if apply {
        text.push_str(&format!("skill {} updated\n", update.name));
    } else {
        text.push_str(&format!(
            "nothing changed yet; run `igris skill update {} --apply` to update it\n",
            update.name
        ));
    }
    text
}

/// One line per skill: name, scope, folder, then its description.
fn list_text(skills: &[Skill]) -> String {
    if skills.is_empty() {
        return "no skill in the workspace; add one with igris skill add PATH\n".to_owned();
    }
    let width = skills
        .iter()
        .map(|skill| skill.name.len())
        .max()
        .unwrap_or(0);
    let mut text = String::new();
    for skill in skills {
        let scope = String::from(skill.scope.clone());
        text.push_str(&format!(
            "{:width$}  {scope}  {}\n    {}\n",
            skill.name, skill.path, skill.description
        ));
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use igris::application::{space, space_sync};
    use igris::domain::space::{Scope, WorkspaceKind};
    use std::fs;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn skill_commands_manage_a_workspace_skill() {
        let dir = std::env::temp_dir().join(format!("igris-cli-skill-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        space_sync::init_repo(&root).expect("repo");
        let source = dir.join("pdf");
        fs::create_dir_all(&source).expect("source");
        fs::write(
            source.join("SKILL.md"),
            "---\nname: pdf\ndescription: Fills forms\n---\n",
        )
        .expect("skill");
        let at = root.display().to_string();
        let path = source.display().to_string();
        run(
            "add",
            &strings(&[&path, "--scope", "context:personal", "--dir", &at]),
        )
        .expect("add");
        assert!(root.join("skills/pdf/SKILL.md").is_file());
        run("scope", &strings(&["pdf", "all", "--dir", &at])).expect("scope");
        let listed = skills::list(&root).expect("list");
        assert_eq!(listed[0].scope, Scope::All);
        run("list", &strings(&["--dir", &at])).expect("list");
        run("list", &strings(&["--json", "--dir", &at])).expect("list json");
        run("remove", &strings(&["pdf", "--dir", &at])).expect("remove");
        assert!(!root.join("skills/pdf").exists());
        assert!(
            run("add", &strings(&["--dir", &at]))
                .unwrap_err()
                .contains("skill add needs")
        );
        assert!(run("nope", &strings(&["--dir", &at])).is_err());
        let error = run("add", &strings(&[&path, "--dir", &at, "--scope"])).unwrap_err();
        assert!(error.contains("--scope needs"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_skill_is_added_from_a_repository_and_updated_on_request() {
        let dir = std::env::temp_dir().join(format!("igris-cli-skill-git-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        space_sync::init_repo(&root).expect("repo");
        let upstream = dir.join("upstream");
        let folder = upstream.join("skills/pdf");
        fs::create_dir_all(&folder).expect("upstream");
        let write = |body: &str| {
            fs::write(
                folder.join("SKILL.md"),
                format!("---\nname: pdf\ndescription: Fills forms\n---\n{body}\n"),
            )
            .expect("skill");
        };
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&upstream)
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .status()
                .expect("git");
            assert!(status.success());
        };
        write("v1");
        git(&["init", "-q", "-b", "main"]);
        git(&["add", "."]);
        git(&["commit", "-q", "-m", "v1"]);
        let url = format!(
            "file:///{}",
            upstream
                .display()
                .to_string()
                .replace('\\', "/")
                .trim_start_matches('/')
        );
        let at = root.display().to_string();
        run(
            "add",
            &strings(&[
                &url,
                "--folder",
                "skills/pdf",
                "--ref",
                "main",
                "--dir",
                &at,
            ]),
        )
        .expect("add from git");
        let skill = root.join("skills/pdf/SKILL.md");
        assert!(fs::read_to_string(&skill).expect("added").contains("v1"));
        write("v2");
        git(&["commit", "-q", "-am", "v2"]);
        run("update", &strings(&["pdf", "--dir", &at])).expect("preview");
        assert!(fs::read_to_string(&skill).expect("kept").contains("v1"));
        run("update", &strings(&["pdf", "--apply", "--dir", &at])).expect("apply");
        assert!(fs::read_to_string(&skill).expect("updated").contains("v2"));
        let error = run("update", &strings(&["--dir", &at])).unwrap_err();
        assert!(error.contains("skill update needs"), "{error}");
        let error = run("add", &strings(&[&at, "--folder", "x", "--dir", &at])).unwrap_err();
        assert!(error.contains("--folder"), "{error}");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_list_shows_name_scope_and_folder() {
        let skills = [Skill {
            name: "pdf".to_owned(),
            description: "Fills forms".to_owned(),
            scope: Scope::parse("context:acme").expect("scope"),
            path: "skills/pdf".to_owned(),
            command: Some("pdf".to_owned()),
        }];
        let text = list_text(&skills);
        assert!(
            text.contains("pdf") && text.contains("context:acme") && text.contains("skills/pdf"),
            "{text}"
        );
        assert!(text.contains("Fills forms"), "{text}");
        assert!(list_text(&[]).contains("igris skill add PATH"));
    }
}
