use crate::domain::registry::{ModelProfile, Registry};

#[derive(Debug)]
pub struct ResolvedModel<'a> {
    pub profile_id: &'a str,
    pub profile: &'a ModelProfile,
}

pub fn resolve<'a>(registry: &'a Registry, harness: &str) -> Result<ResolvedModel<'a>, String> {
    let profile_id =
        registry.models.defaults.get(harness).ok_or_else(|| {
            format!("no default model profile is configured for harness {harness}")
        })?;
    let profile = registry
        .model_profiles
        .get(profile_id)
        .ok_or_else(|| format!("model profile {profile_id} is missing"))?;
    Ok(ResolvedModel {
        profile_id,
        profile,
    })
}
