//! Policy operations: load the policy of the active context and decide on a
//! harness action. Igris has no opinion outside registered projects and for
//! contexts without a policy file. Policies live in one `<context>.toml`
//! file per context, in a machine-local directory.

use crate::adapters::policy_file;
use crate::application::project_files;
use crate::domain::policy::{Action, Decision, Policy, PolicyRules};
use crate::domain::registry::Registry;
use std::path::Path;

/// Loads and compiles the policy of `context`, if one exists.
pub fn load(dir: &Path, context: &str) -> Result<Option<Policy>, String> {
    Ok(read(dir, context)?.map(|(_, policy)| policy))
}

/// Loads the validated rules of `context`, for harness integrations that
/// translate them into harness configuration.
pub fn load_rules(dir: &Path, context: &str) -> Result<Option<PolicyRules>, String> {
    Ok(read(dir, context)?.map(|(rules, _)| rules))
}

fn read(dir: &Path, context: &str) -> Result<Option<(PolicyRules, Policy)>, String> {
    if context.is_empty()
        || !context
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '_'))
    {
        return Err(format!(
            "context name `{context}` must use only letters, digits, '-' or '_'"
        ));
    }
    let path = dir.join(format!("{context}.toml"));
    let Some(contents) = policy_file::read_if_exists(&path)? else {
        return Ok(None);
    };
    let rules: PolicyRules = toml::from_str(&contents)
        .map_err(|error| format!("invalid policy {}: {error}", path.display()))?;
    let policy = Policy::compile(&rules)
        .map_err(|error| format!("invalid policy {}: {error}", path.display()))?;
    Ok(Some((rules, policy)))
}

/// Decides on `action`, performed by a harness working in `cwd`. A path
/// is judged by the policy of the project containing it and by the policy
/// of the project `cwd` belongs to, the strictest winning, so a harness
/// started outside a project still meets that project's policy. A command
/// is judged by the policy of `cwd`'s project. Relative action paths are
/// resolved against `cwd`.
pub fn decide(
    registry: &Registry,
    dir: &Path,
    cwd: &str,
    action: Action<'_>,
) -> Result<Decision, String> {
    decide_focused(registry, dir, cwd, None, action)
}

/// As [`decide`], for a session focused on the project `focus` (spec
/// 0011): its policy judges every action as the working project's does.
pub fn decide_focused(
    registry: &Registry,
    dir: &Path,
    cwd: &str,
    focus: Option<&str>,
    action: Action<'_>,
) -> Result<Decision, String> {
    let working = registry.project_containing(cwd);
    let focused = focus.and_then(|id| registry.projects.iter().find(|project| project.id == id));
    let (path, target) = match action {
        Action::Read(path) | Action::Write(path) => {
            let path = absolute(cwd, path);
            let target = registry.project_containing(&path);
            (Some(path), target)
        }
        Action::Command(_) => (None, None),
    };
    // Outside every checkout, a context folder of the workspace follows its
    // context's policy (spec 0027 C2); it has no project policies.
    let place_at = |path: &str| {
        registry
            .space_root()
            .and_then(|space| super::context::context_place(space, Path::new(path)).ok())
            .flatten()
    };
    let working_place = working.is_none().then(|| place_at(cwd)).flatten();
    let target_place = match (&path, target) {
        (Some(path), None) => place_at(path),
        _ => None,
    };
    let mut organizations: Vec<&str> = [&working_place, &target_place]
        .into_iter()
        .flatten()
        .map(|place| place.organization.as_str())
        .collect();
    organizations.dedup();
    let mut checkouts: Vec<&str> = Vec::new();
    for project in [working, focused, target].into_iter().flatten() {
        if !organizations.contains(&project.organization.as_str()) {
            organizations.push(&project.organization);
        }
        if !checkouts.contains(&project.path.as_str()) {
            checkouts.push(&project.path);
        }
    }
    let mut policies = Vec::new();
    for organization in organizations {
        policies.extend(load(dir, organization)?);
    }
    // A project's own `.igris/policies/` (layer 4) only add restrictions.
    for checkout in checkouts {
        policies.extend(project_files::policies(Path::new(checkout))?);
    }
    let decisions = policies
        .iter()
        .map(|policy| match (action, path.as_deref()) {
            (Action::Read(_), Some(path)) => policy.evaluate(Action::Read(path)),
            (Action::Write(_), Some(path)) => policy.evaluate(Action::Write(path)),
            _ => policy.evaluate(action),
        });
    Ok(Decision::strictest(decisions))
}

