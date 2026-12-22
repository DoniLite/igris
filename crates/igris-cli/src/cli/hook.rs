use igris_core::application::{policy, registry};
use igris_protocol_hooks::{self as hooks, Harness};
use std::io::Read;

use super::{option_value, parse_path};

/// Answers a harness pre-tool hook. Errors exit with status 1, so the
/// harness's own failure setting decides whether the call proceeds.
pub(super) fn pre_tool_use(args: &[String]) -> Result<(), String> {
    let harness = Harness::parse(
        &option_value(args, "--harness")
            .ok_or_else(|| "hook pre-tool-use requires --harness NAME".to_owned())?,
    )?;
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| format!("cannot read hook payload: {error}"))?;
    let request = hooks::parse(harness, &input)?;

    let registry_path = parse_path(args)?;
    let policies_dir = super::policies_dir(args, &registry_path)?;
    let decision = match registry::load_if_exists(&registry_path)? {
        Some(registry) => {
            let actions: Vec<_> = request
                .actions
                .iter()
                .map(|action| action.as_action())
                .collect();
            policy::decide_all(&registry, &policies_dir, &request.cwd, &actions)?
        }
        None => igris_core::domain::policy::Decision::NoObjection,
    };
    print!("{}", hooks::render(harness, &decision));
    Ok(())
}

/// Answers a session-start hook with the context package, so the model
/// starts with the latest handoff. Outside a registered project the hook
/// adds nothing.
pub(super) fn session_start(args: &[String]) -> Result<(), String> {
    let harness = Harness::parse(
        &option_value(args, "--harness")
            .ok_or_else(|| "hook session-start requires --harness NAME".to_owned())?,
    )?;
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .map_err(|error| format!("cannot read hook payload: {error}"))?;
    let cwd = std::path::PathBuf::from(hooks::session_start_cwd(harness, &input)?);
    let registry_path = parse_path(args)?;
    let policies_dir = super::policies_dir(args, &registry_path)?;
    let Some((registry, project, cwd)) = super::context::locate(&registry_path, &cwd)? else {
        return Ok(());
    };
    let package =
        igris_core::application::context::resolve(&igris_core::application::context::Inputs {
            memory_root: &igris_core::application::session::memory_root(&registry, &registry_path),
            policies_dir: &policies_dir,
            project: &project,
            cwd: &cwd,
            current_session: None,
        })?;
    print!(
        "{}",
        hooks::render_session_start(harness, &package.render())
    );
    Ok(())
}
