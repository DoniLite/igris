//! `igris kit new|list|show|call|accept|clean`: kits in the workspace and
//! in the current project (spec 0009).

use igris::application::kits;
use igris::domain::kit::RuntimeKind;
use std::path::{Path, PathBuf};

use super::{option_value, parse_path};

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let as_json = args.iter().any(|arg| arg == "--json");
    match command {
        "new" => {
            let name = positional(args)
                .ok_or("usage: igris kit new NAME [--runtime mise|none|docker] [--dir DIR]")?;
            let runtime = option_value(args, "--runtime").unwrap_or_else(|| "mise".to_owned());
            let root = super::space::root(&registry_path, args)?;
            let dir = kits::new(&root, &name, RuntimeKind::parse(&runtime)?)?;
            println!("kit created: {}", dir.display());
            println!("edit its kit.toml and script, then check it with `igris kit show {name}`");
            Ok(())
        }
        "list" => {
            let (root, checkout) = places(&registry_path, args)?;
            let mut found = kits::list(root.as_deref(), checkout.as_deref());
            if let Some(checkout) = &checkout {
                let shared = daemon::kits::shared_summaries(&registry_path, checkout, &found);
                found.extend(shared);
            }
            let added = daemon::kits::added_summaries(&registry_path, &found);
            found.extend(added);
            if as_json {
                return print_json(serde_json::to_string_pretty(&found));
            }
            if found.is_empty() {
                println!("no kits; start one with `igris kit new NAME`");
            }
            for kit in found {
                let runtime = kit.runtime.map(RuntimeKind::name).unwrap_or("?");
                let standing = match &kit.standing {
                    Some(standing) => format!(
                        ", {}",
                        serde_json::to_value(standing)
                            .ok()
                            .and_then(|value| value.as_str().map(str::to_owned))
                            .unwrap_or_default()
                    ),
                    None => String::new(),
                };
                let remote = if kit.here { "" } else { ", on the remote" };
                println!(
                    "{} {} ({}, {runtime}{standing}{remote}): {}",
                    kit.name,
                    kit.version.as_deref().unwrap_or("?"),
                    kit.origin,
                    kit.description.as_deref().unwrap_or("")
                );
                if let Some(shared_by) = &kit.shared_by {
                    println!("  from {shared_by}");
                }
                for function in &kit.functions {
                    println!("  {}: {}", function.name, function.description);
                }
                for problem in &kit.problems {
                    println!("  problem: {problem}");
                }
            }
            Ok(())
        }
        "show" => {
            let name = positional(args).ok_or("usage: igris kit show NAME [--json] [--dir DIR]")?;
            let (root, checkout) = places(&registry_path, args)?;
            let detail = kits::show(&name, root.as_deref(), checkout.as_deref())?;
            if as_json {
                return print_json(serde_json::to_string_pretty(&detail));
            }
            println!("{name} ({}) at {}", detail.origin, detail.path.display());
            println!(
                "digest {}",
                detail.digest.as_deref().unwrap_or("unavailable")
            );
            if let Some(manifest) = &detail.manifest {
                println!(
                    "version {}, runtime {}",
                    manifest.version,
                    manifest.runtime.kind.name()
                );
                for function in &manifest.functions {
                    println!(
                        "  {} ({} s): {}",
                        function.name, function.time_limit, function.description
                    );
                }
            }
            for problem in &detail.problems {
                println!("problem: {problem}");
            }
            Ok(())
        }
        "call" => {
            let words = positionals(args);
            let [name, function] = words.as_slice() else {
                return Err("usage: igris kit call NAME FUNCTION [--args JSON]".to_owned());
            };
            let arguments = match option_value(args, "--args") {
                Some(text) => serde_json::from_str(&text)
                    .map_err(|problem| format!("--args is not JSON: {problem}"))?,
                None => serde_json::json!({}),
            };
            let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
            // A kit calling a kit passes its chain on, so loops end.
            let chain = std::env::var("IGRIS_CALL").unwrap_or_default();
            // A kit from someone else calls kits from its own source only.
            let source = std::env::var("IGRIS_KIT_SOURCE").unwrap_or_default();
            // The secrets a kit lists follow the caller's place: its
            // project, its context folder, or the task it runs in.
            let keystore = igris::adapters::keystore::Os::for_registry(&registry_path);
            let state = super::locations(args)?.state;
            let secrets = daemon::kits::KitSecrets {
                keystore: &keystore,
                state: &state,
                place: super::secret::project_here(&registry_path, args)?,
            };
            let answer = daemon::kits::invoke(
                &registry_path,
                name,
                function,
                &arguments,
                &daemon::kits::Caller {
                    cwd: &cwd,
                    chain: &chain,
                    source: &source,
                    secrets: Some(&secrets),
                },
            )?;
            if as_json {
                return print_json(serde_json::to_string_pretty(&answer));
            }
            print!("{}", answer.output);
            if answer.truncated {
                eprintln!("(output cut at its limit)");
            }
            if answer.timed_out {
                return Err(format!("kit `{name}` ran past its time limit"));
            }
            match answer.exit_code {
                Some(0) => Ok(()),
                code => Err(format!(
                    "kit `{name}` failed ({}); its errors are in calls.log",
                    code.map_or("no exit code".to_owned(), |code| format!("exit {code}"))
                )),
            }
        }
        "publish" => {
            let name = positional(args).ok_or("usage: igris kit publish NAME")?;
            let (root, machine) = workspace_and_machine(&registry_path, args)?;
            let session = std::env::var("IGRIS_TASK_ID").ok();
            let publication = igris::application::kit_versions::publish(
                &root,
                &name,
                &machine,
                session.as_deref(),
            )?;
            if publication.new {
                println!(
                    "published {name} {} ({})",
                    publication.published.version, publication.published.digest
                );
            }
            for note in publication.notes {
                println!("note: {note}");
            }
            Ok(())
        }
        "revoke" => {
            let name = positional(args).ok_or("usage: igris kit revoke NAME [--version V]")?;
            let (root, machine) = workspace_and_machine(&registry_path, args)?;
            let version = option_value(args, "--version");
            let (revoked, notes) = igris::application::kit_versions::revoke(
                &root,
                &name,
                version.as_deref(),
                &machine,
            )?;
            for item in &revoked {
                let _ =
                    daemon::kits::clean_version(&kit_cache(&registry_path), &name, &item.digest);
                println!(
                    "revoked {name} {}; machines refuse it after their next fetch",
                    item.version
                );
            }
            for note in notes {
                println!("note: {note}");
            }
            Ok(())
        }
        "accept" => {
            let name = positional(args).ok_or("usage: igris kit accept NAME")?;
            accept(&registry_path, args, &name)
        }
        "add" => {
            let words = positionals(args);
            let [url, kit] = words.as_slice() else {
                return Err(
                    "usage: igris kit add URL NAME [--version V] [--as ALIAS]: a kit published in the workspace at URL"
                        .to_owned(),
                );
            };
            let version = option_value(args, "--version");
            let alias = option_value(args, "--as");
            let added = igris::application::kit_sources::add(
                &registry_path,
                &kit_cache(&registry_path),
                url,
                kit,
                version.as_deref(),
                alias.as_deref(),
            )?;
            println!(
                "added {} {} from {url}, published by {} at {}",
                added.name, added.version, added.publisher, added.at
            );
            println!("digest {}", added.digest);
            println!(
                "it runs once a person accepts this version: `igris kit accept {}` in a terminal",
                added.name
            );
            Ok(())
        }
        "remove" => {
            let name = positional(args).ok_or("usage: igris kit remove NAME")?;
            let removed = igris::application::kit_sources::remove(
                &registry_path,
                &kit_cache(&registry_path),
                &name,
            )?;
            let _ = daemon::kits::clean(&kit_cache(&registry_path), Some(&removed.name));
            println!("removed {} (from {})", removed.name, removed.url);
            Ok(())
        }
        "clean" => {
            let cache = kit_cache(&registry_path);
            let name = positional(args);
            let removed = daemon::kits::clean(&cache, name.as_deref())?;
            if removed.is_empty() {
                println!("no kit environments to remove");
            }
            for kit in removed {
                println!("removed the environments of {kit}; the next call rebuilds them");
            }
            Ok(())
        }
        _ => Err(format!(
            "unknown kit command `{command}`; use new, list, show, call, publish, revoke, add, remove, accept, or clean"
        )),
    }
}

