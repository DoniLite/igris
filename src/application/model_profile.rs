use crate::domain::model_profile::{self, ResolvedModel};
use crate::domain::registry::Registry;

pub fn resolve_for_harness<'a>(
    registry: &'a Registry,
    harness: &str,
) -> Result<ResolvedModel<'a>, String> {
    model_profile::resolve(registry, harness)
}
