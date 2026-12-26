//! `igris space start|import|add|resolve|init|attach|show|check|migrate|sync|clone|fetch|remote`:
//! the owner's workspace (spec 0008).

use igris::application::{assets, imports, registry, space, space_sync};
use igris::domain::space::{FileType, WorkspaceKind};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use super::{option_value, parse_path};

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    // What follows `--` is a recipe's command, never Igris's own options.
    let (args, after) = split_command(args);
    let args = args.as_slice();
    let registry_path = parse_path(args)?;
    let as_json = args.iter().any(|arg| arg == "--json");
    match command {
        "start" => super::start::run(&registry_path, args),
        "init" => init(&registry_path, args),
        "attach" => {
            let dir = args
                .first()
                .filter(|arg| !arg.starts_with("--"))
                .ok_or("space attach needs the workspace folder")?;
            let remote = option_value(args, "--remote");
            if let Some(url) = &remote {
                space_sync::set_remote(Path::new(dir), url)?;
            }
            registry::attach_workspace(&registry_path, Path::new(dir), remote.as_deref())?;
            println!("workspace attached: {dir}");
            Ok(())
        }
        "sync" => {
            let root = root(&registry_path, args)?;
            let report = space_sync::sync(&root, &machine(&registry_path))?;
            if as_json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report).map_err(|error| error.to_string())?
                );
                return Ok(());
            }
            match &report.committed {
                Some(commit) => println!("committed this machine's changes as {commit}"),
                None => println!("nothing new to commit on this machine"),
            }
            for (path, reason) in &report.skipped {
                println!("left out {path}: {reason}");
            }
            for path in &report.conflicts {
                println!(
                    "conflict on {path}: your version stays, the remote's is beside it; merge them, then sync again"
                );
            }
            for note in &report.notes {
                println!("{note}");
            }
            if report.pushed {
                println!("the remote is up to date");
            }
            Ok(())
        }
        "clone" => {
            let url = positional(args).ok_or("space clone needs the remote URL")?;
            let dir = match option_value(args, "--dir") {
                Some(dir) => PathBuf::from(dir),
                None => registry_path
                    .parent()
                    .ok_or("the registry path has no folder")?
                    .join("workspace"),
            };
            space_sync::clone(&url, &dir)?;
            let listed = space::entries(&dir)?.len();
            let lazy = space_sync::lazy_paths(&dir).len();
            println!(
                "workspace joined: {} ({listed} typed file(s); {lazy} file(s) stay on the remote until you need them)",
                dir.display()
            );
            if registry_path.is_file() {
                registry::attach_workspace(&registry_path, &dir, Some(&url))?;
                println!("registry points to it: {}", registry_path.display());
            }
            Ok(())
        }
        "fetch" => {
            let root = root(&registry_path, args)?;
            let paths: Vec<String> = args
                .iter()
                .filter(|arg| !arg.starts_with("--"))
                .filter(|arg| Some(arg.as_str()) != option_value(args, "--dir").as_deref())
                .filter(|arg| Some(arg.as_str()) != option_value(args, "--path").as_deref())
                .cloned()
                .collect();
            if paths.is_empty() {
                return Err("space fetch needs the paths to bring here".to_owned());
            }
            for path in space_sync::fetch(&root, &paths)? {
                println!("here now: {path}");
            }
            Ok(())
        }
        "slim" => {
            let root = root(&registry_path, args)?;
            let removed = space_sync::slim(&root)?;
            for path in &removed {
                println!("left on the remote: {path}");
            }
            println!(
                "this machine keeps the essential files ({} taken out); the others come back when read (`igris space fetch PATH`, or an agent's igris_space_read)",
                removed.len()
            );
            Ok(())
        }
        "remote" => {
            let root = root(&registry_path, args)?;
            let url = positional(args).ok_or("space remote needs the remote URL")?;
            space_sync::set_remote(&root, &url)?;
            if registry_path.is_file() {
                registry::attach_workspace(&registry_path, &root, Some(&url))?;
            }
            println!("the workspace syncs with {url}; run `igris space sync`");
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
            // The catalog also lists what stays on the remote.
            let listed = space::entries(&root).unwrap_or_else(|_| scan.entries.clone());
            for entry in &listed {
                *counts.entry(entry.file_type).or_default() += 1;
            }
            for (file_type, count) in counts {
                println!("  {:<13} {count}", file_type.name());
            }
            let lazy = space_sync::lazy_paths(&root).len();
            if lazy > 0 {
                println!(
                    "{lazy} file(s) stay on the remote; bring one with `igris space fetch PATH`"
                );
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
        "import" => import(&registry_path, args),
        "add" => add(&registry_path, args, after),
        "resolve" => {
            let root = root(&registry_path, args)?;
            let id =
                positional(args).ok_or("space resolve needs the id of a reference or a recipe")?;
            match assets::resolve(&root, &cache_dir(&registry_path)?, &id)? {
                assets::Resolved::Cached { path, ran: true } => {
                    println!("made by its recipe: {}", path.display())
                }
                assets::Resolved::Cached { path, ran: false } => {
                    println!("already in this machine's cache: {}", path.display())
                }
                assets::Resolved::Pointer {
                    kind,
                    location,
                    here,
                } => {
                    println!("{id} lives at {location} ({kind}); Igris copies nothing");
                    match here {
                        Some(true) => println!("it is available on this machine"),
                        Some(false) => println!("it is not set on this machine"),
                        None => {}
                    }
                }
            }
            Ok(())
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
            "unknown space command `{command}`; use start, init, attach, show, check, import, add, resolve, migrate, sync, clone, fetch, or remote"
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
    space_sync::init_repo(&dir)?;
    if let Some(url) = option_value(args, "--remote") {
        space_sync::set_remote(&dir, &url)?;
    }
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

/// `igris space import DIR [--label NAME]` writes a plan; `--apply PLAN`
/// applies it as one workspace commit; `--undo LABEL` reverts it.
fn import(registry_path: &Path, args: &[String]) -> Result<(), String> {
    let state = imports_dir(registry_path)?;
    let machine = machine(registry_path);
    if let Some(plan_path) = option_value(args, "--apply") {
        let root = root(registry_path, args)?;
        let plan = imports::read_plan(Path::new(&plan_path))?;
        let applied = imports::apply(&root, registry_path, &state, &plan, &machine)?;
        for path in &applied.written {
            println!("written: {path}");
        }
        for step in &applied.checkouts {
            println!("{step}");
        }
        match &applied.commit {
            Some(commit) => println!(
                "imported as one workspace commit {}; `igris space import --undo {}` takes it back, `igris space sync` shares it",
                &commit[..commit.len().min(12)],
                plan.label
            ),
            None => println!("nothing changed"),
        }
        return Ok(());
    }
    if let Some(label) = option_value(args, "--undo") {
        let root = root(registry_path, args)?;
        let commit = imports::undo(&root, &state, &label, &machine)?;
        println!(
            "import `{label}` undone (reverted {})",
            &commit[..commit.len().min(12)]
        );
        return Ok(());
    }
    let source = positional(args)
        .ok_or("space import needs a folder to bring in, --apply PLAN, or --undo LABEL")?;
    let root = root(registry_path, args)?;
    let label = option_value(args, "--label").unwrap_or_else(|| {
        let absolute = std::path::absolute(&source).unwrap_or_else(|_| PathBuf::from(&source));
        space::slug(
            &absolute
                .file_name()
                .map(|name| name.to_string_lossy().trim_start_matches('.').to_owned())
                .unwrap_or_default(),
        )
    });
    let plan = imports::plan(&root, Path::new(&source), &label, &state)?;
    for item in &plan.items {
        let target = item
            .destination
            .as_deref()
            .map(|destination| format!(" -> {destination}"))
            .unwrap_or_default();
        let conflict = if item.conflict { " CONFLICT" } else { "" };
        println!(
            "{:>8}{conflict} {}{target} ({})",
            item.action, item.source, item.reason
        );
    }
    let path = imports::write_plan(&state, &plan)?;
    println!("plan written, nothing imported yet: {}", path.display());
    println!(
        "read it, change any action, then run `igris space import --apply {}`",
        path.display()
    );
    Ok(())
}

/// `igris space add FILE [--id ID] [--note TEXT] [--location WHERE | --recipe -- COMMAND ARGS...]`.
fn add(registry_path: &Path, args: &[String], after: &[String]) -> Result<(), String> {
    let root = root(registry_path, args)?;
    let file = positional(args).ok_or("space add needs the file to store")?;
    let recipe = args.iter().any(|arg| arg == "--recipe");
    if recipe && after.is_empty() {
        return Err(
            "--recipe needs its command after `--`, such as `--recipe -- curl -L -o model.bin URL`"
                .to_owned(),
        );
    }
    let request = assets::Request {
        id: option_value(args, "--id"),
        location: option_value(args, "--location"),
        recipe: recipe.then(|| after.to_vec()),
        note: option_value(args, "--note"),
    };
    let added = assets::add(&root, Path::new(&file), &request, &machine(registry_path))?;
    println!(
        "stored as {}: {} ({})",
        added.class, added.path, added.reason
    );
    if added.class == "recipe" {
        let id = added
            .path
            .rsplit('/')
            .next()
            .and_then(|name| name.strip_suffix(".recipe.toml"))
            .unwrap_or_default();
        println!("`igris space resolve {id}` makes it on a machine, in its cache");
    }
    if added.commit.is_none() {
        println!("it was already there; nothing changed");
    }
    Ok(())
}

/// The arguments before the first `--`, and the ones after it.
fn split_command(args: &[String]) -> (Vec<String>, &[String]) {
    match args.iter().position(|arg| arg == "--") {
        Some(index) => (args[..index].to_vec(), &args[index + 1..]),
        None => (args.to_vec(), &[]),
    }
}

/// Where references and recipes resolve: machine state, never the workspace.
fn cache_dir(registry_path: &Path) -> Result<PathBuf, String> {
    Ok(registry_path
        .parent()
        .ok_or("the registry path has no folder")?
        .join("cache"))
}

pub(super) fn imports_dir(registry_path: &Path) -> Result<PathBuf, String> {
    Ok(registry_path
        .parent()
        .ok_or("the registry path has no folder")?
        .join("imports"))
}

/// This machine's name in commit messages: the registry's machine id.
pub(super) fn machine(registry_path: &Path) -> String {
    registry::load_if_exists(registry_path)
        .ok()
        .flatten()
        .map(|registry| registry.machine.id)
        .unwrap_or_else(|| "machine".to_owned())
}

/// The first argument that is neither an option nor an option's value.
fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        match arg.as_str() {
            "--dir" | "--path" | "--remote" | "--owner" | "--kind" | "--label" | "--undo"
            | "--id" | "--location" | "--note" => skip = true,
            "--json" | "--apply" | "--recipe" => {}
            _ => return Some(arg.clone()),
        }
    }
    None
}

/// The workspace folder: `--dir`, or the one the registry names.
pub(crate) fn root(registry_path: &Path, args: &[String]) -> Result<PathBuf, String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(args: &[&str]) -> Vec<String> {
        args.iter().map(|arg| (*arg).to_owned()).collect()
    }

    #[test]
    fn a_recipe_command_keeps_its_own_options() {
        let args = strings(&[
            "model.bin",
            "--id",
            "model",
            "--recipe",
            "--",
            "curl",
            "--dir",
            "x",
            "-o",
            "model.bin",
        ]);
        let (own, command) = split_command(&args);
        assert_eq!(positional(&own).as_deref(), Some("model.bin"));
        assert_eq!(option_value(&own, "--dir"), None);
        assert_eq!(option_value(&own, "--id").as_deref(), Some("model"));
        assert_eq!(
            command,
            strings(&["curl", "--dir", "x", "-o", "model.bin"]).as_slice()
        );
        let plain = strings(&["--location", "env:TOKEN", ".env"]);
        assert_eq!(
            positional(&split_command(&plain).0).as_deref(),
            Some(".env")
        );
    }
}