/// The workspace folder, if there is one, and the checkout of the
/// registered project the current folder is in, if any: project kits are
/// offered only inside their project.
/// The kits `igris kit call` can reach from here, for the questions the
/// CLI asks (spec 0021 U2).
pub(crate) fn summaries(
    args: &[String],
) -> Result<Vec<igris::application::kits::KitSummary>, String> {
    let registry_path = super::parse_path(args)?;
    let (root, checkout) = places(&registry_path, args)?;
    Ok(kits::list(root.as_deref(), checkout.as_deref()))
}

fn places(
    registry_path: &Path,
    args: &[String],
) -> Result<(Option<PathBuf>, Option<PathBuf>), String> {
    let root = super::space::root(registry_path, args).ok();
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    let checkout = super::context::locate(registry_path, &cwd)?
        .map(|(_, project, _)| PathBuf::from(project.path));
    if root.is_none() && checkout.is_none() {
        return Err(
            "no workspace and no registered project here: create a workspace with `igris space init`"
                .to_owned(),
        );
    }
    Ok((root, checkout))
}

fn print_json(text: serde_json::Result<String>) -> Result<(), String> {
    println!("{}", text.map_err(|error| error.to_string())?);
    Ok(())
}

/// The machine's kit environments, beside the registry.
fn kit_cache(registry_path: &Path) -> PathBuf {
    registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("cache")
        .join("kits")
}

