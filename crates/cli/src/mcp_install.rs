//! The workspace's MCP servers in harness configuration (spec 0018 S3):
//! `all`-scope servers in each harness's user setup, scoped servers in the
//! project MCP files of the checkouts they cover.

use harness::mcp::{self as entries, FileStep, Place, ProjectEntries, Server};
use igris::application::{mcp, registry};
use igris::domain::space::Scope;
use std::env;
use std::path::{Path, PathBuf};

use super::{harnesses, locations, option_value};

/// The workspace root, when there is one.
fn workspace(args: &[String]) -> Result<Option<PathBuf>, String> {
    if let Some(dir) = option_value(args, "--dir") {
        return Ok(Some(PathBuf::from(dir)));
    }
    let places = locations(args)?;
    Ok(registry::load_if_exists(&places.registry)?
        .and_then(|loaded| loaded.space_root().map(std::path::Path::to_path_buf)))
}

/// The workspace's `all`-scope servers; none without a workspace (their
/// entries would only fail: `igris mcp run` needs the workspace).
pub(super) fn user_servers(args: &[String]) -> Result<Vec<Server>, String> {
    let Some(root) = workspace(args)? else {
        return Ok(Vec::new());
    };
    Ok(mcp::servers(&root)?
        .into_iter()
        .filter(|(entry, _)| entry.scope.clone().unwrap_or(Scope::All) == Scope::All)
        .map(|(_, file)| Server {
            url: file.url.clone().filter(|_| !file.relayed()),
            id: file.id,
        })
        .collect())
}

/// Prints and, with `apply`, writes the scoped servers' entries in the
/// checkouts' project files; with `remove`, takes Igris's entries out.
pub(super) fn report_projects(
    args: &[String],
    exe: &str,
    apply: bool,
    remove: bool,
) -> Result<(), String> {
    let places = locations(args)?;
    let (wanted, notes) = match workspace(args)? {
        Some(root) => project_wanted(args, &root, exe)?,
        None => (Vec::new(), Vec::new()),
    };
    let planned = entries::plan_projects(&wanted, &places.state, remove)?;
    if planned.is_empty() && notes.is_empty() {
        return Ok(());
    }
    println!("== mcp servers in checkouts");
    for item in &planned {
        let path = item.path.display().to_string().replace('\\', "/");
        match (&item.step, &item.prepared) {
            (FileStep::Write, Some(prepared)) => {
                let plan = &prepared.plan;
                if plan.changes_nothing() {
                    println!("   {path}: up to date");
                } else {
                    println!("   {path}:");
                    for entry in &plan.added {
                        println!("     + {entry}");
                    }
                    for entry in &plan.removed {
                        println!("     - {entry}");
                    }
                }
                for key in &plan.kept {
                    println!("     = `{key}` is already set, not by Igris; left unchanged");
                }
            }
            (FileStep::Tracked, _) => println!(
                "   = {path}: the repository tracks it; add the servers yourself if every contributor should get them"
            ),
            (FileStep::Skipped(reason), _) => println!("   = {path}: skipped: {reason}"),
            (FileStep::Write, None) => {}
        }
    }
    for note in &notes {
        println!("   note: {note}");
    }
    if !apply {
        return Ok(());
    }
    entries::apply_projects(&planned, &places.state)?;
    let mut checkouts: Vec<&Path> = planned
        .iter()
        .filter(|item| item.created && item.path.exists())
        .map(|item| item.checkout.as_path())
        .collect();
    checkouts.sort();
    checkouts.dedup();
    for checkout in checkouts {
        let untracked = harness::skills::untracked(checkout, &places.state);
        let created: Vec<String> = planned
            .iter()
            .filter(|item| item.created && item.checkout == checkout)
            .map(|item| {
                item.path
                    .strip_prefix(checkout)
                    .unwrap_or(&item.path)
                    .to_string_lossy()
                    .replace('\\', "/")
            })
            .filter(|relative| untracked.contains(relative))
            .collect();
        if !created.is_empty() {
            println!("{}", super::skill_install::announcement(checkout, &created));
        }
    }
    Ok(())
}

