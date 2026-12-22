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
