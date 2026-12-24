//! `igris project init|check|node`: a project's own `.igris/` files (spec
//! 0008 §8), for its maintainers and for the person working on it.

use igris::application::project_clone;
use igris::application::project_files::{self, Consent, Init, Node};
use igris::application::space;
use std::io::IsTerminal;
use std::path::{Path, PathBuf};

use super::{option_value, parse_path};

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    match command {
        "clone" => {
            let id = positional(args).ok_or("project clone needs a project id")?;
            // `--path` names the registry, as everywhere.
            let target = option_value(args, "--dir")
                .map(PathBuf::from)
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_default().join(&id));
            let target = std::path::absolute(&target).map_err(|error| error.to_string())?;
            project_clone::clone_project(&registry_path, &id, &target)?;
            println!("cloned project `{id}` to {}", target.display());
            Ok(())
        }
        "init" => init(args),
        "check" => {
            let dir = checkout(positional(args))?;
            let problems = project_files::check(&dir)?;
            for problem in &problems {
                println!("{}: {}", problem.path, problem.message);
            }
            let interactive = std::io::stdin().is_terminal();
            first_contact(&registry_path, &dir, interactive)?;
            if problems.is_empty() {
                println!("{} is valid", project_files::DIR);
                Ok(())
            } else {
                Err(format!(
                    "{} problem(s) in {}",
                    problems.len(),
                    project_files::DIR
                ))
            }
        }
        "node" => {
            let mut rest = args
                .iter()
                .filter(|arg| !arg.starts_with("--"))
                .filter(|arg| Some(arg.as_str()) != option_value(args, "--path").as_deref());
            let answer = rest.next().map(String::as_str);
            let dir = checkout(rest.next().cloned())?;
            let accepted = match answer {
                Some("accept") => true,
                Some("refuse") => false,
                _ => return Err("project node needs accept or refuse".to_owned()),
            };
            let node = project_files::read(&dir)?
                .and_then(|found| found.node)
                .ok_or("this project names no organization node")?;
            project_files::remember(&nodes_file(&registry_path)?, &node, accepted)?;
            if accepted {
                println!(
                    "organization node `{}` accepted at {} ({}); Igris may contact it. Check these against what the organization gave you; `igris project node refuse` takes it back",
                    node.id,
                    node.address,
                    node.fingerprint
                        .as_deref()
                        .map(|fingerprint| format!("fingerprint {fingerprint}"))
                        .unwrap_or_else(|| "fingerprint pinned at the first contact".to_owned())
                );
            } else {
                println!(
                    "organization node `{}` refused; Igris never contacts it",
                    node.id
                );
            }
            Ok(())
        }
        _ => Err(format!(
            "unknown project command `{command}`; use clone, init, check, or node"
        )),
    }
}

/// `igris project init [DIR] [--id ID] [--organization ORG] [--node ID --address HOST:PORT [--fingerprint F]] [--share]`.
fn init(args: &[String]) -> Result<(), String> {
    let dir = checkout(positional(args))?;
    let id = option_value(args, "--id").unwrap_or_else(|| {
        space::slug(
            &dir.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_default(),
        )
    });
    let node = match (
        option_value(args, "--node"),
        option_value(args, "--address"),
    ) {
        (Some(id), Some(address)) => Some(Node {
            id,
            address,
            fingerprint: option_value(args, "--fingerprint"),
        }),
        (None, None) => None,
        _ => return Err("--node and --address go together".to_owned()),
    };
    let request = Init {
        id,
        organization: option_value(args, "--organization"),
        node,
        share: args.iter().any(|arg| arg == "--share"),
    };
    let written = project_files::init(&dir, &request)?;
    if written.is_empty() {
        println!("{} is already there; nothing changed", project_files::DIR);
    }
    for path in &written {
        println!("written: {path}");
    }
    if !written.is_empty() {
        println!(
            "commit {} for everyone working on this project; `igris project check` validates it, in CI too",
            project_files::DIR
        );
    }
    Ok(())
}

/// Asks the person, once, about an organization node the checkout names
/// and this machine has not met; without a terminal, says how to decide.
pub(crate) fn first_contact(
    registry_path: &Path,
    checkout: &Path,
    interactive: bool,
) -> Result<(), String> {
    let Ok(Some(found)) = project_files::read(checkout) else {
        return Ok(());
    };
    let Some(node) = found.node else {
        return Ok(());
    };
    let nodes = nodes_file(registry_path)?;
    let consent = project_files::consent(&nodes, &node)?;
    match consent {
        Consent::Accepted => return Ok(()),
        Consent::Refused => {
            println!(
                "organization node `{}`: refused earlier, never contacted",
                node.id
            );
            return Ok(());
        }
        Consent::Unknown | Consent::Changed => {}
    }
    println!(
        "project `{}` names an organization node{}:",
        found.id,
        if consent == Consent::Changed {
            " whose address or fingerprint changed since you accepted it"
        } else {
            " this machine has not met"
        }
    );
    println!(
        "  organization: {}",
        found.organization.as_deref().unwrap_or("not given")
    );
    println!("  node: {} at {}", node.id, node.address);
    println!(
        "  fingerprint: {}",
        node.fingerprint
            .as_deref()
            .unwrap_or("not given; pinned at first contact")
    );
    if !found.shares.is_empty() {
        println!("  shares it asks for: {}", found.shares.join(", "));
    }
    if !interactive {
        println!(
            "not contacted; decide with `igris project node accept|refuse {}`",
            checkout.display()
        );
        return Ok(());
    }
    let answer = super::start::ask("Allow Igris to contact this node? [y/N] ")?;
    let accepted = matches!(answer.to_lowercase().as_str(), "y" | "yes");
    project_files::remember(&nodes, &node, accepted)?;
    println!(
        "{}",
        if accepted {
            "accepted; remembered for this node"
        } else {
            "refused; Igris never contacts it"
        }
    );
    Ok(())
}

/// The machine's answers about organization nodes, beside the registry.
pub(crate) fn nodes_file(registry_path: &Path) -> Result<PathBuf, String> {
    Ok(project_files::nodes_path(registry_path))
}

fn checkout(dir: Option<String>) -> Result<PathBuf, String> {
    let dir = match dir {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_dir().map_err(|error| error.to_string())?,
    };
    std::path::absolute(&dir).map_err(|error| format!("{}: {error}", dir.display()))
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
            "--id" | "--organization" | "--node" | "--address" | "--fingerprint" | "--path"
            | "--dir" => skip = true,
            "--share" => {}
            _ => return Some(arg.clone()),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn option_values_are_not_taken_for_the_folder() {
        let args: Vec<String> = ["--id", "lib", "--share", "--node", "hq", "C:/src/lib"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(positional(&args).as_deref(), Some("C:/src/lib"));
        assert_eq!(positional(&args[..5]), None);
    }
}
