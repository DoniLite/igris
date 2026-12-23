//! Igris policies as Antigravity permission rules for one task, passed
//! with `agy --settings` (spec 0013 A3). Antigravity has one user
//! `settings.json` for every project, so Igris never writes there: a task
//! gets its project's rules for its session only.

use igris::domain::policy::PolicyRules;
use igris::domain::task::TaskPolicy;
use serde_json::{Map, Value, json};
use std::path::Path;

/// Antigravity rules rendered from policies, and the patterns they cannot
/// express.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rendered {
    pub deny: Vec<String>,
    pub ask: Vec<String>,
    pub gaps: Vec<String>,
}

/// Renders deny and ask rules. A denied path becomes `read_file` and
/// `write_file` rules on an absolute file or folder (a folder covers what
/// it holds); Antigravity takes no pattern, so other path patterns are
/// gaps. A command pattern becomes a whole-line `regex:` rule, the form
/// that works on Windows and POSIX shells alike.
pub fn render(policies: &[PolicyRules]) -> Rendered {
    let mut rendered = Rendered::default();
    let add = |list: &mut Vec<String>, rule: String| {
        if !list.contains(&rule) {
            list.push(rule);
        }
    };
    for rules in policies {
        for pattern in &rules.paths.deny {
            match path_target(pattern) {
                Ok(path) => {
                    add(&mut rendered.deny, format!("read_file({path})"));
                    add(&mut rendered.deny, format!("write_file({path})"));
                }
                Err(gap) => add(&mut rendered.gaps, gap),
            }
        }
        for (patterns, list) in [
            (&rules.commands.deny, &mut rendered.deny),
            (&rules.commands.ask, &mut rendered.ask),
        ] {
            for pattern in patterns {
                match command_regex(pattern) {
                    Ok(regex) => add(list, format!("command(regex:{regex})")),
                    Err(gap) => add(&mut rendered.gaps, gap),
                }
            }
        }
    }
    rendered
}

/// An absolute file or folder, as Antigravity compares them: forward
/// slashes, no drive letter.
fn path_target(pattern: &str) -> Result<String, String> {
    let path = pattern.replace('\\', "/");
    let bytes = path.as_bytes();
    let without_drive = if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'/'
    {
        &path[2..]
    } else if path.starts_with('/') {
        path.as_str()
    } else {
        return Err(format!(
            "path `{pattern}` matches at any depth; Antigravity rules take an absolute file or folder, so only Igris's hook covers it"
        ));
    };
    let folder = without_drive.strip_suffix("/**").unwrap_or(without_drive);
    if folder.is_empty() || folder.contains(['*', '?', '[', ']', '{', '}', '(', ')']) {
        return Err(format!(
            "path `{pattern}` is a pattern; Antigravity rules take an absolute file or folder, so only Igris's hook covers it"
        ));
    }
    Ok(folder.trim_end_matches('/').to_owned())
}

/// A glob with `*` and `?` as a regex over the whole command line.
fn command_regex(pattern: &str) -> Result<String, String> {
    if pattern.contains(['[', ']', '{', '}']) {
        return Err(format!(
            "command `{pattern}` uses wildcards beyond `*` and `?`, which Igris does not translate for Antigravity"
        ));
    }
    let mut regex = String::new();
    for character in pattern.chars() {
        match character {
            '*' => regex.push_str(".*"),
            '?' => regex.push('.'),
            '\\' | '.' | '+' | '(' | ')' | '|' | '^' | '$' => {
                regex.push('\\');
                regex.push(character);
            }
            _ => regex.push(character),
        }
    }
    Ok(regex)
}

