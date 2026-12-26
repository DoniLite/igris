//! Per-context control policy.
//!
//! Igris only adds restrictions to a harness. A decision is therefore
//! `Deny`, `Ask`, or `NoObjection`; there is deliberately no "allow" that
//! could skip a harness or organization prompt.

use crate::domain::path::normalize as normalize_path;
use serde::{Deserialize, Serialize};

pub const SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PolicyRules {
    pub schema_version: u32,
    #[serde(default)]
    pub paths: PathRules,
    #[serde(default)]
    pub commands: CommandRules,
    /// `igris ssh` to the servers of the workspace (spec 0028 A3), by
    /// server id, or `*` for all of them.
    #[serde(default)]
    pub ssh: ServerRules,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct PathRules {
    #[serde(default)]
    pub deny: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct CommandRules {
    #[serde(default)]
    pub ask: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct ServerRules {
    #[serde(default)]
    pub ask: Vec<String>,
    #[serde(default)]
    pub deny: Vec<String>,
}

/// A local action a harness is about to perform.
#[derive(Debug, Clone, Copy)]
pub enum Action<'a> {
    Read(&'a str),
    Write(&'a str),
    Command(&'a str),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Decision {
    NoObjection,
    Ask(String),
    Deny(String),
}

impl Decision {
    /// Combines decisions on several actions of one tool call: any denial
    /// wins, then any request for confirmation.
    pub fn strictest(decisions: impl IntoIterator<Item = Decision>) -> Decision {
        let mut result = Decision::NoObjection;
        for decision in decisions {
            match (&result, &decision) {
                (Decision::Deny(_), _) => {}
                (_, Decision::Deny(_)) => result = decision,
                (Decision::NoObjection, Decision::Ask(_)) => result = decision,
                _ => {}
            }
        }
        result
    }
}

/// A validated policy with compiled matchers.
#[derive(Debug)]
pub struct Policy {
    denied_paths: Rules,
    denied_commands: Rules,
    asked_commands: Rules,
    denied_servers: Vec<String>,
    asked_servers: Vec<String>,
}

impl Policy {
    pub fn compile(rules: &PolicyRules) -> Result<Self, String> {
        if rules.schema_version != SCHEMA_VERSION {
            return Err(format!(
                "unsupported policy schema {}; this build supports {}",
                rules.schema_version, SCHEMA_VERSION
            ));
        }
        for server in rules.ssh.ask.iter().chain(&rules.ssh.deny) {
            if server != "*" && !crate::domain::peer::is_plain_name(server) {
                return Err(format!("ssh rule `{server}` must be a server id or `*`"));
            }
        }
        Ok(Policy {
            denied_servers: rules.ssh.deny.clone(),
            asked_servers: rules.ssh.ask.clone(),
            denied_paths: Rules::compile(&rules.paths.deny, Target::Path)?,
            denied_commands: Rules::compile(&rules.commands.deny, Target::Command)?,
            asked_commands: Rules::compile(&rules.commands.ask, Target::Command)?,
        })
    }

    pub fn evaluate(&self, action: Action<'_>) -> Decision {
        match action {
            Action::Read(path) | Action::Write(path) => {
                match self.denied_paths.first_match(&normalize_path(path)) {
                    Some(rule) => Decision::Deny(format!("path denied by Igris rule `{rule}`")),
                    None => Decision::NoObjection,
                }
            }
            Action::Command(command) => self.evaluate_command(command),
        }
    }

    fn evaluate_command(&self, command: &str) -> Decision {
        let segments = command_segments(command);
        let servers: Vec<String> = segments.iter().filter_map(|s| ssh_target(s)).collect();
        for segment in &segments {
            if let Some(rule) = self.denied_commands.first_match(segment) {
                return Decision::Deny(format!("command denied by Igris rule `{rule}`"));
            }
        }
        for server in &servers {
            if let Some(rule) = server_rule(&self.denied_servers, server) {
                return Decision::Deny(format!(
                    "igris ssh to `{server}` denied by Igris rule `ssh.{rule}`"
                ));
            }
        }
        for segment in &segments {
            if let Some(rule) = self.asked_commands.first_match(segment) {
                return Decision::Ask(format!("command needs confirmation (Igris rule `{rule}`)"));
            }
        }
        for server in &servers {
            if let Some(rule) = server_rule(&self.asked_servers, server) {
                return Decision::Ask(format!(
                    "igris ssh to `{server}` needs confirmation (Igris rule `ssh.{rule}`)"
                ));
            }
        }
        Decision::NoObjection
    }
}

#[derive(Clone, Copy)]
enum Target {
    Path,
    Command,
}

#[derive(Debug)]
struct Rules {
    patterns: Vec<String>,
    set: globset::GlobSet,
}

impl Rules {
    fn compile(patterns: &[String], target: Target) -> Result<Self, String> {
        let mut builder = globset::GlobSetBuilder::new();
        for pattern in patterns {
            let source = match target {
                Target::Path => pattern.replace('\\', "/"),
                Target::Command => collapse_whitespace(pattern),
            };
            // Paths match without case: over-denying on a case-sensitive
            // file system is safe, under-denying on Windows is not.
            let glob = globset::GlobBuilder::new(&source)
                .case_insensitive(matches!(target, Target::Path))
                .literal_separator(matches!(target, Target::Path))
                .build()
                .map_err(|error| format!("invalid policy pattern `{pattern}`: {error}"))?;
            builder.add(glob);
        }
        let set = builder
            .build()
            .map_err(|error| format!("cannot compile policy patterns: {error}"))?;
        Ok(Rules {
            patterns: patterns.to_vec(),
            set,
        })
    }

    fn first_match(&self, candidate: &str) -> Option<&str> {
        self.set
            .matches(candidate)
            .into_iter()
            .min()
            .map(|index| self.patterns[index].as_str())
    }
}

/// Splits a shell command line on control operators and drops leading
/// `NAME=value` assignments. This is a best-effort reading for the dynamic
/// layer; the harness's static configuration remains the guarantee.
fn command_segments(command: &str) -> Vec<String> {
    command
        .split(['&', '|', ';', '\n'])
        .map(|segment| {
            let words: Vec<&str> = segment
                .split_whitespace()
                .skip_while(|word| is_assignment(word))
                .collect();
            words.join(" ")
        })
        .filter(|segment| !segment.is_empty())
        .collect()
}

/// The first rule of `rules` naming `server`: its id, or `*`.
fn server_rule<'a>(rules: &'a [String], server: &str) -> Option<&'a str> {
    rules
        .iter()
        .find(|rule| *rule == server)
        .or_else(|| rules.iter().find(|rule| *rule == "*"))
        .map(String::as_str)
}

/// The server a command segment runs `igris ssh` to, however Igris is
/// named: `igris`, a path to `igris.exe`, or `$IGRIS_EXE` as a kit has it.
fn ssh_target(segment: &str) -> Option<String> {
    let mut words = segment
        .split_whitespace()
        .map(|word| word.trim_matches(['"', '\'']));
    let program = words.next()?.to_ascii_lowercase();
    let name = program.rsplit(['/', '\\']).next().unwrap_or(&program);
    let igris = matches!(
        name,
        "igris" | "igris.exe" | "$igris_exe" | "${igris_exe}" | "$env:igris_exe" | "%igris_exe%"
    );
    if !igris || words.next()? != "ssh" {
        return None;
    }
    let mut skip = false;
    for word in words {
        if skip {
            skip = false;
        } else if word == "--" {
            return None;
        } else if word == "--project" || word == "--context" {
            skip = true;
        } else if !word.starts_with('-') {
            return Some(word.to_owned());
        }
    }
    None
}

fn is_assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| {
        !name.is_empty()
            && name
                .chars()
                .all(|character| character.is_ascii_alphanumeric() || character == '_')
    })
}

fn collapse_whitespace(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy(paths_deny: &[&str], ask: &[&str], deny: &[&str]) -> Policy {
        let to_vec = |items: &[&str]| items.iter().map(|item| item.to_string()).collect();
        Policy::compile(&PolicyRules {
            schema_version: SCHEMA_VERSION,
            paths: PathRules {
                deny: to_vec(paths_deny),
            },
            commands: CommandRules {
                ask: to_vec(ask),
                deny: to_vec(deny),
            },
            ssh: ServerRules::default(),
        })
        .expect("test policy compiles")
    }

    fn is_deny(decision: Decision) -> bool {
        matches!(decision, Decision::Deny(_))
    }

    fn is_ask(decision: Decision) -> bool {
        matches!(decision, Decision::Ask(_))
    }

    #[test]
    fn reading_a_denied_path_is_denied() {
        let policy = policy(&["C:/Projects/OBAAS/**"], &[], &[]);
        assert!(is_deny(
            policy.evaluate(Action::Read("C:/Projects/OBAAS/api/main.rs"))
        ));
    }

    #[test]
    fn writing_a_denied_path_is_denied() {
        let policy = policy(&["**/.env*"], &[], &[]);
        assert!(is_deny(
            policy.evaluate(Action::Write("C:/Projects/Gurren/app/.env.local"))
        ));
    }

    #[test]
    fn a_path_outside_every_rule_gets_no_objection() {
        let policy = policy(&["C:/Projects/OBAAS/**"], &[], &[]);
        assert_eq!(
            policy.evaluate(Action::Read("C:/Projects/Gurren/app/main.rs")),
            Decision::NoObjection
        );
    }

    #[test]
    fn parent_segments_cannot_escape_into_a_denied_path() {
        let policy = policy(&["C:/Projects/OBAAS/**"], &[], &[]);
        assert!(is_deny(policy.evaluate(Action::Read(
            "C:/Projects/Gurren/app/../../OBAAS/secret.rs"
        ))));
    }

    #[test]
    fn backslash_paths_match_forward_slash_patterns() {
        let policy = policy(&["C:/Projects/OBAAS/**"], &[], &[]);
        assert!(is_deny(
            policy.evaluate(Action::Read(r"C:\Projects\OBAAS\api\main.rs"))
        ));
    }

    #[test]
    fn path_matching_ignores_case() {
        let policy = policy(&["C:/Projects/OBAAS/**"], &[], &[]);
        assert!(is_deny(
            policy.evaluate(Action::Read("c:/projects/obaas/api/main.rs"))
        ));
    }

    #[test]
    fn a_command_matching_an_ask_rule_asks() {
        let policy = policy(&[], &["git push*"], &[]);
        assert!(is_ask(
            policy.evaluate(Action::Command("git push origin main"))
        ));
    }

    #[test]
    fn an_unmatched_command_gets_no_objection() {
        let policy = policy(&[], &["git push*"], &[]);
        assert_eq!(
            policy.evaluate(Action::Command("git status")),
            Decision::NoObjection
        );
    }

    #[test]
    fn a_deny_rule_wins_over_an_ask_rule() {
        let policy = policy(&[], &["rm *"], &["rm -rf*"]);
        assert!(is_deny(policy.evaluate(Action::Command("rm -rf build"))));
    }

    #[test]
    fn each_part_of_a_compound_command_is_checked() {
        let policy = policy(&[], &["git push*"], &[]);
        assert!(is_ask(policy.evaluate(Action::Command(
            "cargo test && git push origin main"
        ))));
        assert!(is_ask(
            policy.evaluate(Action::Command("echo done; git push"))
        ));
        assert!(is_ask(
            policy.evaluate(Action::Command("git status | git push"))
        ));
    }

    #[test]
    fn leading_environment_assignments_do_not_hide_a_command() {
        let policy = policy(&[], &["git push*"], &[]);
        assert!(is_ask(
            policy.evaluate(Action::Command("GIT_TRACE=1 git push"))
        ));
    }

    #[test]
    fn the_decision_names_the_matching_rule() {
        let policy = policy(&["C:/Projects/OBAAS/**"], &[], &[]);
        let Decision::Deny(reason) = policy.evaluate(Action::Read("C:/Projects/OBAAS/a.rs")) else {
            panic!("expected a denial");
        };
        assert!(reason.contains("C:/Projects/OBAAS/**"), "{reason}");
    }

    #[test]
    fn the_strictest_decision_wins() {
        let combined = Decision::strictest([
            Decision::NoObjection,
            Decision::Ask("confirm".into()),
            Decision::Deny("denied".into()),
        ]);
        assert_eq!(combined, Decision::Deny("denied".into()));
        let combined =
            Decision::strictest([Decision::NoObjection, Decision::Ask("confirm".into())]);
        assert_eq!(combined, Decision::Ask("confirm".into()));
        assert_eq!(Decision::strictest([]), Decision::NoObjection);
    }

    fn ssh_policy(ask: &[&str], deny: &[&str]) -> Policy {
        let rules: PolicyRules = toml::from_str(&format!(
            "schema_version = 1\n[ssh]\nask = {ask:?}\ndeny = {deny:?}\n"
        ))
        .expect("rules");
        Policy::compile(&rules).expect("compiles")
    }

    #[test]
    fn a_server_rule_judges_igris_ssh_to_that_server_however_igris_is_named() {
        let policy = ssh_policy(&["*"], &["stalwart"]);
        for command in [
            "igris ssh stalwart -- uptime",
            "C:/tools/igris.exe ssh stalwart",
            "IGRIS.EXE ssh --context gurren stalwart",
            "\"$IGRIS_EXE\" ssh stalwart -- df -h",
            "& $env:IGRIS_EXE ssh stalwart",
            "cd /srv && igris ssh --project=billing stalwart",
        ] {
            let decision = policy.evaluate(Action::Command(command));
            assert!(
                matches!(&decision, Decision::Deny(why) if why.contains("ssh.stalwart")),
                "{command}: {decision:?}"
            );
        }
        let other = policy.evaluate(Action::Command("igris ssh coolify -- uptime"));
        assert!(
            matches!(&other, Decision::Ask(why) if why.contains("ssh.*")),
            "{other:?}"
        );
        for command in [
            "ssh stalwart",
            "echo ssh stalwart",
            "igris secret list",
            "igris ssh",
            "igris ssh -- stalwart",
            "echo igris ssh stalwart",
        ] {
            assert_eq!(
                policy.evaluate(Action::Command(command)),
                Decision::NoObjection,
                "{command}"
            );
        }
        assert_eq!(
            ssh_policy(&[], &[]).evaluate(Action::Command("igris ssh stalwart")),
            Decision::NoObjection
        );
    }

    #[test]
    fn a_server_rule_names_a_server_id_or_all_of_them() {
        let rules: PolicyRules =
            toml::from_str("schema_version = 1\n[ssh]\ndeny = [\"a b\"]\n").expect("rules");
        let error = Policy::compile(&rules).expect_err("not an id");
        assert!(error.contains("a b"), "{error}");
    }

    #[test]
    fn an_invalid_pattern_is_rejected_at_compile_time() {
        let error = Policy::compile(&PolicyRules {
            schema_version: SCHEMA_VERSION,
            paths: PathRules {
                deny: vec!["C:/Projects/[".to_owned()],
            },
            commands: CommandRules::default(),
            ssh: ServerRules::default(),
        })
        .expect_err("invalid glob must be rejected");
        assert!(error.contains("C:/Projects/["), "{error}");
    }

    #[test]
    fn an_unknown_schema_version_is_rejected() {
        let error = Policy::compile(&PolicyRules {
            schema_version: SCHEMA_VERSION + 1,
            paths: PathRules::default(),
            commands: CommandRules::default(),
            ssh: ServerRules::default(),
        })
        .expect_err("unknown schema must be rejected");
        assert!(error.contains("schema"), "{error}");
    }
}
