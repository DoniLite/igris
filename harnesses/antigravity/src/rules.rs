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
/// slashes, no drive letter, `.` and `..` resolved. A trailing `/**` is
/// the folder itself, which covers what it holds; a bracketed single
/// character (`[[]`, how Igris escapes a literal `[`) is that character.
fn path_target(pattern: &str) -> Result<String, String> {
    let gap = |why: &str| {
        Err(format!(
            "path `{}` {why}; Antigravity rules take an absolute file or folder, so only Igris's hook covers it",
            pattern.escape_debug()
        ))
    };
    if pattern.chars().any(char::is_control) {
        return gap("holds a control character");
    }
    let slashed = pattern.replace('\\', "/");
    let slashed = slashed
        .strip_prefix("//?/")
        .or_else(|| slashed.strip_prefix("//./"))
        .unwrap_or(&slashed);
    let bytes = slashed.as_bytes();
    let has_drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
    if !(has_drive && (bytes.len() == 2 || bytes[2] == b'/') || slashed.starts_with('/')) {
        return gap("matches at any depth");
    }
    let normalized = igris::domain::path::normalize(slashed);
    let without_drive = if has_drive {
        &normalized[2..]
    } else {
        normalized.as_str()
    };
    let folder = if without_drive == "/**" {
        ""
    } else {
        without_drive.strip_suffix("/**").unwrap_or(without_drive)
    };
    let mut literal = String::new();
    let characters: Vec<char> = folder.chars().collect();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        if character == '[' && characters.get(index + 2) == Some(&']') {
            literal.push(characters[index + 1]);
            index += 3;
            continue;
        }
        if matches!(character, '*' | '?' | '[' | ']' | '{' | '}') {
            return gap("is a pattern");
        }
        if matches!(character, '(' | ')') {
            return gap("holds a parenthesis");
        }
        literal.push(character);
        index += 1;
    }
    let literal = literal.trim_end_matches('/');
    Ok(if literal.is_empty() {
        "/".to_owned()
    } else {
        literal.to_owned()
    })
}