/// The project files the scoped servers call for, and notes on harnesses
/// they cannot reach.
/// Brings the MCP servers of registered checkouts in step with the
/// workspace (spec 0025 R2), quietly; one line per file changed.
pub(super) fn reconcile_projects(args: &[String], exe: &str) -> Result<Vec<String>, String> {
    let places = locations(args)?;
    let Some(root) = workspace(args)? else {
        return Ok(Vec::new());
    };
    let (wanted, _) = project_wanted(args, &root, exe)?;
    let planned = entries::plan_projects(&wanted, &places.state, false)?;
    let changed = planned
        .iter()
        .filter_map(|item| match (&item.step, &item.prepared) {
            (FileStep::Write, Some(prepared)) if !prepared.plan.changes_nothing() => Some(format!(
                "checkout: {} ({} added, {} removed)",
                item.path.display().to_string().replace('\\', "/"),
                prepared.plan.added.len(),
                prepared.plan.removed.len()
            )),
            _ => None,
        })
        .collect();
    entries::apply_projects(&planned, &places.state)?;
    Ok(changed)
}

fn project_wanted(
    args: &[String],
    root: &Path,
    exe: &str,
) -> Result<(Vec<ProjectEntries>, Vec<String>), String> {
    let places = locations(args)?;
    let Some(loaded) = registry::load_if_exists(&places.registry)? else {
        return Ok((Vec::new(), Vec::new()));
    };
    let scoped: Vec<(Scope, Server)> = mcp::servers(root)?
        .into_iter()
        .filter_map(|(entry, file)| {
            let scope = entry.scope.unwrap_or(Scope::All);
            (scope != Scope::All).then_some((
                scope,
                Server {
                    url: file.url.clone().filter(|_| !file.relayed()),
                    id: file.id,
                },
            ))
        })
        .collect();
    let home = option_value(args, "--home")
        .map(|home| {
            std::path::absolute(&home).map_err(|error| format!("cannot resolve {home}: {error}"))
        })
        .transpose()?;
    let chosen = super::setup::chosen_harnesses(args)?;
    let mut wanted = Vec::new();
    let mut notes = Vec::new();
    for project in &loaded.projects {
        let servers: Vec<Server> = scoped
            .iter()
            .filter(|(scope, _)| igris::application::context::covers(scope, project))
            .map(|(_, server)| server.clone())
            .collect();
        if servers.is_empty() {
            continue;
        }
        let checkout = Path::new(&project.path);
        for known in harnesses::ALL.iter() {
            let Some(format) = known.mcp else {
                continue;
            };
            let config = known.config_dir(home.as_deref(), &|name| env::var(name).ok())?;
            if !config.exists() && !chosen.iter().any(|name| name == known.name) {
                continue;
            }
            match entries::project_entries(
                &format,
                known.name,
                exe,
                checkout,
                Place::Project(&project.id),
                &servers,
            ) {
                Some(found) => wanted.push(found),
                None => notes.push(format!(
                    "{} reads no project MCP file: the servers of project {} do not reach it",
                    known.name, project.id
                )),
            }
        }
    }
    // The context folders of the workspace (spec 0027 C2) get the same
    // files, for this machine only: kept out of the workspace's Git.
    for place in igris::application::context::context_places(root)? {
        let servers: Vec<Server> = scoped
            .iter()
            .filter(|(scope, _)| igris::application::context::covers(scope, &place))
            .map(|(_, server)| server.clone())
            .collect();
        if servers.is_empty() {
            continue;
        }
        let folder = Path::new(&place.path);
        for known in harnesses::ALL.iter() {
            let Some(format) = known.mcp else {
                continue;
            };
            let config = known.config_dir(home.as_deref(), &|name| env::var(name).ok())?;
            if !config.exists() && !chosen.iter().any(|name| name == known.name) {
                continue;
            }
            let place = Place::Context {
                id: &place.organization,
                folder,
            };
            if let Some(found) =
                entries::project_entries(&format, known.name, exe, root, place, &servers)
            {
                wanted.push(found);
            }
        }
    }
    notes.sort();
    notes.dedup();
    Ok((wanted, notes))
}

#[cfg(test)]
mod tests;