/// The `--settings` document for a task: the person's whole `permissions`
/// block from their `settings.json`, then Igris's deny and ask rules.
/// Whether `--settings` replaces or merges `permissions` is not
/// documented, so the person's rules are carried either way. `None` when
/// Igris has no rule to add. Unreadable permissions are an error: dropping
/// them would override the person's rules.
pub fn settings(policies: &[PolicyRules], user: Option<&str>) -> Result<Option<String>, String> {
    let rendered = render(policies);
    if rendered.deny.is_empty() && rendered.ask.is_empty() {
        return Ok(None);
    }
    let unreadable = |why: String| {
        format!(
            "cannot read your permissions in Antigravity's settings.json ({why}); Igris does not launch the task rather than drop them"
        )
    };
    let mut permissions = match user {
        None => Map::new(),
        Some(text) => {
            let value: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
                .map_err(|error| unreadable(error.to_string()))?;
            match value.get("permissions") {
                None | Some(Value::Null) => Map::new(),
                Some(Value::Object(permissions)) => permissions.clone(),
                Some(_) => return Err(unreadable("`permissions` is not an object".to_owned())),
            }
        }
    };
    for (key, ours) in [("deny", rendered.deny), ("ask", rendered.ask)] {
        let mut list: Vec<String> = match permissions.get(key) {
            None | Some(Value::Null) => Vec::new(),
            Some(Value::Array(items)) => items
                .iter()
                .map(|item| item.as_str().map(str::to_owned))
                .collect::<Option<_>>()
                .ok_or_else(|| unreadable(format!("`permissions.{key}` holds a non-string")))?,
            Some(_) => return Err(unreadable(format!("`permissions.{key}` is not a list"))),
        };
        for rule in ours {
            if !list.contains(&rule) {
                list.push(rule);
            }
        }
        if list.is_empty() {
            permissions.remove(key);
        } else {
            permissions.insert(key.to_owned(), json!(list));
        }
    }
    Ok(Some(json!({ "permissions": permissions }).to_string()))
}

