//! `igris idea`: capture ideas without leaving the flow and review them
//! later (spec 0011, decision 0001 §12).

use igris::adapters::clock;
use igris::application::{ideas, registry};
use igris::domain::space::{IDEAS_WAITING, Scope};
use std::collections::BTreeMap;

use super::{option_value, parse_path};

pub(super) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let root = super::space::root(&registry_path, args)?;
    match command {
        "add" => {
            let title = positional(args).ok_or(USAGE)?;
            let scope = match option_value(args, "--scope") {
                Some(scope) => Scope::parse(&scope)?,
                None => {
                    // The project of the current folder, when there is one.
                    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
                    let registry = registry::load_if_exists(&registry_path)?;
                    let project = registry.as_ref().and_then(|registry| {
                        registry.project_containing(&cwd.display().to_string())
                    });
                    ideas::default_scope(&root, project)
                }
            };
            let text = option_value(args, "--text").unwrap_or_default();
            let today: String = clock::now().chars().take(10).collect();
            let idea = ideas::add(&root, &title, &text, &scope, "cli", &today)?;
            println!(
                "Captured `{}` for review, scope {}: {}",
                idea.id,
                String::from(idea.scope),
                idea.path
            );
            Ok(())
        }
        "list" => {
            let all = args.iter().any(|arg| arg == "--all");
            let shown: Vec<ideas::Idea> = ideas::list(&root)?
                .into_iter()
                .filter(|idea| all || IDEAS_WAITING.contains(&idea.status.as_str()))
                .collect();
            if args.iter().any(|arg| arg == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&shown).map_err(|error| error.to_string())?
                );
                return Ok(());
            }
            if shown.is_empty() {
                println!("No idea waits for review.");
                return Ok(());
            }
            let mut by_scope: BTreeMap<String, Vec<&ideas::Idea>> = BTreeMap::new();
            for idea in &shown {
                by_scope
                    .entry(String::from(idea.scope.clone()))
                    .or_default()
                    .push(idea);
            }
            for (scope, list) in by_scope {
                println!("{scope}");
                for idea in list {
                    println!("  {:<9} {}  {}", idea.status, idea.id, idea.title);
                }
            }
            Ok(())
        }
        "show" => {
            let id = positional(args).ok_or(USAGE)?;
            let (_, text) = ideas::find(&root, &id)?;
            print!("{text}");
            Ok(())
        }
        "review" | "ripe" | "promote" | "drop" => {
            let id = positional(args).ok_or(USAGE)?;
            let status = match command {
                "review" => ideas::Status::Review,
                "ripe" => ideas::Status::Ripe,
                "promote" => ideas::Status::Promoted(
                    option_value(args, "--to").ok_or("promote needs --to SPEC")?,
                ),
                _ => ideas::Status::Dropped(
                    option_value(args, "--reason").ok_or("drop needs --reason TEXT")?,
                ),
            };
            let idea = ideas::set_status(&root, &id, status)?;
            println!("`{}` is {} now.", idea.id, idea.status);
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    }
}

const USAGE: &str = "usage: igris idea add TITLE [--text TEXT] [--scope SCOPE] | idea list [--all] [--json] | idea show ID | idea review|ripe ID | idea promote ID --to SPEC | idea drop ID --reason TEXT [--dir DIR] [--path PATH]";

/// The first argument that is neither an option nor an option's value.
fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        match arg.as_str() {
            "--text" | "--scope" | "--to" | "--reason" | "--dir" | "--path" => skip = true,
            "--all" | "--json" => {}
            _ => return Some(arg.clone()),
        }
    }
    None
}
