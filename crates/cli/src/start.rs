//! `igris space start`: the workspace's first run (spec 0008 W4). Every
//! step can be given as an option or skipped; in a terminal Igris asks for
//! the steps the options leave out.

use igris::application::start::{self, Action};
use igris::application::{imports, registry, space, space_sync};
use igris::domain::space::{MARKER, WorkspaceKind};
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::option_value;

/// How deep Igris looks for checkouts under each folder given.
const DEPTH: usize = 3;

pub(crate) fn run(registry_path: &Path, args: &[String]) -> Result<(), String> {
    let interactive = std::io::stdin().is_terminal() && !flag(args, "--yes");
    if !registry_path.is_file() {
        registry::create(registry_path)?;
        println!("registry created: {}", registry_path.display());
    }
    let root = workspace(registry_path, args, interactive)?;

    let mut contexts = values(args, "--context");
    let mut organizations = values(args, "--organization");
    if interactive && contexts.is_empty() && kind(&root) == Some(WorkspaceKind::Personal) {
        contexts = list(&ask(
            "Contexts you work in, besides personal (a company, a client: NAME or NAME:KIND, comma-separated, empty to skip): ",
        )?);
        organizations = list(&ask(
            "Organizations you work with (comma-separated, empty to skip): ",
        )?);
    }
    let mut changed = false;
    for context in &contexts {
        let (name, kind) = parse_context(context);
        match start::ensure_context(&root, name, kind)? {
            (id, true) => {
                changed = true;
                println!("context added: {id} ({kind})");
            }
            (id, false) => println!("context kept: {id} ({kind}) is already in the workspace"),
        }
    }
    for organization in &organizations {
        match start::ensure_organization(&root, organization)? {
            (id, true) => {
                changed = true;
                println!("organization added: {id}");
            }
            (id, false) => println!("organization kept: {id} is already in the workspace"),
        }
    }

    let mut folders = values(args, "--projects");
    if interactive && folders.is_empty() {
        folders = list(&ask(
            "Folders that hold your checkouts (comma-separated, empty to skip): ",
        )?);
    }
    if !folders.is_empty() {
        changed |= projects(registry_path, &root, &folders, args, interactive)?;
    }

    let mut sources = values(args, "--import");
    if interactive && sources.is_empty() {
        sources = list(&ask(
            "Folders to bring in (notes, an old workbench; comma-separated, empty to skip): ",
        )?);
    }
    for source in &sources {
        plan_import(registry_path, &root, source)?;
    }

    if changed && space_sync_ready(&root) {
        let report = space_sync::sync(&root, &machine(registry_path))?;
        if report.pushed {
            println!("the workspace is synced with its remote");
        }
        for note in &report.notes {
            println!("{note}");
        }
    }
    println!(
        "next: `igris setup` connects your harnesses; `igris space show` sums up the workspace"
    );
    Ok(())
}

