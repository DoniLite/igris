//! `igris kit new|list|show`: kits in the workspace and in the current
//! project (spec 0009).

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
            let found = kits::list(root.as_deref(), checkout.as_deref());
            if as_json {
                return print_json(serde_json::to_string_pretty(&found));
            }
            if found.is_empty() {
                println!("no kits; start one with `igris kit new NAME`");
            }
            for kit in found {
                let runtime = kit.runtime.map(RuntimeKind::name).unwrap_or("?");
                println!(
                    "{} {} ({}, {runtime}): {}",
                    kit.name,
                    kit.version.as_deref().unwrap_or("?"),
                    kit.origin,
                    kit.description.as_deref().unwrap_or("")
                );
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
        _ => Err(format!(
            "unknown kit command `{command}`; use new, list, or show"
        )),
    }
}

/// The workspace folder, if there is one, and the checkout of the
/// registered project the current folder is in, if any: project kits are
/// offered only inside their project.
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

/// The first argument that is neither an option nor an option's value.
fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        match arg.as_str() {
            "--dir" | "--path" | "--runtime" => skip = true,
            "--json" => {}
            _ => return Some(arg.clone()),
        }
    }
    None
}