/// Decides on every action of one tool call; the strictest decision wins.
pub fn decide_all(
    registry: &Registry,
    dir: &Path,
    cwd: &str,
    focus: Option<&str>,
    actions: &[Action<'_>],
) -> Result<Decision, String> {
    let decisions = actions
        .iter()
        .map(|action| decide_focused(registry, dir, cwd, focus, *action))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Decision::strictest(decisions))
}

fn absolute(cwd: &str, path: &str) -> String {
    let bytes = path.as_bytes();
    let has_drive = bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\');
    if has_drive || path.starts_with(['/', '\\']) {
        path.to_owned()
    } else {
        format!("{cwd}/{path}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("igris-policy-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }

        fn write(&self, file: &str, contents: &str) {
            fs::write(self.0.join(file), contents).expect("write policy");
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn registry() -> Registry {
        toml::from_str(
            r#"
schema_version = 1
[machine]
id = "m"
os = "windows"
[control_plane]
remote = "r"
revision = "main"
[[projects]]
id = "app"
organization = "Gurren"
remote = "r"
revision = "main"
path = "C:/Projects/Gurren/app"
[[projects]]
id = "api"
organization = "OBAAS"
remote = "r"
revision = "main"
path = "C:/Projects/OBAAS/api"
"#,
        )
        .expect("test registry parses")
    }

    const GURREN: &str = r#"
schema_version = 1
[paths]
deny = ["C:/Projects/OBAAS/**", "**/.env*"]
[commands]
ask = ["git push*"]
"#;

    #[test]
    fn a_project_s_own_policies_apply_with_no_context_policy() {
        let dir = TempDir::new("dotigris");
        let checkout = dir.0.join("lib");
        let policies = checkout.join(".igris/policies");
        fs::create_dir_all(&policies).expect("dir");
        fs::write(
            policies.join("data.toml"),
            "schema_version = 1\n[paths]\ndeny = [\"data/prod/**\"]\n[commands]\nask = [\"terraform apply*\"]\n",
        )
        .expect("policy");
        let root = checkout.display().to_string().replace('\\', "/");
        let registry: Registry = toml::from_str(&format!(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[[projects]]\nid = \"lib\"\norganization = \"oss\"\nremote = \"r\"\nrevision = \"main\"\npath = '{root}'\n"
        ))
        .expect("registry");
        let read = decide(
            &registry,
            &dir.0.join("policies"),
            "C:/Users/me",
            Action::Read(&format!("{root}/data/prod/users.csv")),
        )
        .expect("decision");
        assert!(matches!(read, Decision::Deny(_)), "{read:?}");
        let command = decide(
            &registry,
            &dir.0.join("policies"),
            &root,
            Action::Command("terraform apply"),
        )
        .expect("decision");
        assert!(matches!(command, Decision::Ask(_)), "{command:?}");
    }

    #[test]
    fn a_context_folder_of_the_workspace_follows_its_context_policy() {
        use crate::domain::space::WorkspaceKind;
        let dir = TempDir::new("place");
        dir.write("Gurren.toml", GURREN);
        let space = dir.0.join("space");
        crate::application::space::init(&space, WorkspaceKind::Personal, "Doni").expect("init");
        let folder = space.join("contexts/gurren-folder");
        fs::create_dir_all(folder.join("notes")).expect("folder");
        fs::write(
            folder.join("context.toml"),
            "type = \"context\"\nschema = 1\nid = \"Gurren\"\nkind = \"employer\"\n",
        )
        .expect("context");
        crate::application::space::check(&space).expect("check");
        let root = space.display().to_string().replace('\\', "/");
        let registry: Registry = toml::from_str(&format!(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{root}'\n"
        ))
        .expect("registry");
        let inside = format!("{root}/contexts/gurren-folder/notes");
        let command = decide(
            &registry,
            &dir.0,
            &inside,
            Action::Command("git push origin main"),
        )
        .expect("decision");
        assert!(matches!(command, Decision::Ask(_)), "{command:?}");
        let write = decide(
            &registry,
            &dir.0,
            "C:/Users/me",
            Action::Write(&format!("{inside}/.env")),
        )
        .expect("decision");
        assert!(
            matches!(write, Decision::Deny(_)),
            "a file of the folder: {write:?}"
        );
        let elsewhere = decide(
            &registry,
            &dir.0,
            &format!("{root}/me"),
            Action::Command("git push origin main"),
        )
        .expect("decision");
        assert_eq!(elsewhere, Decision::NoObjection);
    }

    #[test]
    fn the_working_context_policy_denies_another_organization() {
        let dir = TempDir::new("cross-org");
        dir.write("Gurren.toml", GURREN);
        let decision = decide(
            &registry(),
            &dir.0,
            "C:/Projects/Gurren/app",
            Action::Read("C:/Projects/OBAAS/api/main.rs"),
        )
        .expect("decision");
        assert!(matches!(decision, Decision::Deny(_)), "{decision:?}");
    }

    #[test]
    fn a_path_is_judged_by_its_project_even_from_outside_every_project() {
        let dir = TempDir::new("outside");
        dir.write("Gurren.toml", GURREN);
        let decision = decide(
            &registry(),
            &dir.0,
            "C:/Users/me",
            Action::Write("C:/Projects/Gurren/app/.env"),
        )
        .expect("decision");
        assert!(matches!(decision, Decision::Deny(_)), "{decision:?}");
        let relative = decide(
            &registry(),
            &dir.0,
            "C:/Users/me",
            Action::Read("../../Projects/Gurren/app/.env.local"),
        )
        .expect("decision");
        assert!(matches!(relative, Decision::Deny(_)), "{relative:?}");
    }

    #[test]
    fn a_path_in_another_project_gets_that_project_s_policy_too() {
        let dir = TempDir::new("other-project");
        dir.write("Gurren.toml", GURREN);
        let decision = decide(
            &registry(),
            &dir.0,
            "C:/Projects/OBAAS/api",
            Action::Read("C:/Projects/Gurren/app/.env"),
        )
        .expect("decision");
        assert!(matches!(decision, Decision::Deny(_)), "{decision:?}");
        let escaping = decide(
            &registry(),
            &dir.0,
            "C:/Users/me",
            Action::Read("C:/Projects/OBAAS/api/../../Gurren/app/.env"),
        )
        .expect("decision");
        assert!(matches!(escaping, Decision::Deny(_)), "{escaping:?}");
    }

    #[test]
    fn the_session_s_focus_judges_like_the_working_project() {
        let dir = TempDir::new("focus");
        dir.write("Gurren.toml", GURREN);
        let command = decide_focused(
            &registry(),
            &dir.0,
            "C:/Users/me",
            Some("app"),
            Action::Command("git push origin main"),
        )
        .expect("decision");
        assert!(matches!(command, Decision::Ask(_)), "{command:?}");
        let other_organization = decide_focused(
            &registry(),
            &dir.0,
            "C:/Users/me",
            Some("app"),
            Action::Read("C:/Projects/OBAAS/api/main.rs"),
        )
        .expect("decision");
        assert!(
            matches!(other_organization, Decision::Deny(_)),
            "{other_organization:?}"
        );
        let unknown = decide_focused(
            &registry(),
            &dir.0,
            "C:/Users/me",
            Some("removed"),
            Action::Command("git push origin main"),
        )
        .expect("decision");
        assert_eq!(unknown, Decision::NoObjection);
    }

    #[test]
    fn commands_outside_every_project_get_no_objection() {
        let dir = TempDir::new("command-outside");
        dir.write("Gurren.toml", GURREN);
        let decision = decide(
            &registry(),
            &dir.0,
            "C:/Users/me",
            Action::Command("git push origin main"),
        )
        .expect("decision");
        assert_eq!(decision, Decision::NoObjection);
    }

    #[test]
    fn relative_paths_are_resolved_against_the_working_directory() {
        let dir = TempDir::new("relative");
        dir.write("Gurren.toml", GURREN);
        let decision = decide(
            &registry(),
            &dir.0,
            "C:/Projects/Gurren/app/src",
            Action::Read("../../../OBAAS/api/main.rs"),
        )
        .expect("decision");
        assert!(matches!(decision, Decision::Deny(_)), "{decision:?}");
    }

    #[test]
    fn commands_follow_the_working_context_policy() {
        let dir = TempDir::new("command");
        dir.write("Gurren.toml", GURREN);
        let decision = decide(
            &registry(),
            &dir.0,
            "C:/Projects/Gurren/app",
            Action::Command("git push origin main"),
        )
        .expect("decision");
        assert!(matches!(decision, Decision::Ask(_)), "{decision:?}");
    }

    #[test]
    fn one_denied_action_denies_the_whole_tool_call() {
        let dir = TempDir::new("all");
        dir.write("Gurren.toml", GURREN);
        let decision = decide_all(
            &registry(),
            &dir.0,
            "C:/Projects/Gurren/app",
            None,
            &[
                Action::Write("src/main.rs"),
                Action::Write("C:/Projects/OBAAS/api/main.rs"),
            ],
        )
        .expect("decision");
        assert!(matches!(decision, Decision::Deny(_)), "{decision:?}");
    }

    #[test]
    fn outside_registered_projects_igris_has_no_objection() {
        let dir = TempDir::new("unregistered");
        dir.write("Gurren.toml", GURREN);
        let decision = decide(
            &registry(),
            &dir.0,
            "C:/Users/me/scratch",
            Action::Read("C:/Projects/OBAAS/api/main.rs"),
        )
        .expect("decision");
        assert_eq!(decision, Decision::NoObjection);
    }

    #[test]
    fn a_context_without_a_policy_file_has_no_objection() {
        let dir = TempDir::new("no-file");
        assert!(load(&dir.0, "Gurren").expect("load").is_none());
    }

    #[test]
    fn an_existing_policy_file_is_loaded() {
        let dir = TempDir::new("load");
        dir.write("Gurren.toml", GURREN);
        assert!(load(&dir.0, "Gurren").expect("load").is_some());
    }

    #[test]
    fn a_malformed_policy_names_its_file() {
        let dir = TempDir::new("malformed");
        dir.write("Gurren.toml", "schema_version = 1\n[paths]\nunknown = []\n");
        let error = load(&dir.0, "Gurren").expect_err("unknown field is an error");
        assert!(error.contains("Gurren.toml"), "{error}");
    }

    #[test]
    fn raw_rules_are_returned_for_harness_integrations() {
        let dir = TempDir::new("rules");
        dir.write("Gurren.toml", GURREN);
        let rules = load_rules(&dir.0, "Gurren")
            .expect("load")
            .expect("policy exists");
        assert_eq!(rules.commands.ask, vec!["git push*".to_owned()]);
    }

    #[test]
    fn raw_rules_are_validated_before_being_returned() {
        let dir = TempDir::new("rules-invalid");
        dir.write(
            "Gurren.toml",
            "schema_version = 1\n[paths]\ndeny = [\"C:/[\"]\n",
        );
        assert!(load_rules(&dir.0, "Gurren").is_err());
    }

    #[test]
    fn a_context_name_cannot_point_outside_the_policy_directory() {
        let dir = TempDir::new("traversal");
        let error = load(&dir.0, "../secrets").expect_err("unsafe context name");
        assert!(error.contains("context"), "{error}");
    }
}
