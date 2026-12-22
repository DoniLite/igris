use igris_core::application::registry;
use igris_integration_claude::apply::{self, GitStatus};
use std::path::PathBuf;

use super::{option_value, parse_path};

pub(super) fn apply(args: &[String]) -> Result<(), String> {
    let harness = option_value(args, "--harness")
        .ok_or_else(|| "policy apply requires --harness claude-code".to_owned())?;
    if harness != "claude-code" {
        return Err(format!(
            "unsupported harness `{harness}`; supported: claude-code"
        ));
    }
    let project_id = option_value(args, "--project")
        .ok_or_else(|| "policy apply requires --project ID".to_owned())?;
    let write = args.iter().any(|arg| arg == "--apply");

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

    let registry = registry::load(&registry_path)?;
    let change = apply::prepare_project(&registry, &project_id, &policies_dir, &state_dir)?;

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
    println!("settings: {}", change.target.settings_path.display());
    println!(
        "git: {}",
        match change.prepared.git {
            GitStatus::Ignored => "settings file is ignored",
            GitStatus::NotIgnored => "settings file is NOT ignored; writing will be refused",
            GitStatus::NotARepository => "project is not a Git repository",
        }
    );
    if change.prepared.plan.changes_nothing() {
        println!("no change");
        return Ok(());
    }
    for rule in &change.prepared.plan.added {
        println!("+ {rule}");
    }
    for rule in &change.prepared.plan.removed {
        println!("- {rule}");
    }
    if !write {
        println!("dry-run: pass --apply to write these rules");
        return Ok(());
    }
    apply::write(&change.target, &change.prepared)?;
    println!("written {}", change.target.settings_path.display());
    Ok(())
}
