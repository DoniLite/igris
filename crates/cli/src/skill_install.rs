//! `igris skill sync`: installs workspace skills into the harnesses'
//! skill folders, by scope (spec 0018 S2): `all` into each harness's user
//! folder, a narrower scope into the project folders of the checkouts it
//! covers. `igris setup` runs the same step.

use harness::doctor::{Finding, Severity};
use harness::skills::{self, Planned, Step, Wanted};
use igris::application::registry;
use igris::application::skills::{Target, placements};
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{harnesses, locations, option_value};

pub(super) fn sync(args: &[String]) -> Result<(), String> {
    let places = locations(args)?;
    for (option, hidden) in [("--hide", true), ("--unhide", false)] {
        if args.iter().any(|arg| arg == option) {
            let checkout = option_value(args, option)
                .filter(|value| !value.starts_with("--"))
                .ok_or_else(|| format!("{option} needs a checkout folder"))?;
            let checkout = std::path::absolute(&checkout)
                .map_err(|error| format!("cannot resolve {checkout}: {error}"))?;
            let lines = skills::hide(&checkout, &places.state, hidden)?;
            let verb = if hidden { "hidden" } else { "shown" };
            println!(
                "Igris's skill folders in {} are {verb} from Git{}",
                shown(&checkout),
                if lines.is_empty() {
                    String::new()
                } else {
                    format!(" ({})", lines.join(", "))
                }
            );
            return Ok(());
        }
    }
    let apply = args.iter().any(|arg| arg == "--apply");
    report(args, apply, false)?;
    if !apply {
        println!("\nPreview only. Run again with --apply to write these changes.");
    }
    Ok(())
}

/// Prints and, with `apply`, carries out the skill installation; with
/// `remove`, takes out every copy Igris owns instead. Used by `igris
/// setup` too.
pub(super) fn report(args: &[String], apply: bool, remove: bool) -> Result<(), String> {
    let places = locations(args)?;
    let force = args.iter().any(|arg| arg == "--force");
    let (planned, notes, root) = if remove {
        (skills::plan(&[], &places.state, false)?, Vec::new(), None)
    } else {
        let (wanted, notes, root) = wanted(args)?;
        if root.is_none() {
            // Without a workspace nothing is wanted, and nothing is removed.
            println!("== skills\n   no workspace: nothing to install");
            return Ok(());
        }
        (skills::plan(&wanted, &places.state, force)?, notes, root)
    };
    print!("{}", plan_text(&planned));
    for note in &notes {
        println!("   note: {note}");
    }
    let (commands_wanted, command_notes) = match &root {
        Some(root) => command_wanted(args, root)?,
        None => (Vec::new(), Vec::new()),
    };
    let commands_planned = harness::commands::plan(&commands_wanted, &places.state)?;
    print!("{}", command_text(&commands_planned));
    for note in &command_notes {
        println!("   note: {note}");
    }
    if !apply {
        return Ok(());
    }
    skills::apply(&planned, &places.state)?;
    harness::commands::apply(&commands_planned, &places.state)?;
    if let Some(root) = root {
        let mut state = skills::load(&places.state)?;
        state.synced = workspace_head(&root);
        skills::save(&places.state, &state)?;
    }
    let mut checkouts: Vec<&Path> = planned
        .iter()
        .filter_map(|item| item.checkout.as_deref())
        .collect();
    checkouts.sort();
    checkouts.dedup();
    for checkout in checkouts {
        let added = skills::untracked(checkout, &places.state);
        if !added.is_empty() {
            println!("{}", announcement(checkout, &added));
        }
    }
    Ok(())
}

/// The plan for `args`, as `report` would carry it out.
#[cfg(test)]
fn plan_for(args: &[String]) -> Result<Vec<Planned>, String> {
    let places = locations(args)?;
    let (wanted, _, _) = wanted(args)?;
    skills::plan(&wanted, &places.state, false)
}

