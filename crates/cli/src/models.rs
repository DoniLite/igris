use igris::application::{model_profile, registry};

use super::{option_value, parse_path};

pub(super) fn show(args: &[String]) -> Result<(), String> {
    let path = parse_path(args)?;
    let harness = option_value(args, "--harness")
        .ok_or_else(|| "models show requires --harness ID".to_owned())?;
    let registry = registry::load(&path)?;
    let resolved = model_profile::resolve_for_harness(&registry, &harness)?;
    println!("harness: {harness}");
    println!("profile: {}", resolved.profile_id);
    println!("provider: {}", resolved.profile.provider);
    println!("model: {}", resolved.profile.model);
    println!(
        "endpoint: {}",
        resolved
            .profile
            .endpoint
            .as_deref()
            .unwrap_or("provider default")
    );
    println!(
        "credentials: {}",
        if resolved.profile.credential_ref == "none" {
            "none"
        } else {
            "configured by reference"
        }
    );
    Ok(())
}

/// `igris models list`: the workspace's model profiles for launched tasks
/// and, per harness, whether this node offers them (spec 0023).
pub(super) fn list(args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let root = super::space::root(&registry_path, args)?;
    let models = igris::application::task_models::list(&root)?;
    let registry = registry::load_if_exists(&registry_path).ok().flatten();
    let found = |program: &str| igris::adapters::program::find(program).is_some();
    let installed = |harness: &str| runs_here(registry.as_ref(), harness, &found);
    if args.iter().any(|arg| arg == "--json") {
        let listed: Vec<serde_json::Value> = models
            .iter()
            .map(|model| {
                let offered: Vec<&String> = model
                    .harnesses
                    .keys()
                    .filter(|harness| installed(harness))
                    .collect();
                serde_json::json!({
                    "id": model.id,
                    "description": model.description,
                    "harnesses": model.harnesses,
                    "offered": offered,
                })
            })
            .collect();
        println!("{}", serde_json::json!({ "models": listed }));
        return Ok(());
    }
    print!("{}", render(&models, &installed));
    Ok(())
}

/// Whether this node runs `harness` with a model: an executor the owner
/// defined in the registry (it comes first, as at launch) needs its program
/// and a `model_flag`; otherwise the built-in harness needs its program.
fn runs_here(
    registry: Option<&igris::domain::registry::Registry>,
    harness: &str,
    found: &dyn Fn(&str) -> bool,
) -> bool {
    let defined = registry
        .and_then(|registry| registry.executors.get(harness))
        .and_then(|settings| settings.executor(harness));
    if let Some(executor) = defined {
        return executor.model_flag.is_some() && found(&executor.program);
    }
    super::harnesses::ALL.iter().any(|known| {
        known
            .executor
            .map(|executor| executor())
            .is_some_and(|executor| {
                executor.harness == harness
                    && executor.model_flag.is_some()
                    && found(&executor.program)
            })
    })
}

fn render(
    models: &[igris::domain::task_model::TaskModel],
    installed: &dyn Fn(&str) -> bool,
) -> String {
    if models.is_empty() {
        return "no model profiles in the workspace; add one as models/<id>.toml (see docs/reference/formats/workspace.md)\n".to_owned();
    }
    let mut text = String::new();
    for model in models {
        match &model.description {
            Some(description) => text.push_str(&format!("{}: {description}\n", model.id)),
            None => text.push_str(&format!("{}\n", model.id)),
        }
        for (harness, value) in &model.harnesses {
            let here = if installed(harness) {
                "offered here".to_owned()
            } else {
                format!("{harness} is not installed here")
            };
            text.push_str(&format!("  {harness}: {value} ({here})\n"));
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use igris::domain::task_model::parse;

    #[test]
    fn an_owner_executor_offers_profiles_only_with_its_program_and_a_model_flag() {
        let dir = std::env::temp_dir().join(format!("igris-models-runs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("registry.toml");
        std::fs::write(
            &path,
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"test\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[executors.aider]\ncommand = [\"aider\"]\nmodel_flag = \"--model\"\n[executors.plain]\ncommand = [\"plain\"]\n[executors.opencode]\ncommand = [\"oc2\"]\nmodel_flag = \"-m\"\n",
        )
        .expect("write");
        let registry = registry::load(&path).expect("registry");
        let _ = std::fs::remove_dir_all(&dir);
        let found = |program: &str| ["aider", "plain", "opencode"].contains(&program);
        assert!(runs_here(Some(&registry), "aider", &found));
        assert!(
            !runs_here(Some(&registry), "plain", &found),
            "no model_flag"
        );
        assert!(
            !runs_here(Some(&registry), "opencode", &found),
            "the owner's command replaces the built-in, and oc2 is missing"
        );
        assert!(runs_here(None, "opencode", &found), "built-in");
        assert!(!runs_here(None, "codex", &found));
    }

    #[test]
    fn the_list_says_which_harness_this_node_runs_each_profile_with() {
        let kimi = parse(
            "id = \"kimi\"\ndescription = \"Kimi K2 for long refactors\"\n[harnesses]\nopencode = \"moonshotai/kimi-k2\"\nhermes = \"kimi-k2\"\n",
        )
        .expect("kimi");
        let text = render(&[kimi], &|harness| harness == "opencode");
        assert!(text.contains("kimi: Kimi K2 for long refactors"), "{text}");
        assert!(
            text.contains("opencode: moonshotai/kimi-k2 (offered here)"),
            "{text}"
        );
        assert!(
            text.contains("hermes: kimi-k2 (hermes is not installed here)"),
            "{text}"
        );
        let empty = render(&[], &|_| true);
        assert!(
            empty.contains("no model profiles") && empty.contains("models/"),
            "{empty}"
        );
    }
}
