use harness::apply::{self, GitStatus};
use igris::application::registry;

use super::option_value;

pub(super) fn apply(args: &[String]) -> Result<(), String> {
    let harness = option_value(args, "--harness")
        .ok_or_else(|| "policy apply requires --harness claude-code|opencode|codex".to_owned())?;
    let adapter = super::harnesses::find(&harness)
        .and_then(|harness| harness.adapter)
        .ok_or_else(|| {
            let names: Vec<_> = super::harnesses::adapters()
                .iter()
                .map(|adapter| adapter.name)
                .collect();
            format!(
                "unsupported harness `{harness}`; supported: {}",
                names.join(", ")
            )
        })?;
    let project_id = option_value(args, "--project")
        .ok_or_else(|| "policy apply requires --project ID".to_owned())?;
    let write = args.iter().any(|arg| arg == "--apply");

    let places = super::locations(args)?;
    let policies_dir = places.policies;
    let registry = registry::load(&places.registry)?;
    let change = apply::prepare_project(
        &adapter,
        &registry,
        &project_id,
        &policies_dir,
        &places.state,
    )?;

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
