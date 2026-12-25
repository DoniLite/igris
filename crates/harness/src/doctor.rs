//! Checks that generated harness configuration still matches the context
//! policies: project paths, policy validity, drift, Git exposure, and the
//! rules each harness cannot enforce.

use crate::Adapter;
use crate::apply::{self, GitStatus, Target};
use crate::setup::{self, RegistrationAction, Runner, Setup};
use igris::application::policy as policy_app;
use igris::domain::registry::Registry;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Something is wrong and needs action.
    Problem,
    /// A rule the harness cannot enforce.
    Gap,
    /// Worth knowing, nothing to fix: not set up yet, or an entry someone
    /// else set.
    Notice,
    /// Everything as expected.
    Ok,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub severity: Severity,
    pub project: String,
    pub harness: Option<&'static str>,
    pub message: String,
}

/// Checks every registered project against every adapter. Writes nothing.
pub fn check(
    adapters: &[Adapter],
    registry: &Registry,
    policies_dir: &Path,
    state_dir: &Path,
) -> Vec<Finding> {
    let mut findings = Vec::new();
    for project in &registry.projects {
        let mut report = |severity, harness, message: String| {
            findings.push(Finding {
                severity,
                project: project.id.clone(),
                harness,
                message,
            })
        };
        let root = Path::new(&project.path);
        if !root.is_dir() {
            report(
                Severity::Problem,
                None,
                format!("project path {} does not exist", project.path),
            );
            continue;
        }
        let rules = match policy_app::load_rules(policies_dir, &project.organization) {
            Ok(rules) => rules,
            Err(error) => {
                report(Severity::Problem, None, error);
                continue;
            }
        };
        if rules.is_none() {
            report(
                Severity::Ok,
                None,
                format!("no policy for context {}", project.organization),
            );
        }
        for adapter in adapters {
            let harness = Some(adapter.name);
            let prepared = Target::new(adapter, root, state_dir, &project.id)
                .and_then(|target| apply::prepare(adapter, &target, rules.as_ref()));
            let prepared = match prepared {
                Ok(prepared) => prepared,
                Err(error) => {
                    report(Severity::Problem, harness, error);
                    continue;
                }
            };
            if !prepared.applied {
                continue;
            }
            if prepared.git == GitStatus::NotIgnored {
                report(
                    Severity::Problem,
                    harness,
                    "the generated file is not ignored by Git and could be committed".to_owned(),
                );
            }
            if prepared.plan.changes_nothing() {
                report(Severity::Ok, harness, "in sync with the policy".to_owned());
            } else {
                report(
                    Severity::Problem,
                    harness,
                    format!(
                        "drift: {} rule(s) to add and {} to remove; run `igris policy apply \
                         --harness {} --project {}`",
                        prepared.plan.added.len(),
                        prepared.plan.removed.len(),
                        adapter.name,
                        project.id
                    ),
                );
            }
            for gap in prepared.gaps {
                report(Severity::Gap, harness, gap);
            }
        }
    }
    findings
}