/// The skill step of a reconcile (spec 0025 R2, 0029 O1): once skills
/// were installed on this machine, keeps them in step, an organization's
/// shared skills included; edited copies are kept. The copies changed.
pub(super) fn reconcile(args: &[String]) -> Result<Vec<String>, String> {
    let places = locations(args)?;
    if !skills::state_path(&places.state).exists() {
        return Ok(Vec::new());
    }
    let (wanted, _, root) = wanted(args)?;
    if root.is_none() {
        return Ok(Vec::new());
    }
    let planned = skills::plan(&wanted, &places.state, false)?;
    let changed: Vec<String> = planned
        .iter()
        .filter_map(|item| {
            let verb = match item.step {
                Step::Install => "installed",
                Step::Update => "updated",
                Step::Remove => "removed",
                _ => return None,
            };
            Some(format!(
                "skill {}: {verb} in {}",
                item.name,
                shown(&item.dir)
            ))
        })
        .collect();
    if !changed.is_empty() {
        skills::apply(&planned, &places.state)?;
    }
    Ok(changed)
}

/// The copies the workspace's skills call for on this machine, notes on
/// what cannot be installed, and the workspace root (none without a
/// workspace).
type Found = (Vec<Wanted>, Vec<String>, Option<PathBuf>);

fn wanted(args: &[String]) -> Result<Found, String> {
    let places = locations(args)?;
    let Some(loaded) = registry::load_if_exists(&places.registry)? else {
        return Ok((Vec::new(), Vec::new(), None));
    };
    let root = match option_value(args, "--dir") {
        Some(dir) => PathBuf::from(dir),
        None => match loaded.space_root() {
            Some(root) => root.to_path_buf(),
            None => return Ok((Vec::new(), Vec::new(), None)),
        },
    };
    // Recorded copies must name the same folder from any directory.
    let home = option_value(args, "--home")
        .map(|home| {
            std::path::absolute(&home).map_err(|error| format!("cannot resolve {home}: {error}"))
        })
        .transpose()?;
    let chosen = super::setup::chosen_harnesses(args)?;
    let mut user_dirs = Vec::new();
    let mut project_folders: Vec<&str> = Vec::new();
    let mut without_projects = Vec::new();
    // Every harness set up on this machine, plus those named: naming one
    // never drops another's copies.
    for known in harnesses::ALL.iter() {
        let Some(folders) = known.skills else {
            continue;
        };
        let config = known.config_dir(home.as_deref(), &|name| env::var(name).ok())?;
        if !config.exists() && !chosen.iter().any(|name| name == known.name) {
            continue;
        }
        user_dirs.extend(known.user_skills_dir(&config));
        match folders.project {
            Some(folder) if !project_folders.contains(&folder) => project_folders.push(folder),
            Some(_) => {}
            None => without_projects.push(known.name),
        }
    }
    let mut wanted = Vec::new();
    let mut notes = Vec::new();
    for placement in placements(&root, &loaded.projects)? {
        match &placement.target {
            Target::User => {
                for dir in &user_dirs {
                    wanted.push(Wanted {
                        name: placement.name.clone(),
                        source: placement.source.clone(),
                        dir: dir.join(&placement.name),
                        checkout: None,
                    });
                }
            }
            Target::Checkout { project, path } => {
                for folder in &project_folders {
                    wanted.push(Wanted {
                        name: placement.name.clone(),
                        source: placement.source.clone(),
                        dir: path.join(folder).join(&placement.name),
                        checkout: Some(path.clone()),
                    });
                }
                for name in &without_projects {
                    notes.push(format!(
                        "{name} reads no project skills folder: skill {} (project {project}) does not reach it",
                        placement.name
                    ));
                }
            }
        }
    }
    // An organization's shared skills go to the checkouts of the projects
    // its shares serve, never to a user folder (spec 0029 O1).
    let own: Vec<String> = igris::application::skills::list(&root)
        .unwrap_or_default()
        .into_iter()
        .map(|skill| skill.name)
        .collect();
    for project in &loaded.projects {
        let checkout = PathBuf::from(&project.path);
        let Some(shared) = ::daemon::peer::shared_skills(&places.registry, &checkout) else {
            continue;
        };
        let shared = match shared {
            Ok(shared) => shared,
            Err(note) => {
                notes.push(format!("project {}: {note}", project.id));
                continue;
            }
        };
        notes.extend(
            shared
                .notes
                .iter()
                .map(|note| format!("project {}: {note}", project.id)),
        );
        wanted.extend(shared_wanted(&shared, &checkout, &project_folders, &own));
    }
    notes.dedup();
    Ok((wanted, notes, Some(root)))
}

