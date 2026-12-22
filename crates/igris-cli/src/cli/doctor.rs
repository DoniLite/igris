use igris_core::application::registry;
use igris_integration_shared::doctor::{self, Severity};

use super::policy::{ADAPTERS, locations};

/// Reports generated harness configuration that no longer matches the
/// context policies. Exits with status 1 when a problem is found.
pub(super) fn run(args: &[String]) -> Result<(), String> {
    let (registry_path, policies_dir, state_dir) = locations(args)?;
    let registry = registry::load(&registry_path)?;
    println!("registry: {}", registry_path.display());
    let findings = doctor::check(&ADAPTERS, &registry, &policies_dir, &state_dir);
    let mut current = None;
    for finding in &findings {
        if current != Some(&finding.project) {
            println!("project {}", finding.project);
            current = Some(&finding.project);
        }
        let label = match finding.severity {
            Severity::Problem => "problem",
            Severity::Gap => "not enforced",
            Severity::Ok => "ok",
        };
        match finding.harness {
            Some(harness) => println!("  [{harness}] {label}: {}", finding.message),
            None => println!("  {label}: {}", finding.message),
        }
    }
    let problems = findings
        .iter()
        .filter(|finding| finding.severity == Severity::Problem)
        .count();
    if problems > 0 {
        return Err(format!("{problems} problem(s) found"));
    }
    println!("no problems found");
    Ok(())
}
