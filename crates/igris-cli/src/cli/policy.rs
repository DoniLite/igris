use igris_core::application::registry;
use igris_integration_shared::Adapter;
use igris_integration_shared::apply::{self, GitStatus};
use std::path::PathBuf;

use super::{option_value, parse_path};

pub(super) fn apply(args: &[String]) -> Result<(), String> {
    let harness = option_value(args, "--harness")
        .ok_or_else(|| "policy apply requires --harness claude-code|opencode|codex".to_owned())?;
    let adapter = adapter(&harness)?;
    let project_id = option_value(args, "--project")
        .ok_or_else(|| "policy apply requires --project ID".to_owned())?;
    let write = args.iter().any(|arg| arg == "--apply");

    let (registry_path, policies_dir, state_dir) = locations(args)?;

    let registry = registry::load(&registry_path)?;
    let change =
        apply::prepare_project(&adapter, &registry, &project_id, &policies_dir, &state_dir)?;

    println!(
        "project: {} (context {})",
        change.project_id, change.context
    );
    if !change.policy_found {
        println!(
            "policy: none in {}; rules Igris added earlier will be removed",
            policies_dir.display()
        );
    }
    println!("file: {}", change.target.config_path.display());
    println!(
        "git: {}",
        match change.prepared.git {
            GitStatus::Ignored => "file is ignored",
            GitStatus::NotIgnored => "file is NOT ignored; writing will be refused",
            GitStatus::NotARepository => "project is not a Git repository",
        }
    );
    for gap in &change.prepared.gaps {
        println!("not enforced: {gap}");
    }
    if change.prepared.plan.changes_nothing() {
        println!("no change");
        return Ok(());
    }
    for rule in &change.prepared.plan.added {
        println!("+ {}", entry_text(rule));
    }
    for rule in &change.prepared.plan.removed {
        println!("- {}", entry_text(rule));
    }
    if !write {
        println!("dry-run: pass --apply to write these rules");
        return Ok(());
    }
    apply::write(&change.target, &change.prepared)?;
    println!("written {}", change.target.config_path.display());
    Ok(())
}

fn entry_text(entry: &serde_json::Value) -> String {
    match entry.as_str() {
        Some(text) => text.to_owned(),
        None => entry.to_string(),
    }
}

/// Every harness configuration adapter, in a stable order.
pub(super) const ADAPTERS: [Adapter; 3] = [
    igris_integration_claude::ADAPTER,
    igris_integration_opencode::ADAPTER,
    igris_integration_codex::ADAPTER,
];

fn adapter(name: &str) -> Result<Adapter, String> {
    ADAPTERS
        .iter()
        .find(|adapter| adapter.name == name)
        .copied()
        .ok_or_else(|| {
            let names: Vec<_> = ADAPTERS.iter().map(|adapter| adapter.name).collect();
            format!(
                "unsupported harness `{name}`; supported: {}",
                names.join(", ")
            )
        })
}

/// The registry path, policies directory, and state directory, defaulting
/// to directories next to the registry.
pub(super) fn locations(args: &[String]) -> Result<(PathBuf, PathBuf, PathBuf), String> {
    let registry_path = parse_path(args)?;
    let config_dir = registry_path
        .parent()
        .ok_or_else(|| "registry path has no parent directory".to_owned())?
        .to_path_buf();
    let policies_dir = option_value(args, "--policies")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir.join("policies"));
    let state_dir = option_value(args, "--state")
        .map(PathBuf::from)
        .unwrap_or_else(|| config_dir.join("state"));
    Ok((registry_path, policies_dir, state_dir))
}