/// The workspace folder and this machine's id, for publishing.
fn workspace_and_machine(
    registry_path: &Path,
    args: &[String],
) -> Result<(PathBuf, String), String> {
    let root = super::space::root(registry_path, args)?;
    let machine = igris::application::registry::load(registry_path)?
        .machine
        .id;
    Ok((root, machine))
}

/// A person accepts this version of a project kit, in a terminal, after
/// seeing what it runs: an agent cannot accept for them.
fn accept(registry_path: &Path, args: &[String], name: &str) -> Result<(), String> {
    use std::io::IsTerminal;
    let (root, checkout) = places(registry_path, args)?;
    // A kit the project's organization shares, when no local kit has
    // that name: fetched and checked first, so the person sees what runs.
    let (detail, source) = match kits::show(name, root.as_deref(), checkout.as_deref()) {
        Ok(detail) => (detail, None),
        Err(missing) => {
            let shared = match checkout.as_deref() {
                Some(checkout) => {
                    daemon::kits::shared_for_acceptance(registry_path, checkout, name)?.map(
                        |(detail, organization)| {
                            (detail, Some(kits::organization_source(&organization)))
                        },
                    )
                }
                None => None,
            };
            match shared {
                Some(found) => found,
                None => match daemon::kits::added_for_acceptance(registry_path, name)? {
                    Some((detail, source)) => (detail, Some(source)),
                    None => return Err(missing),
                },
            }
        }
    };
    if detail.origin == kits::WORKSPACE {
        return Err(format!(
            "kit `{name}` is the workspace's: it needs no acceptance"
        ));
    }
    let (Some(manifest), Some(digest)) = (&detail.manifest, &detail.digest) else {
        return Err(format!(
            "kit `{name}` has problems: {}",
            detail.problems.join("; ")
        ));
    };
    if !detail.problems.is_empty() {
        return Err(format!(
            "kit `{name}` has problems: {}",
            detail.problems.join("; ")
        ));
    }
    if !std::io::stdin().is_terminal() {
        return Err(format!(
            "a person accepts a {} kit in a terminal: run `igris kit accept {name}` there",
            if source.is_some() {
                "shared"
            } else {
                "project"
            }
        ));
    }
    match &source {
        Some(source) => println!(
            "{name} {}, from {}, copied to {}",
            manifest.version,
            source.display(),
            detail.path.display()
        ),
        None => println!("{name} {} from {}", manifest.version, detail.path.display()),
    }
    println!("digest {digest}");
    for step in &manifest.runtime.setup {
        println!("  setup: {}", step.join(" "));
    }
    for function in &manifest.functions {
        println!("  {}: runs {}", function.name, function.run.join(" "));
    }
    if !manifest.uses.env.is_empty() {
        println!("  receives: {}", manifest.uses.env.join(", "));
    }
    if !manifest.uses.secrets.is_empty() {
        println!("  secrets: {}", manifest.uses.secrets.join(", "));
    }
    if !manifest.uses.servers.is_empty() {
        println!("  reaches over ssh: {}", manifest.uses.servers.join(", "));
    }
    if !super::prompt::confirm(
        &format!("Run this version of `{name}` on this machine?"),
        false,
    )? {
        return Err("not accepted".to_owned());
    }
    let checkout = match source {
        Some(source) => source,
        None => checkout.ok_or("project kits are accepted inside their project")?,
    };
    kits::accept(&kits::accepted_path(registry_path), &checkout, name, digest)?;
    println!("accepted; a changed kit asks again");
    Ok(())
}

/// The first argument that is neither an option nor an option's value.
fn positional(args: &[String]) -> Option<String> {
    positionals(args).into_iter().next()
}

/// The arguments that are neither options nor options' values.
fn positionals(args: &[String]) -> Vec<String> {
    let mut found = Vec::new();
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        match arg.as_str() {
            "--dir" | "--path" | "--runtime" | "--args" | "--state" | "--version" | "--as" => {
                skip = true
            }
            "--json" => {}
            _ => found.push(arg.clone()),
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_values_are_not_taken_for_positionals() {
        let args: Vec<String> = [
            "https://example.com/ws.git",
            "--as",
            "ada-report",
            "report",
            "--version",
            "1.0.0",
            "--json",
        ]
        .iter()
        .map(|arg| (*arg).to_owned())
        .collect();
        assert_eq!(positionals(&args), ["https://example.com/ws.git", "report"]);
    }
}