/// Writes the task's settings file and returns `--settings <file>`, or no
/// argument when Igris has no rule to add. `user_settings` is the
/// person's `settings.json`; a missing file holds no rule.
pub fn task_policy(
    policies: &[PolicyRules],
    task_dir: &Path,
    user_settings: &Path,
) -> Result<TaskPolicy, String> {
    let rendered = render(policies);
    if rendered.deny.is_empty() && rendered.ask.is_empty() {
        return Ok(TaskPolicy {
            args: Vec::new(),
            gaps: rendered.gaps,
        });
    }
    let user = match std::fs::read_to_string(user_settings) {
        Ok(text) => Some(text),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => {
            return Err(format!(
                "cannot read {}: {error}; Igris does not launch the task rather than drop your Antigravity permissions",
                user_settings.display()
            ));
        }
    };
    let gaps = rendered.gaps;
    let Some(document) = settings(policies, user.as_deref())? else {
        return Ok(TaskPolicy {
            args: Vec::new(),
            gaps,
        });
    };
    let file = task_dir.join("antigravity-settings.json");
    std::fs::write(&file, document)
        .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    Ok(TaskPolicy {
        args: vec!["--settings".to_owned(), file.display().to_string()],
        gaps,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rules(paths: &[&str], deny: &[&str], ask: &[&str]) -> PolicyRules {
        let list = |items: &[&str]| {
            items
                .iter()
                .map(|item| format!("{item:?}"))
                .collect::<Vec<_>>()
                .join(", ")
        };
        toml::from_str(&format!(
            "schema_version = 1\n[paths]\ndeny = [{}]\n[commands]\ndeny = [{}]\nask = [{}]\n",
            list(paths),
            list(deny),
            list(ask)
        ))
        .expect("rules")
    }

    #[test]
    fn folders_and_files_become_read_and_write_rules_without_the_drive() {
        let rendered = render(&[rules(
            &["C:/Projects/Other/**", "D:\\keys\\id.pem", "/srv/secrets"],
            &[],
            &[],
        )]);
        assert_eq!(
            rendered.deny,
            [
                "read_file(/Projects/Other)",
                "write_file(/Projects/Other)",
                "read_file(/keys/id.pem)",
                "write_file(/keys/id.pem)",
                "read_file(/srv/secrets)",
                "write_file(/srv/secrets)",
            ]
        );
        assert!(rendered.gaps.is_empty(), "{:?}", rendered.gaps);
    }

    #[test]
    fn patterns_antigravity_cannot_express_are_gaps() {
        let rendered = render(&[rules(
            &["**/.env*", "C:/Projects/*/secrets", "/a(b)/c", "notes.txt"],
            &["deploy [a-z]*"],
            &[],
        )]);
        assert!(rendered.deny.is_empty(), "{:?}", rendered.deny);
        assert_eq!(rendered.gaps.len(), 5, "{:?}", rendered.gaps);
        assert!(rendered.gaps[0].contains("**/.env*"));
    }

    #[test]
    fn command_patterns_become_whole_line_regex_rules() {
        let rendered = render(&[rules(
            &[],
            &["rm -rf*", "npm.cmd run deploy"],
            &["git push*", "terraform apply?"],
        )]);
        assert_eq!(
            rendered.deny,
            [
                "command(regex:rm -rf.*)",
                r"command(regex:npm\.cmd run deploy)",
            ]
        );
        assert_eq!(
            rendered.ask,
            [
                "command(regex:git push.*)",
                "command(regex:terraform apply.)"
            ]
        );
    }

    #[test]
    fn the_same_rule_from_two_policies_appears_once() {
        let one = rules(&["/srv/x"], &["rm -rf*"], &[]);
        let two = rules(&["/srv/x"], &["rm -rf*"], &[]);
        let rendered = render(&[one, two]);
        assert_eq!(rendered.deny.len(), 3, "{:?}", rendered.deny);
    }

    #[test]
    fn the_persons_permissions_come_first_and_igris_only_adds_deny_and_ask() {
        let user = r#"{"theme": "dark", "permissions": {"allow": ["command(gh pr list)"], "deny": ["read_file(/home/me/.ssh)", "command(regex:rm -rf.*)"], "ask": [], "future": true}}"#;
        let settings = settings(
            &[rules(&["/srv/x"], &["rm -rf*"], &["git push*"])],
            Some(user),
        )
        .expect("settings")
        .expect("some rules");
        let value: Value = serde_json::from_str(&settings).expect("json");
        assert_eq!(
            value,
            json!({"permissions": {
                "allow": ["command(gh pr list)"],
                "deny": ["read_file(/home/me/.ssh)", "command(regex:rm -rf.*)", "read_file(/srv/x)", "write_file(/srv/x)"],
                "ask": ["command(regex:git push.*)"],
                "future": true,
            }})
        );
    }

    #[test]
    fn without_a_settings_file_igris_passes_only_its_rules() {
        let settings = settings(&[rules(&[], &["rm -rf*"], &[])], None)
            .expect("settings")
            .expect("some rules");
        assert_eq!(
            serde_json::from_str::<Value>(&settings).expect("json"),
            json!({"permissions": {"deny": ["command(regex:rm -rf.*)"]}})
        );
    }

    #[test]
    fn without_a_rule_to_add_nothing_is_passed() {
        assert_eq!(settings(&[], Some("{}")).expect("settings"), None);
        assert_eq!(
            settings(&[rules(&["**/.env*"], &[], &[])], Some("not json")).expect("settings"),
            None
        );
    }

    #[test]
    fn unreadable_person_permissions_stop_the_task_rather_than_drop_them() {
        let policy = [rules(&[], &["rm -rf*"], &[])];
        for user in [
            "not json",
            r#"{"permissions": []}"#,
            r#"{"permissions": {"deny": "read_file(/x)"}}"#,
            r#"{"permissions": {"deny": [1]}}"#,
        ] {
            let error = settings(&policy, Some(user)).expect_err(user);
            assert!(error.contains("settings.json"), "{error}");
        }
        // A byte order mark is not an error.
        assert!(settings(&policy, Some("\u{feff}{}")).is_ok());
    }

    #[test]
    fn a_task_gets_its_settings_file_and_the_flag_that_points_at_it() {
        let dir = std::env::temp_dir().join(format!("igris-agy-rules-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let user = dir.join("user-settings.json");
        std::fs::write(&user, r#"{"permissions": {"deny": ["read_file(/mine)"]}}"#).expect("user");
        let policy = [rules(&["/srv/x", "**/.env*"], &[], &[])];
        let task = task_policy(&policy, &dir, &user).expect("policy");
        let file = dir.join("antigravity-settings.json");
        assert_eq!(
            task.args,
            ["--settings".to_owned(), file.display().to_string()]
        );
        let written: Value =
            serde_json::from_str(&std::fs::read_to_string(&file).expect("file")).expect("json");
        assert_eq!(written["permissions"]["deny"][0], "read_file(/mine)");
        assert_eq!(task.gaps.len(), 1, "{:?}", task.gaps);

        // A missing user file is no rule of the person's.
        let task = task_policy(&policy, &dir, &dir.join("absent.json")).expect("policy");
        assert_eq!(task.args.len(), 2);
        // Nothing to add: no flag, no file.
        std::fs::remove_file(&file).expect("remove");
        let task = task_policy(&[], &dir, &user).expect("policy");
        assert!(task.args.is_empty() && !file.exists());
        std::fs::remove_dir_all(&dir).expect("cleanup");
    }
}