/// Checks one harness's user setup against what `igris setup` would write.
/// Runs only read-only commands. Findings use the harness as `project`.
pub fn check_setup(setup: &Setup, state_dir: &Path, run: Option<Runner<'_>>) -> Vec<Finding> {
    let mut findings = Vec::new();
    let mut report = |severity, message: String| {
        findings.push(Finding {
            severity,
            project: setup.harness.to_owned(),
            harness: Some(setup.harness),
            message,
        })
    };
    match setup::prepare(setup, state_dir, false) {
        Err(error) => report(Severity::Problem, error),
        Ok(files) => {
            for file in files {
                let path = file.path.display();
                let plan = &file.plan;
                if !plan.changes_nothing() {
                    if file.applied() {
                        report(
                            Severity::Problem,
                            format!(
                                "{path}: entries Igris installed are missing or changed; run `igris setup --apply`"
                            ),
                        );
                    } else {
                        report(
                            Severity::Notice,
                            format!("{path}: not set up; run `igris setup --apply`"),
                        );
                    }
                } else if !plan.kept.is_empty() {
                    report(
                        Severity::Notice,
                        format!(
                            "{path}: `{}` set, not by Igris; left as it is",
                            plan.kept.join("`, `")
                        ),
                    );
                } else {
                    report(Severity::Ok, format!("{path}: up to date"));
                }
            }
        }
    }
    for gap in &setup.gaps {
        report(Severity::Gap, gap.clone());
    }
    if setup.files.is_empty() && setup.registrations.is_empty() && !setup.manual.is_empty() {
        report(
            Severity::Notice,
            "set up by hand (see `igris setup`); Igris cannot verify it".to_owned(),
        );
    }
    let Some(run) = run else {
        return findings;
    };
    match setup::prepare_registrations(setup, state_dir, false, run) {
        Err(error) => report(
            Severity::Gap,
            format!("cannot check registrations: {error}"),
        ),
        Ok(items) => {
            for item in items {
                let name = item.registration.name;
                let program = item.registration.program;
                let (severity, message) = match item.action {
                    RegistrationAction::UpToDate => {
                        (Severity::Ok, format!("{name}: registered with `{program}`"))
                    }
                    RegistrationAction::Add => (
                        Severity::Notice,
                        format!("{name}: not registered; run `igris setup --apply`"),
                    ),
                    RegistrationAction::Replace => (
                        Severity::Problem,
                        format!(
                            "{name}: registered by Igris but missing or outdated; run `igris setup --apply`"
                        ),
                    ),
                    RegistrationAction::Kept => (
                        Severity::Notice,
                        format!("{name}: registered with `{program}`, not by Igris; left as it is"),
                    ),
                    RegistrationAction::Remove
                    | RegistrationAction::Forget
                    | RegistrationAction::Nothing => continue,
                };
                report(severity, message);
            }
        }
    }
    findings
}

