use igris_core::application::{model_profile, registry};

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
