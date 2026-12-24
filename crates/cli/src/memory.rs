//! `igris memory reindex|search`: the memory index from the terminal.

use igris::application::{memory, registry};
use serde_json::json;

use super::{option_value, parse_path};

pub(super) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let registry = registry::load(&registry_path)?;
    let as_json = args.iter().any(|arg| arg == "--json");
    match command {
        "reindex" => {
            let summary = memory::reindex(&registry, &registry_path, &|| false, &mut |line| {
                if !as_json && !line.starts_with("indexed ") {
                    println!("{line}");
                }
            })?;
            if as_json {
                println!("{}", json!(summary));
            } else {
                for reason in &summary.skipped {
                    println!("skipped {reason}");
                }
                println!("index: {}", memory::index_path(&registry_path).display());
            }
            Ok(())
        }
        "search" => {
            let query = words(args).join(" ");
            if query.is_empty() {
                return Err(
                    "usage: igris memory search QUERY [--organization ORG] [--limit N] [--json]"
                        .to_owned(),
                );
            }
            let limit = match option_value(args, "--limit") {
                Some(limit) => limit
                    .parse()
                    .map_err(|_| format!("invalid limit `{limit}`"))?,
                None => memory::DEFAULT_LIMIT,
            };
            // Inside a kit, a search stays in the caller's organization.
            let organization = match super::kit_scope()? {
                Some((_, organization)) => Some(organization),
                None => option_value(args, "--organization"),
            };
            let scopes = organization.map(|org| memory::scopes_for(&org));
            let hits = memory::search(&registry, &registry_path, &query, scopes.as_deref(), limit)?;
            if as_json {
                println!("{}", json!({ "hits": hits }));
                return Ok(());
            }
            if hits.is_empty() {
                println!("no matches");
            }
            for hit in hits {
                let scope = match &hit.project {
                    Some(project) => format!("{}/{project}", hit.scope),
                    None => hit.scope.clone(),
                };
                println!(
                    "{} ({}, {scope}, updated {})",
                    hit.title, hit.kind, hit.updated
                );
                println!("  {}", hit.path);
                println!("  {}", hit.snippet.replace('\n', " "));
            }
            Ok(())
        }
        _ => Err(format!(
            "unknown memory command `{command}`; use reindex or search"
        )),
    }
}

/// Arguments that are neither options nor option values.
fn words(args: &[String]) -> Vec<&str> {
    let mut words = Vec::new();
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
        } else if arg.starts_with("--") {
            skip = arg != "--json";
        } else {
            words.push(arg.as_str());
        }
    }
    words
}