/// The workspace this machine uses: the registry's, one joined from a
/// remote, or a new one.
fn workspace(registry_path: &Path, args: &[String], interactive: bool) -> Result<PathBuf, String> {
    if let Some(workspace) = registry::load(registry_path)?.workspace
        && Path::new(&workspace.path).join(MARKER).is_file()
    {
        println!("workspace: {}", workspace.path);
        return Ok(PathBuf::from(workspace.path));
    }
    let dir = match option_value(args, "--dir") {
        Some(dir) => PathBuf::from(dir),
        None => registry_path
            .parent()
            .ok_or("the registry path has no folder")?
            .join("workspace"),
    };
    let mut join = option_value(args, "--join");
    if join.is_none() && interactive && option_value(args, "--owner").is_none() {
        let url = ask(
            "Already have a workspace on another machine? Its remote URL (empty to create one): ",
        )?;
        join = (!url.is_empty()).then_some(url);
    }
    if let Some(url) = join {
        space_sync::clone(&url, &dir)?;
        registry::attach_workspace(registry_path, &dir, Some(&url))?;
        println!("workspace joined: {}", dir.display());
        return Ok(dir);
    }

    let kind = match option_value(args, "--kind") {
        Some(kind) => kind,
        // A name given with --owner says enough: personal unless --kind.
        None if interactive && option_value(args, "--owner").is_none() => super::prompt::select(
            "Whose workspace is it?",
            vec!["personal".to_owned(), "organization".to_owned()],
        )?,
        None => String::new(),
    };
    let kind = match kind.as_str() {
        "" | "personal" => WorkspaceKind::Personal,
        "organization" => WorkspaceKind::Organization,
        other => {
            return Err(format!(
                "unknown kind `{other}`; use personal or organization"
            ));
        }
    };
    let owner = match option_value(args, "--owner") {
        Some(owner) => owner,
        None if interactive => super::prompt::text("Your name, or the organization's:", None)?,
        None => {
            return Err(
                "space start needs --join URL, or --owner NAME to create a workspace".to_owned(),
            );
        }
    };
    space::init(&dir, kind, &owner)?;
    space_sync::init_repo(&dir)?;
    println!("workspace created: {}", dir.display());

    let remote = match (
        option_value(args, "--remote"),
        option_value(args, "--create"),
    ) {
        (Some(url), _) => Some(url),
        (None, Some(host)) => Some(create_remote(&host, &dir, args)?),
        (None, None) if interactive && !flag(args, "--local") => {
            let url = ask(
                "A private Git repository to sync it to your other machines (URL, empty to stay local): ",
            )?;
            (!url.is_empty()).then_some(url)
        }
        _ => None,
    };
    if let Some(url) = &remote {
        space_sync::set_remote(&dir, url)?;
    }
    registry::attach_workspace(registry_path, &dir, remote.as_deref())?;
    if remote.is_some() {
        let report = space_sync::sync(&dir, &machine(registry_path))?;
        if report.pushed {
            println!(
                "the workspace is on its remote: another machine joins with `igris space start --join URL`"
            );
        }
    } else {
        println!(
            "the workspace stays on this machine; add a remote later with `igris space remote URL`"
        );
    }
    Ok(dir)
}

/// Writes an import plan for `source`; applying it stays the person's act.
fn plan_import(registry_path: &Path, root: &Path, source: &str) -> Result<(), String> {
    let folder = std::path::absolute(source).map_err(|error| error.to_string())?;
    let label = space::slug(
        &folder
            .file_name()
            .map(|name| name.to_string_lossy().trim_start_matches('.').to_owned())
            .unwrap_or_default(),
    );
    let plan = imports::plan(
        root,
        &folder,
        &label,
        &super::space::imports_dir(registry_path)?,
    )?;
    let path = imports::write_plan(&super::space::imports_dir(registry_path)?, &plan)?;
    let files = plan
        .items
        .iter()
        .filter(|item| item.class == "as-is")
        .count();
    let never = plan
        .items
        .iter()
        .filter(|item| item.class == "never")
        .count();
    println!(
        "import plan for {source}: {files} file(s) to bring in, {never} never stored; nothing imported yet"
    );
    println!(
        "read {}, then run `igris space import --apply {}`",
        path.display(),
        path.display()
    );
    Ok(())
}