#[cfg(test)]
mod setup_tests {
    use super::*;
    use crate::ManagedKey;
    use crate::setup::{Format, Registration, SetupFile};
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp(name: &str) -> TempDir {
        let path =
            std::env::temp_dir().join(format!("igris-doctor-setup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("dir");
        TempDir(path)
    }

    fn harness(dir: &Path) -> Setup {
        let value = json!({"command": "igris"});
        Setup {
            harness: "test-harness",
            gaps: Vec::new(),
            files: vec![SetupFile {
                path: dir.join("home/config.json"),
                format: Format::Json,
                lists: Vec::new(),
                keys: vec![ManagedKey {
                    path: crate::key_path(&["servers", "igris"]),
                    value: value.clone(),
                }],
            }],
            registrations: vec![Registration {
                name: "mcp-server".to_owned(),
                program: "cli",
                check: vec!["get".into()],
                add: vec!["add".into()],
                remove: vec!["remove".into()],
                value,
                retired: false,
            }],
            manual: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn severities(findings: &[Finding]) -> Vec<Severity> {
        findings.iter().map(|finding| finding.severity).collect()
    }

    #[test]
    fn what_a_harness_cannot_enforce_is_a_gap() {
        let dir = temp("gaps");
        let mut setup = harness(&dir.0);
        setup.gaps = vec!["hooks fail open".to_owned()];
        let findings = check_setup(&setup, &dir.0.join("state"), None);
        assert!(
            findings
                .iter()
                .any(|finding| finding.severity == Severity::Gap
                    && finding.message == "hooks fail open"),
            "{findings:?}"
        );
    }

    #[test]
    fn a_harness_not_set_up_is_a_notice() {
        let dir = temp("fresh");
        let absent = |_: &str, _: &[String]| Ok(false);
        let findings = check_setup(&harness(&dir.0), &dir.0.join("state"), Some(&absent));
        assert_eq!(
            severities(&findings),
            [Severity::Notice, Severity::Notice],
            "{findings:?}"
        );
        assert!(
            findings
                .iter()
                .all(|finding| finding.message.contains("igris setup")),
            "{findings:?}"
        );
    }

    #[test]
    fn an_applied_setup_is_ok_until_an_entry_is_removed() {
        let dir = temp("drift");
        let setup = harness(&dir.0);
        let state = dir.0.join("state");
        let present = |_: &str, _: &[String]| Ok(true);
        for file in crate::setup::prepare(&setup, &state, false).expect("prepare") {
            crate::setup::write(&file).expect("write");
        }
        let absent = |_: &str, args: &[String]| Ok(args[0] != "get");
        for item in
            crate::setup::prepare_registrations(&setup, &state, false, &absent).expect("prepare")
        {
            crate::setup::write_registration(&item, &present).expect("register");
        }
        let findings = check_setup(&setup, &state, Some(&present));
        assert_eq!(
            severities(&findings),
            [Severity::Ok, Severity::Ok],
            "{findings:?}"
        );
        fs::write(dir.0.join("home/config.json"), "{}").expect("edit");
        let gone = |_: &str, _: &[String]| Ok(false);
        let findings = check_setup(&setup, &state, Some(&gone));
        assert_eq!(
            severities(&findings),
            [Severity::Problem, Severity::Problem],
            "{findings:?}"
        );
    }

    #[test]
    fn entries_someone_else_set_are_notices() {
        let dir = temp("kept");
        fs::create_dir_all(dir.0.join("home")).expect("home");
        fs::write(
            dir.0.join("home/config.json"),
            r#"{"servers":{"igris":{"command":"mine"}}}"#,
        )
        .expect("mine");
        let present = |_: &str, _: &[String]| Ok(true);
        let findings = check_setup(&harness(&dir.0), &dir.0.join("state"), Some(&present));
        assert_eq!(
            severities(&findings),
            [Severity::Notice, Severity::Notice],
            "{findings:?}"
        );
        assert!(
            findings
                .iter()
                .all(|finding| finding.message.contains("not by Igris")),
            "{findings:?}"
        );
    }

    #[test]
    fn registrations_are_not_checked_without_a_runner_or_cli() {
        let dir = temp("no-cli");
        let missing = |_: &str, _: &[String]| Err("not found on PATH".to_owned());
        let findings = check_setup(&harness(&dir.0), &dir.0.join("state"), Some(&missing));
        assert_eq!(findings[1].severity, Severity::Gap, "{findings:?}");
        let findings = check_setup(&harness(&dir.0), &dir.0.join("state"), None);
        assert_eq!(findings.len(), 1, "{findings:?}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ManagedList, Output, Rendered};
    use igris::domain::policy::PolicyRules;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;

    fn render(rules: &PolicyRules) -> Result<Rendered, String> {
        Ok(Rendered {
            output: Output::JsonLists(vec![ManagedList {
                path: vec!["deny"],
                entries: rules.paths.deny.iter().map(|path| json!(path)).collect(),
            }]),
            gaps: if rules.paths.deny.is_empty() {
                Vec::new()
            } else {
                vec!["search is not covered".to_owned()]
            },
        })
    }

    const ADAPTER: Adapter = Adapter {
        name: "test-harness",
        config_file: |root| root.join(".harness.json"),
        render,
    };

    struct Fixture {
        root: PathBuf,
    }

    impl Fixture {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("igris-doctor-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("policies")).expect("policies dir");
            fs::create_dir_all(root.join("project")).expect("project dir");
            Fixture { root }
        }

        fn registry(&self, project_path: &Path) -> Registry {
            toml::from_str(&format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n\
                 [control_plane]\nremote = \"r\"\nrevision = \"main\"\n\
                 [[projects]]\nid = \"app\"\norganization = \"Gurren\"\nremote = \"r\"\n\
                 revision = \"main\"\npath = '{}'\n",
                project_path.display()
            ))
            .expect("registry parses")
        }

        fn policy(&self, text: &str) {
            fs::write(self.root.join("policies").join("Gurren.toml"), text).expect("policy");
        }

        fn project(&self) -> PathBuf {
            self.root.join("project")
        }

        fn apply(&self, registry: &Registry) {
            let change = apply::prepare_project(
                &ADAPTER,
                registry,
                "app",
                &self.root.join("policies"),
                &self.root.join("state"),
            )
            .expect("prepare");
            apply::write(&change.target, &change.prepared).expect("write");
        }

        fn check(&self, registry: &Registry) -> Vec<Finding> {
            check(
                &[ADAPTER],
                registry,
                &self.root.join("policies"),
                &self.root.join("state"),
            )
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    const POLICY: &str = "schema_version = 1\n[paths]\ndeny = [\"C:/OBAAS/**\"]\n";

    fn problems(findings: &[Finding]) -> Vec<&Finding> {
        findings
            .iter()
            .filter(|finding| finding.severity == Severity::Problem)
            .collect()
    }

    #[test]
    fn a_missing_project_path_is_a_problem() {
        let fixture = Fixture::new("missing");
        let registry = fixture.registry(&fixture.root.join("nowhere"));
        let findings = fixture.check(&registry);
        assert!(
            problems(&findings)
                .iter()
                .any(|finding| finding.message.contains("does not exist")),
            "{findings:?}"
        );
    }

    #[test]
    fn an_invalid_policy_is_a_problem() {
        let fixture = Fixture::new("invalid");
        fixture.policy("schema_version = 1\n[paths]\nunknown = []\n");
        let findings = fixture.check(&fixture.registry(&fixture.project()));
        assert_eq!(problems(&findings).len(), 1, "{findings:?}");
    }

    #[test]
    fn an_applied_harness_in_sync_has_no_problem_and_reports_its_gaps() {
        let fixture = Fixture::new("in-sync");
        fixture.policy(POLICY);
        let registry = fixture.registry(&fixture.project());
        fixture.apply(&registry);
        let findings = fixture.check(&registry);
        assert!(problems(&findings).is_empty(), "{findings:?}");
        assert!(
            findings
                .iter()
                .any(|finding| finding.severity == Severity::Gap
                    && finding.harness == Some("test-harness")),
            "{findings:?}"
        );
    }

    #[test]
    fn a_hand_edited_configuration_is_drift() {
        let fixture = Fixture::new("hand-edit");
        fixture.policy(POLICY);
        let registry = fixture.registry(&fixture.project());
        fixture.apply(&registry);
        fs::write(fixture.project().join(".harness.json"), "{\"deny\": []}\n").expect("edit");
        let findings = fixture.check(&registry);
        assert!(
            problems(&findings)
                .iter()
                .any(|finding| finding.message.contains("drift")),
            "{findings:?}"
        );
    }

    #[test]
    fn a_policy_changed_since_the_last_apply_is_drift() {
        let fixture = Fixture::new("policy-changed");
        fixture.policy(POLICY);
        let registry = fixture.registry(&fixture.project());
        fixture.apply(&registry);
        fixture.policy("schema_version = 1\n[paths]\ndeny = [\"C:/Other/**\"]\n");
        let findings = fixture.check(&registry);
        assert!(
            problems(&findings)
                .iter()
                .any(|finding| finding.message.contains("drift")),
            "{findings:?}"
        );
    }

    #[test]
    fn a_harness_igris_never_configured_is_not_reported() {
        let fixture = Fixture::new("not-applied");
        fixture.policy(POLICY);
        let findings = fixture.check(&fixture.registry(&fixture.project()));
        assert!(
            findings.iter().all(|finding| finding.harness.is_none()),
            "{findings:?}"
        );
    }
}
