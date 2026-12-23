//! `igris space init|attach|show|check|migrate`: the owner's workspace
//! (spec 0008).

use igris::application::{registry, space};
use igris::domain::space::{FileType, WorkspaceKind};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{option_value, parse_path};

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let as_json = args.iter().any(|arg| arg == "--json");
    match command {
        "init" => init(&registry_path, args),
        "attach" => {
            let dir = args
                .first()
                .filter(|arg| !arg.starts_with("--"))
                .ok_or("space attach needs the workspace folder")?;
            registry::attach_workspace(
                &registry_path,
                Path::new(dir),
                option_value(args, "--remote").as_deref(),
            )?;
            println!("workspace attached: {dir}");
            Ok(())
        }
        "show" => {
            let root = root(&registry_path, args)?;
            let scan = space::scan(&root)?;
            if as_json {
                return print_json(&scan);
            }
            let kind = match scan.kind {
                Some(WorkspaceKind::Personal) => "personal",
                Some(WorkspaceKind::Organization) => "organization",
                None => "unknown",
            };
            println!(
                "workspace: {} ({kind}, {})",
                root.display(),
                scan.owner.as_deref().unwrap_or("no owner")
            );
            let mut counts: BTreeMap<FileType, usize> = BTreeMap::new();
            for entry in &scan.entries {
                *counts.entry(entry.file_type).or_default() += 1;
            }
            for (file_type, count) in counts {
                println!("  {:<13} {count}", file_type.name());
            }
            match scan.problems.len() {
                0 => println!("no problems"),
                count => println!("{count} problem(s): run `igris space check`"),
            }
            Ok(())
        }
        "check" => {
            let root = root(&registry_path, args)?;
            let scan = space::check(&root)?;
            if as_json {
                print_json(&scan)?;
            } else {
                for problem in &scan.problems {
                    match problem.line {
                        Some(line) => println!("{}:{line}: {}", problem.path, problem.message),
                        None => println!("{}: {}", problem.path, problem.message),
                    }
                }
                println!(
                    "{} typed file(s), {} problem(s); catalog updated",
                    scan.entries.len(),
                    scan.problems.len()
                );
            }
            if scan.problems.is_empty() {
                Ok(())
            } else {
                Err("the workspace has problems; the valid files are still used".to_owned())
            }
        }
        "migrate" => {
            let apply = args.iter().any(|arg| arg == "--apply");
            let steps = registry::migrate_projects(&registry_path, apply)?;
            if steps.is_empty() {
                println!("nothing to migrate: the registry lists no projects of its own");
            }
            for step in &steps {
                println!("{}{step}", if apply { "" } else { "would " });
            }
            if !apply && !steps.is_empty() {
                println!("run again with --apply to do it");
            }
            Ok(())
        }
        _ => Err(format!(
            "unknown space command `{command}`; use init, attach, show, check, or migrate"
        )),
    }
}

fn init(registry_path: &Path, args: &[String]) -> Result<(), String> {
    let kind = match option_value(args, "--kind").as_deref() {
        None | Some("personal") => WorkspaceKind::Personal,
        Some("organization") => WorkspaceKind::Organization,
        Some(other) => {
            return Err(format!(
                "unknown kind `{other}`; use personal or organization"
            ));
        }
    };
    let owner = option_value(args, "--owner").ok_or("space init needs --owner NAME")?;
    let dir = match option_value(args, "--dir") {
        Some(dir) => PathBuf::from(dir),
        None => registry_path
            .parent()
            .ok_or("the registry path has no folder")?
            .join("workspace"),
    };
    let written = space::init(&dir, kind, &owner)?;
    println!(
        "workspace created: {} ({} files)",
        dir.display(),
        written.len()
    );
    if registry_path.is_file() {
        registry::attach_workspace(
            registry_path,
            &dir,
            option_value(args, "--remote").as_deref(),
        )?;
        println!("registry points to it: {}", registry_path.display());
        if registry::load(registry_path)
            .map(|registry| registry.checkouts.is_empty() && !registry.projects.is_empty())
            .unwrap_or(false)
        {
            println!("move your projects into it with `igris space migrate`");
        }
    }
    println!(
        "next: open {} or ask any harness to help you fill it",
        dir.join("README.md").display()
    );
    Ok(())
}

/// The workspace folder: `--dir`, or the one the registry names.
pub(super) fn root(registry_path: &Path, args: &[String]) -> Result<PathBuf, String> {
    if let Some(dir) = option_value(args, "--dir") {
        return Ok(PathBuf::from(dir));
    }
    registry::load_if_exists(registry_path)?
        .and_then(|registry| registry.workspace)
        .map(|workspace| PathBuf::from(workspace.path))
        .ok_or_else(|| "no workspace: create one with `igris space init --owner NAME`".to_owned())
}

fn print_json(value: &space::Scan) -> Result<(), String> {
    println!(
        "{}",
        serde_json::to_string_pretty(value).map_err(|error| error.to_string())?
    );
    Ok(())
}