/// Creates a private repository with the forge's own CLI, logged in by the
/// person; Igris keeps no token.
fn create_remote(host: &str, dir: &Path, args: &[String]) -> Result<String, String> {
    let name = option_value(args, "--name").unwrap_or_else(|| "igris-workspace".to_owned());
    if host != "github" {
        return Err(format!(
            "Igris creates the repository with GitHub's `gh` only; create a private repository on {host} yourself and pass --remote URL"
        ));
    }
    let output = Command::new("gh")
        .args(["repo", "create", &name, "--private"])
        .current_dir(dir)
        .output()
        .map_err(|error| format!("cannot run gh (install it and run `gh auth login`): {error}"))?;
    if !output.status.success() {
        return Err(format!(
            "gh repo create failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let url = String::from_utf8_lossy(&output.stdout)
        .split_whitespace()
        .find(|word| word.starts_with("https://"))
        .map(|url| format!("{}.git", url.trim_end_matches('/')))
        .ok_or("gh did not print the new repository's URL")?;
    println!("private repository created: {url}");
    Ok(url)
}

/// Finds the checkouts under `folders`, shows what Igris proposes, and
/// applies it with --yes or the person's agreement. Returns whether the
/// workspace changed.
fn projects(
    registry_path: &Path,
    root: &Path,
    folders: &[String],
    args: &[String],
    interactive: bool,
) -> Result<bool, String> {
    let found = start::find_repos(folders, DEPTH);
    let checkouts = registry::load(registry_path)?.checkouts;
    let proposals = start::propose(root, &found, &checkouts)?;
    let mut useful = 0;
    for proposal in &proposals {
        match &proposal.action {
            Action::Join { project } => {
                useful += 1;
                println!("found `{project}` at {}", proposal.path);
            }
            Action::Create {
                project,
                owner,
                guessed,
            } => {
                useful += 1;
                let note = if *guessed {
                    " (guessed: edit its file to move it)"
                } else {
                    ""
                };
                println!(
                    "new project `{project}` under {owner}{note}: {}",
                    proposal.path
                );
            }
            Action::Skip(reason) => println!("skipped {}: {reason}", proposal.path),
        }
    }
    if useful == 0 {
        println!("no checkout to add");
        return Ok(false);
    }
    let agreed =
        flag(args, "--yes") || (interactive && super::prompt::confirm("Record these?", true)?);
    if !agreed {
        println!("nothing recorded; run again with --yes to record them");
        return Ok(false);
    }
    let applied = start::apply(root, registry_path, &proposals)?;
    println!("{} step(s) done", applied.steps.len());
    // A checkout's `.igris/` may name an organization node: ask once.
    for proposal in &proposals {
        if !matches!(proposal.action, Action::Skip(_)) {
            super::project::first_contact(registry_path, Path::new(&proposal.path), interactive)?;
        }
    }
    Ok(proposals
        .iter()
        .any(|proposal| matches!(proposal.action, Action::Create { .. })))
}

fn space_sync_ready(root: &Path) -> bool {
    root.join(".git").exists()
        && Command::new("git")
            .arg("-C")
            .arg(root)
            .args(["remote", "get-url", "origin"])
            .output()
            .is_ok_and(|output| output.status.success())
}

fn kind(root: &Path) -> Option<WorkspaceKind> {
    space::scan(root).ok().and_then(|scan| scan.kind)
}

fn machine(registry_path: &Path) -> String {
    registry::load_if_exists(registry_path)
        .ok()
        .flatten()
        .map(|registry| registry.machine.id)
        .unwrap_or_else(|| "machine".to_owned())
}

/// `NAME:KIND`, or `NAME` for a context of kind other.
fn parse_context(text: &str) -> (&str, &str) {
    match text.rsplit_once(':') {
        Some((name, kind)) if start::CONTEXT_KINDS.contains(&kind.trim()) => {
            (name.trim(), kind.trim())
        }
        _ => (text.trim(), "other"),
    }
}

fn flag(args: &[String], name: &str) -> bool {
    args.iter().any(|arg| arg == name)
}

/// Every value of a repeatable option.
fn values(args: &[String], option: &str) -> Vec<String> {
    args.windows(2)
        .filter(|pair| pair[0] == option)
        .map(|pair| pair[1].clone())
        .collect()
}

fn list(text: &str) -> Vec<String> {
    text.split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_owned)
        .collect()
}

pub(crate) fn ask(question: &str) -> Result<String, String> {
    print!("{question}");
    std::io::stdout()
        .flush()
        .map_err(|error| error.to_string())?;
    let mut answer = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut answer)
        .map_err(|error| error.to_string())?;
    Ok(answer.trim().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_context_names_its_kind_after_a_colon() {
        assert_eq!(parse_context("Gurren:employer"), ("Gurren", "employer"));
        assert_eq!(parse_context("Side project"), ("Side project", "other"));
        assert_eq!(parse_context("Odd: name"), ("Odd: name", "other"));
        let args: Vec<String> = ["--context", "a", "--projects", "d", "--context", "b"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(values(&args, "--context"), ["a", "b"]);
    }
}