/// The copies an organization's shared skills call for in `checkout`: its
/// harnesses' project folders only.
fn shared_wanted(
    shared: &::daemon::peer::SharedSkills,
    checkout: &Path,
    project_folders: &[&str],
    own: &[String],
) -> Vec<Wanted> {
    let mut wanted = Vec::new();
    for (name, source) in &shared.skills {
        let installed = installed_name(&shared.organization, name, own);
        for folder in project_folders {
            wanted.push(Wanted {
                name: installed.clone(),
                source: source.clone(),
                dir: checkout.join(folder).join(&installed),
                checkout: Some(checkout.to_path_buf()),
            });
        }
    }
    wanted
}

/// The name a shared skill is installed under: its own, or
/// `<organization>-<name>` when one of the person's skills has it.
fn installed_name(organization: &str, name: &str, own: &[String]) -> String {
    if own.iter().any(|mine| mine == name) {
        format!("{organization}-{name}")
    } else {
        name.to_owned()
    }
}

/// The doctor group of skill installs.
pub(super) const DOCTOR_GROUP: &str = "skills";

/// What `igris doctor` reports about skill installs: copies current,
/// missing, out of date, or edited, untracked additions in checkouts, and
/// whether the last install followed the workspace's latest commit. Never
/// a problem: Igris installs again at the next sync.
pub(super) fn findings(args: &[String]) -> Result<Vec<Finding>, String> {
    let places = locations(args)?;
    let (wanted, _, root) = wanted(args)?;
    let Some(root) = root else {
        return Ok(Vec::new());
    };
    let finding = |severity, message: String| Finding {
        severity,
        project: DOCTOR_GROUP.to_owned(),
        harness: None,
        message,
    };
    let planned = skills::plan(&wanted, &places.state, false)?;
    let count = |step: &Step| planned.iter().filter(|item| item.step == *step).count();
    let mut found = vec![finding(
        Severity::Ok,
        format!("{} skill copies installed and current", count(&Step::Keep)),
    )];
    for (step, what) in [
        (Step::Install, "not installed yet"),
        (Step::Update, "behind the workspace"),
        (Step::Remove, "no longer wanted"),
    ] {
        let n = count(&step);
        if n > 0 {
            found.push(finding(
                Severity::Notice,
                format!("{n} skill copies {what}: run igris skill sync --apply"),
            ));
        }
    }
    for item in &planned {
        if item.step == Step::Edited {
            found.push(finding(
                Severity::Notice,
                format!(
                    "{}: edited here; move the change into the workspace, or igris skill sync --apply --force",
                    shown(&item.dir)
                ),
            ));
        }
    }
    let state = skills::load(&places.state)?;
    if !state.installed.is_empty() && state.synced != workspace_head(&root) {
        found.push(finding(
            Severity::Notice,
            "the workspace changed since skills were last installed: run igris skill sync --apply"
                .to_owned(),
        ));
    }
    let mut checkouts: Vec<&Path> = state
        .installed
        .iter()
        .filter_map(|known| known.checkout.as_deref())
        .collect();
    checkouts.sort();
    checkouts.dedup();
    for checkout in checkouts {
        let added = skills::untracked(checkout, &places.state);
        if !added.is_empty() {
            found.push(finding(
                Severity::Notice,
                announcement(checkout, &added)
                    .trim()
                    .replace("\n     ", "; "),
            ));
        }
    }
    Ok(found)
}

fn workspace_head(root: &Path) -> Option<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

