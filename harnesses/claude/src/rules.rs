//! Translation of Igris policy rules into Claude Code permission rules.

use igris::domain::policy::PolicyRules;

/// Claude Code permission rules generated from one policy.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PermissionRules {
    pub deny: Vec<String>,
    pub ask: Vec<String>,
}

/// Renders deny and ask rules. A denied path denies both reading and
/// editing; Claude Code applies `Edit` rules to every file-editing tool.
pub fn render(rules: &PolicyRules) -> Result<PermissionRules, String> {
    let mut rendered = PermissionRules::default();
    for pattern in &rules.paths.deny {
        let path = path_pattern(pattern)?;
        rendered.deny.push(format!("Read({path})"));
        rendered.deny.push(format!("Edit({path})"));
    }
    for pattern in &rules.commands.deny {
        rendered
            .deny
            .push(format!("Bash({})", command_pattern(pattern)?));
    }
    for pattern in &rules.commands.ask {
        rendered
            .ask
            .push(format!("Bash({})", command_pattern(pattern)?));
    }
    Ok(rendered)
}

/// Claude Code writes absolute paths with a `//` prefix and Windows drives
/// as `//c/...`. Relative patterns match at any depth in deny rules.
fn path_pattern(pattern: &str) -> Result<String, String> {
    if pattern.contains(['(', ')']) {
        return Err(format!(
            "path pattern `{pattern}` cannot be expressed as a Claude Code rule"
        ));
    }
    let path = pattern.replace('\\', "/");
    let bytes = path.as_bytes();
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        return Ok(format!("//{drive}{}", &path[2..]));
    }
    if path.starts_with('/') {
        return Ok(format!("/{path}"));
    }
    Ok(path)
}

/// Claude Code Bash rules support only the `*` wildcard.
fn command_pattern(pattern: &str) -> Result<String, String> {
    if pattern.contains(['?', '[', ']', '{', '}', '(', ')']) {
        return Err(format!(
            "command pattern `{pattern}` uses wildcards Claude Code cannot express; use only `*`"
        ));
    }
    Ok(pattern.split_whitespace().collect::<Vec<_>>().join(" "))
}

#[cfg(test)]
mod tests {
    use super::*;
    use igris::domain::policy::{CommandRules, PathRules, SCHEMA_VERSION};

    fn rules(paths_deny: &[&str], ask: &[&str], deny: &[&str]) -> PolicyRules {
        let to_vec = |items: &[&str]| items.iter().map(|item| item.to_string()).collect();
        PolicyRules {
            schema_version: SCHEMA_VERSION,
            paths: PathRules {
                deny: to_vec(paths_deny),
            },
            commands: CommandRules {
                ask: to_vec(ask),
                deny: to_vec(deny),
            },
            ssh: Default::default(),
        }
    }

    #[test]
    fn a_denied_windows_path_denies_reads_and_edits() {
        let rendered = render(&rules(&["C:/Projects/OBAAS/**"], &[], &[])).expect("render");
        assert_eq!(
            rendered.deny,
            vec![
                "Read(//c/Projects/OBAAS/**)".to_owned(),
                "Edit(//c/Projects/OBAAS/**)".to_owned()
            ]
        );
    }

    #[test]
    fn backslashes_in_a_windows_pattern_are_converted() {
        let rendered = render(&rules(&[r"D:\Work\**"], &[], &[])).expect("render");
        assert_eq!(rendered.deny[0], "Read(//d/Work/**)");
    }

    #[test]
    fn a_denied_unix_path_uses_the_root_prefix() {
        let rendered = render(&rules(&["/home/me/secrets/**"], &[], &[])).expect("render");
        assert_eq!(rendered.deny[0], "Read(//home/me/secrets/**)");
    }

    #[test]
    fn a_relative_pattern_is_kept_and_matches_at_any_depth() {
        let rendered = render(&rules(&["**/.env*"], &[], &[])).expect("render");
        assert_eq!(rendered.deny[0], "Read(**/.env*)");
    }

    #[test]
    fn command_rules_become_bash_rules() {
        let rendered = render(&rules(&[], &["git push*"], &["rm -rf*"])).expect("render");
        assert_eq!(rendered.deny, vec!["Bash(rm -rf*)".to_owned()]);
        assert_eq!(rendered.ask, vec!["Bash(git push*)".to_owned()]);
    }

    #[test]
    fn a_command_pattern_claude_cannot_express_is_rejected() {
        let error = render(&rules(&[], &["git [ps]ush"], &[])).expect_err("unsupported");
        assert!(error.contains("git [ps]ush"), "{error}");
    }

    #[test]
    fn a_pattern_with_a_parenthesis_is_rejected() {
        assert!(render(&rules(&["C:/a)b/**"], &[], &[])).is_err());
    }
}