/// A command pattern as a regex over the whole command line that matches
/// where Igris's own check does: on any segment between `&`, `|`, `;`, and
/// line breaks, after leading `NAME=value` assignments, with any run of
/// whitespace for a space. `*` and `?` stay inside one segment; literal
/// parentheses are written `\x28` and `\x29`, so the rule's own stay
/// balanced.
fn command_regex(pattern: &str) -> Result<String, String> {
    let gap = |why: &str| {
        Err(format!(
            "command `{}` {why}, which Igris does not translate for Antigravity",
            pattern.escape_debug()
        ))
    };
    if pattern
        .chars()
        .any(|character| character.is_control() && character != '\t')
    {
        return gap("holds a control character");
    }
    let collapsed = pattern.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return gap("is empty");
    }
    if collapsed.contains(['[', ']', '{', '}']) {
        return gap("uses wildcards beyond `*` and `?`");
    }
    let mut body = String::new();
    for character in collapsed.chars() {
        match character {
            ' ' => body.push_str(r"\s+"),
            '*' => body.push_str(r"[^&|;\n]*"),
            '?' => body.push_str(r"[^&|;\n]"),
            '(' => body.push_str(r"\x28"),
            ')' => body.push_str(r"\x29"),
            '\\' | '.' | '+' | '|' | '^' | '$' => {
                body.push('\\');
                body.push(character);
            }
            _ => body.push(character),
        }
    }
    Ok(format!(
        r"(?s)^(?:.*[&|;\n])?\s*(?:[A-Za-z0-9_]+=\S*\s+)*{body}\s*(?:[&|;\n].*)?$"
    ))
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
            if !value.is_object() {
                return Err(unreadable("it is not a JSON object".to_owned()));
            }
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
        // A link whose target is gone is not "no settings".
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                && user_settings.symlink_metadata().is_err() =>
        {
            None
        }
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
    fn paths_are_normalized_as_antigravity_compares_them() {
        let rendered = render(&[rules(
            &[
                "C:/",
                "C:/x/../Other/**",
                "C://Projects//Keys/**/",
                r"\\?\C:\Long\Path\**",
                r"\\.\D:\Device\file",
                "C:/a/[[]work[]]/data/**",
            ],
            &[],
            &[],
        )]);
        let reads: Vec<&str> = rendered
            .deny
            .iter()
            .filter_map(|rule| rule.strip_prefix("read_file("))
            .collect();
        assert_eq!(
            reads,
            [
                "/)",
                "/Other)",
                "/Projects/Keys)",
                "/Long/Path)",
                "/Device/file)",
                "/a/[work]/data)",
            ]
        );
        assert!(rendered.gaps.is_empty(), "{:?}", rendered.gaps);
    }

    #[test]
    fn patterns_antigravity_cannot_express_are_gaps() {
        let mut policy = rules(
            &[
                "**/.env*",
                "C:/Projects/*/secrets",
                "/a(b)/c",
                "notes.txt",
                "/a/b\nc",
            ],
            &["deploy [a-z]*", "", "  "],
            &[],
        );
        policy.commands.deny.push("rm\u{0}x".to_owned());
        let rendered = render(&[policy]);
        assert!(rendered.deny.is_empty(), "{:?}", rendered.deny);
        assert_eq!(rendered.gaps.len(), 9, "{:?}", rendered.gaps);
        assert!(rendered.gaps[0].contains("**/.env*"));
    }

    /// The regex inside a rendered `command(regex:...)` rule.
    fn regex_of(rule: &str) -> regex::Regex {
        let inner = rule
            .strip_prefix("command(regex:")
            .and_then(|rest| rest.strip_suffix(')'))
            .expect("a command regex rule");
        regex::Regex::new(inner).expect("valid regex")
    }

    #[test]
    fn command_rules_match_every_segment_as_igris_does() {
        let rendered = render(&[rules(
            &[],
            &["rm -rf*", "npm.cmd run (deploy)"],
            &["git push*", "terraform apply?"],
        )]);
        assert_eq!(rendered.deny.len(), 2);
        // Parentheses stay balanced, so no literal one closes the rule early.
        for rule in rendered.deny.iter().chain(&rendered.ask) {
            let mut depth = 0i32;
            for character in rule.chars() {
                depth += match character {
                    '(' => 1,
                    ')' => -1,
                    _ => 0,
                };
                assert!(depth >= 0, "{rule}");
            }
            assert_eq!(depth, 0, "{rule}");
        }
        let rm = regex_of(&rendered.deny[0]);
        for denied in [
            "rm -rf build",
            "rm -rf",
            "true && rm -rf build",
            "echo ok; rm -rf build",
            "FOO=1 BAR=x rm -rf build",
            "rm   -rf\tbuild",
            "echo start\nrm -rf build\necho done",
            "  rm -rf build",
            "rm -rf build | tee log",
        ] {
            assert!(rm.is_match(denied), "{denied:?} escaped {rm}");
        }
        for allowed in ["echo rm -rf", "trm -rf x", "rm -r x", "rm -f -r"] {
            assert!(!rm.is_match(allowed), "{allowed:?} matched {rm}");
        }
        let deploy = regex_of(&rendered.deny[1]);
        assert!(deploy.is_match("npm.cmd run (deploy)"));
        assert!(!deploy.is_match("npmXcmd run (deploy)"));
        let push = regex_of(&rendered.ask[0]);
        assert!(push.is_match("cd repo && git push origin main"));
        assert!(!push.is_match("git pull; echo push"));
        let apply = regex_of(&rendered.ask[1]);
        assert!(apply.is_match("terraform applyx"));
        assert!(!apply.is_match("terraform apply"));
        assert!(!apply.is_match("terraform apply;"), "? crossed a separator");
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
        let user = r#"{"theme": "dark", "permissions": {"allow": ["command(gh pr list)"], "deny": ["read_file(/home/me/.ssh)", "read_file(/srv/x)"], "ask": [], "future": true}}"#;
        let policy = [rules(&["/srv/x"], &["rm -rf*"], &["git push*"])];
        let ours = render(&policy);
        let settings = settings(&policy, Some(user))
            .expect("settings")
            .expect("some rules");
        let value: Value = serde_json::from_str(&settings).expect("json");
        assert_eq!(
            value,
            json!({"permissions": {
                "allow": ["command(gh pr list)"],
                "deny": ["read_file(/home/me/.ssh)", "read_file(/srv/x)", "write_file(/srv/x)", ours.deny[2]],
                "ask": [ours.ask[0]],
                "future": true,
            }})
        );
    }

    #[test]
    fn without_a_settings_file_igris_passes_only_its_rules() {
        let policy = [rules(&[], &["rm -rf*"], &[])];
        let settings = settings(&policy, None)
            .expect("settings")
            .expect("some rules");
        assert_eq!(
            serde_json::from_str::<Value>(&settings).expect("json"),
            json!({"permissions": {"deny": render(&policy).deny}})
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
            "[]",
            "123",
            "null",
        ] {
            let error = settings(&policy, Some(user)).expect_err(user);
            assert!(error.contains("settings.json"), "{error}");
        }
        // A byte order mark is not an error.
        assert!(settings(&policy, Some("\u{feff}{}")).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_broken_link_for_the_persons_settings_stops_the_task() {
        let dir = std::env::temp_dir().join(format!("igris-agy-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let link = dir.join("settings.json");
        std::os::unix::fs::symlink(dir.join("gone.json"), &link).expect("link");
        let policy = [rules(&[], &["rm -rf*"], &[])];
        assert!(task_policy(&policy, &dir, &link).is_err());
        std::fs::remove_dir_all(&dir).expect("cleanup");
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