/// One line per planned copy that is not simply current.
fn plan_text(planned: &[Planned]) -> String {
    let mut text = String::from("== skills\n");
    let mut current = 0;
    for item in planned {
        let dir = shown(&item.dir);
        let line = match &item.step {
            Step::Install => format!("+ {dir}"),
            Step::Update => format!("~ {dir}"),
            Step::Remove => format!("- {dir}"),
            Step::Keep => {
                current += 1;
                continue;
            }
            Step::Edited => format!(
                "! {dir}: edited here; move the change into the workspace, or pass --force to replace it"
            ),
            Step::Foreign => format!("= {dir}: not Igris's; left alone"),
            Step::Tracked => format!("= {dir}: the repository tracks it; left alone"),
            Step::Released => format!("released {dir}: committed by you, now yours"),
            Step::Skipped(reason) => format!("= {dir}: skipped: {reason}"),
        };
        text.push_str(&format!("   {line}\n"));
    }
    if current > 0 {
        text.push_str(&format!("   {current} up to date\n"));
    }
    if planned.is_empty() {
        text.push_str("   nothing to install\n");
    }
    text
}

/// The `/` command files the workspace's skills call for (spec 0025 R5):
/// in each harness that offers commands from a folder but not skills, one
/// per skill of scope `all` named by its `command`, never over one of the
/// harness's built-in commands.
fn command_wanted(
    args: &[String],
    root: &Path,
) -> Result<(Vec<harness::commands::Wanted>, Vec<String>), String> {
    let home = option_value(args, "--home")
        .map(|home| {
            std::path::absolute(&home).map_err(|error| format!("cannot resolve {home}: {error}"))
        })
        .transpose()?;
    let chosen = super::setup::chosen_harnesses(args)?;
    let skills = igris::application::skills::list(root)?;
    let mut wanted = Vec::new();
    let mut notes = Vec::new();
    for known in harnesses::ALL.iter() {
        let Some(commands) = known.skill_commands else {
            continue;
        };
        let config = known.config_dir(home.as_deref(), &|name| env::var(name).ok())?;
        if !config.exists() && !chosen.iter().any(|name| name == known.name) {
            continue;
        }
        for skill in &skills {
            let Some(command) = &skill.command else {
                continue;
            };
            if skill.scope != igris::domain::space::Scope::All {
                continue;
            }
            if commands.builtin.contains(&command.as_str()) {
                notes.push(format!(
                    "skill {} is not offered as /{command} in {}: a built-in command has that name; set `command = \"another-name\"` in its skill.toml",
                    skill.name, known.name
                ));
                continue;
            }
            wanted.push(harness::commands::Wanted {
                path: config.join(commands.folder).join(format!("{command}.md")),
                text: command_file(&skill.name, &skill.description),
            });
        }
    }
    Ok((wanted, notes))
}

/// A command that has the agent load and follow skill `name`.
fn command_file(name: &str, description: &str) -> String {
    let summary: String = description
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(200)
        .collect();
    format!(
        "---\ndescription: {}\n---\n<!-- Written by Igris for the `{name}` skill: `igris skill sync` keeps it in step, `igris setup --remove` takes it out. -->\n\nLoad the `{name}` skill and follow it for this request: $ARGUMENTS\n",
        serde_json::to_string(&summary).unwrap_or_default()
    )
}

fn command_text(planned: &[harness::commands::Planned]) -> String {
    use harness::commands::Step;
    let mut text = String::new();
    for item in planned {
        let path = shown(&item.path);
        let line = match item.step {
            Step::Write => format!("+ {path}"),
            Step::Remove => format!("- {path}"),
            Step::Keep => continue,
            Step::Clash => format!("= {path}: a command of that name is not Igris's; left alone"),
            Step::Edited => format!("= {path}: edited here; yours now, left alone"),
        };
        text.push_str(&format!("   {line}\n"));
    }
    if !text.is_empty() {
        text.insert_str(0, "== skill commands\n");
    }
    text
}

/// A path as Igris prints paths: with `/`.
fn shown(path: &Path) -> String {
    path.display().to_string().replace('\\', "/")
}

/// What to tell the person about Igris's new folders in a checkout.
pub(super) fn announcement(checkout: &Path, added: &[String]) -> String {
    format!(
        "   added in {}, not tracked by Git: {}\n     commit them, add them to .gitignore, or run igris skill sync --hide {}",
        shown(checkout),
        added.join(", "),
        shown(checkout)
    )
}

#[cfg(test)]
mod tests;
