//! Codex adapter: translates Igris command rules into a Codex rules file,
//! `.codex/rules/igris.rules`, which Igris owns entirely.
//!
//! Codex applies the most restrictive matching rule (`forbidden` >
//! `prompt` > `allow`), so these rules only tighten. Path denials need a
//! Codex permission profile, which must not be combined with
//! `sandbox_mode`; Igris does not replace a person's sandbox setting and
//! reports the gap instead.

use igris_core::domain::policy::PolicyRules;
use igris_integration_shared::{Adapter, OWNED_FILE_MARKER, Output, Rendered};

pub const ADAPTER: Adapter = Adapter {
    name: "codex",
    config_file: |root| root.join(".codex").join("rules").join("igris.rules"),
    render,
};

fn render(policy: &PolicyRules) -> Result<Rendered, String> {
    let mut gaps = Vec::new();
    if !policy.paths.deny.is_empty() {
        gaps.push(
            "path denials need a Codex permission profile, which must not be combined with \
             `sandbox_mode`; Igris leaves your sandbox untouched, so denied paths rely on the \
             pre-tool hook"
                .to_owned(),
        );
    }
    let mut rules = Vec::new();
    for (patterns, decision) in [
        (&policy.commands.deny, "forbidden"),
        (&policy.commands.ask, "prompt"),
    ] {
        for pattern in patterns {
            match prefix(pattern) {
                Prefix::Exact(words) => rules.push(rule(&words, decision)),
                Prefix::WholeWord(words) => {
                    gaps.push(format!(
                        "`{pattern}` is matched as whole words in Codex: a longer last word is \
                         not covered"
                    ));
                    rules.push(rule(&words, decision));
                }
                Prefix::Unsupported => gaps.push(format!(
                    "`{pattern}` cannot be a Codex prefix rule (wildcards inside the pattern); \
                     it relies on the pre-tool hook"
                )),
            }
        }
    }
    if rules.is_empty() {
        return Ok(Rendered {
            output: Output::OwnedFile(None),
            gaps,
        });
    }
    gaps.push("Codex loads project rules only when the project is trusted".to_owned());
    let mut text = format!(
        "# {OWNED_FILE_MARKER} from a context policy. Do not edit: \
         `igris policy apply` replaces this file.\n"
    );
    for line in rules {
        text.push_str(&line);
        text.push('\n');
    }
    Ok(Rendered {
        output: Output::OwnedFile(Some(text)),
        gaps,
    })
}

enum Prefix {
    Exact(Vec<String>),
    WholeWord(Vec<String>),
    Unsupported,
}

/// Codex prefix rules compare whole words, without wildcards. A trailing
/// ` *` is what a prefix rule means already; a `*` glued to the last word
/// narrows the match to that whole word.
fn prefix(pattern: &str) -> Prefix {
    let mut words: Vec<String> = pattern.split_whitespace().map(str::to_owned).collect();
    let mut glued = false;
    if words.last().is_some_and(|word| word == "*") {
        words.pop();
    } else if let Some(last) = words.last_mut()
        && last.len() > 1
        && last.ends_with('*')
    {
        last.pop();
        glued = true;
    }
    let wildcard = |word: &String| word.contains(['*', '?', '[', ']', '{', '}']);
    if words.is_empty() || words.iter().any(wildcard) {
        return Prefix::Unsupported;
    }
    if glued {
        Prefix::WholeWord(words)
    } else {
        Prefix::Exact(words)
    }
}

fn rule(words: &[String], decision: &str) -> String {
    let pattern = words
        .iter()
        .map(|word| starlark_string(word))
        .collect::<Vec<_>>()
        .join(", ");
    format!(
        "prefix_rule(pattern = [{pattern}], decision = \"{decision}\", \
         justification = \"Igris context policy\")"
    )
}

fn starlark_string(text: &str) -> String {
    format!("\"{}\"", text.replace('\\', "\\\\").replace('"', "\\\""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use igris_core::domain::policy::{CommandRules, PathRules, SCHEMA_VERSION};
    use std::path::Path;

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
        }
    }

    fn file(rendered: &Rendered) -> String {
        match &rendered.output {
            Output::OwnedFile(Some(text)) => text.clone(),
            other => panic!("expected a rules file, got {other:?}"),
        }
    }

    fn has_gap(rendered: &Rendered, needle: &str) -> bool {
        rendered.gaps.iter().any(|gap| gap.contains(needle))
    }

    #[test]
    fn the_adapter_writes_an_igris_rules_file_in_the_project_codex_layer() {
        assert_eq!(
            (ADAPTER.config_file)(Path::new("/p")),
            Path::new("/p")
                .join(".codex")
                .join("rules")
                .join("igris.rules")
        );
    }

    #[test]
    fn command_rules_become_forbidden_and_prompt_prefix_rules() {
        let rendered = render(&rules(&[], &["git push *"], &["rm -rf *"])).expect("render");
        let text = file(&rendered);
        assert!(
            text.lines().next().unwrap().contains(OWNED_FILE_MARKER),
            "{text}"
        );
        assert!(
            text.contains(r#"prefix_rule(pattern = ["rm", "-rf"], decision = "forbidden""#),
            "{text}"
        );
        assert!(
            text.contains(r#"prefix_rule(pattern = ["git", "push"], decision = "prompt""#),
            "{text}"
        );
    }

    #[test]
    fn a_wildcard_glued_to_the_last_word_is_matched_as_a_whole_word() {
        let rendered = render(&rules(&[], &["git push*"], &[])).expect("render");
        assert!(file(&rendered).contains(r#"pattern = ["git", "push"]"#));
        assert!(has_gap(&rendered, "git push*"), "{:?}", rendered.gaps);
    }

    #[test]
    fn a_pattern_with_an_inner_wildcard_is_skipped_and_reported() {
        let rendered = render(&rules(&[], &["git * push"], &["rm -rf *"])).expect("render");
        let text = file(&rendered);
        assert!(!text.contains("push"), "{text}");
        assert!(text.contains(r#"["rm", "-rf"]"#), "{text}");
        assert!(has_gap(&rendered, "git * push"), "{:?}", rendered.gaps);
    }

    #[test]
    fn path_denials_are_reported_instead_of_replacing_the_sandbox() {
        let rendered = render(&rules(&["C:/Projects/OBAAS/**"], &[], &[])).expect("render");
        assert_eq!(rendered.output, Output::OwnedFile(None));
        assert!(has_gap(&rendered, "sandbox_mode"), "{:?}", rendered.gaps);
    }

    #[test]
    fn rules_require_a_trusted_project_and_say_so() {
        let rendered = render(&rules(&[], &[], &["rm -rf *"])).expect("render");
        assert!(has_gap(&rendered, "trusted"), "{:?}", rendered.gaps);
    }

    #[test]
    fn quotes_and_backslashes_are_escaped() {
        let rendered = render(&rules(&[], &[], &[r#"echo "a\b""#])).expect("render");
        assert!(
            file(&rendered).contains(r#"["echo", "\"a\\b\""]"#),
            "{}",
            file(&rendered)
        );
    }

    #[test]
    fn an_empty_policy_removes_the_rules_file() {
        let rendered = render(&rules(&[], &[], &[])).expect("render");
        assert_eq!(rendered.output, Output::OwnedFile(None));
        assert!(rendered.gaps.is_empty());
    }
}
