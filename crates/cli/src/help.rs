//! `igris help`, `igris help <topic>`, and `igris <command> --help`
//! (spec 0021), written from the command table.

use crate::commands::{COMMANDS, Command, Topic};
use crate::style::Style;

/// The command words a form starts with, each with its alternatives:
/// `node grant|revoke PEER` gives `[["node"], ["grant", "revoke"]]`.
pub(crate) fn words(form: &str) -> Vec<Vec<&str>> {
    if form.starts_with("--version") {
        return vec![vec!["--version"]];
    }
    form.split_whitespace()
        .take_while(|word| {
            word.chars()
                .all(|c| c.is_ascii_lowercase() || c == '-' || c == '|')
                && !word.starts_with('-')
        })
        .map(|word| word.split('|').collect())
        .collect()
}

/// Whether `given` (the words typed) names `command` or a prefix of it.
fn names(command: &Command, given: &[&str]) -> bool {
    let words = words(command.form);
    !given.is_empty()
        && given.len() <= words.len()
        && given
            .iter()
            .zip(&words)
            .all(|(typed, choices)| choices.contains(typed))
}

/// How the short help writes a form: its words and the placeholders
/// that follow them, without options.
fn short_form(form: &str) -> String {
    let mut kept = Vec::new();
    for (index, word) in form.split_whitespace().enumerate() {
        if word.starts_with('[') || (index > 0 && word.starts_with("--")) {
            break;
        }
        kept.push(word);
    }
    kept.join(" ")
}

/// What the common flags mean; a flag missing here is listed bare.
const FLAGS: &[(&str, &str)] = &[
    ("--apply", "write the changes; without it, only a preview"),
    ("--json", "machine-readable output"),
    (
        "--path",
        "the machine registry to use (default: this machine's)",
    ),
    ("--state", "the folder of this machine's runtime data"),
    ("--policies", "the folder of context policies"),
    ("--dir", "the folder to work in"),
    (
        "--scope",
        "where it applies: all, a context, an organization, or a project",
    ),
    (
        "--harness",
        "the harness: claude-code, codex, opencode, hermes, antigravity",
    ),
    ("--project", "the project id"),
    ("--node", "run it on this peer (`auto` picks one)"),
    ("--organization", "the organization it is limited to"),
    ("--force", "go on even over local edits"),
    ("--remove", "take out what setup added"),
    ("--verbose", "show each raw entry, not only what it does"),
    ("--workspace", "the owner's workspace a server node follows"),
    (
        "--home",
        "the home folder whose harness configuration to change",
    ),
    ("--exe", "the igris executable harnesses should call"),
    ("--folder", "the skill's folder inside the repository"),
    ("--ref", "the branch, tag, or commit to take"),
    ("--url", "the address of a remote MCP server"),
    ("--secret", "a secret passed to the server as its variable"),
    ("--env", "an environment variable NAME=VALUE for the server"),
    ("--group", "the task group"),
    ("--follow", "keep printing what changes"),
    ("--title", "a short title for the task"),
    ("--instruction", "what the harness should do"),
    ("--instruction-file", "a file holding the instruction"),
    ("--base", "the branch or commit the task starts from"),
    ("--check", "only say whether an update is available"),
    ("--source", "where to take the release from"),
    ("--limit", "the most results to show"),
    ("--version", "a published version"),
    ("--stdin", "read the value from standard input"),
    ("--description", "a note on what the secret is for"),
    (
        "--address",
        "how the other machine reaches this one, HOST:PORT",
    ),
    ("--listen", "the address the peer listener binds, HOST:PORT"),
    ("--expires", "until when, like 7d or a date"),
    (
        "--capability",
        "what the peer may do: context, workspace, tasks, control, shares, admin",
    ),
    ("--session", "one task or session"),
    ("--on", "the node to act on, which you administer"),
    ("--candidate", "the candidate build folder"),
    ("--no-color", "no color, even in a terminal (also NO_COLOR)"),
];

/// The flags a form takes, in order and without repeats.
fn flags(form: &str) -> Vec<&str> {
    let mut found = Vec::new();
    for word in form.split(|c: char| c.is_whitespace() || "[]|().".contains(c)) {
        if word.starts_with("--") && word.len() > 2 && !found.contains(&word) {
            found.push(word);
        }
    }
    found
}

fn line(style: &Style, name: &str, width: usize, summary: &str) -> String {
    let padding = " ".repeat(width.saturating_sub(name.chars().count()) + 2);
    format!("  {}{padding}{summary}\n", style.act(name))
}

/// The short help: each topic with its usual commands, in one screen.
pub(crate) fn short(style: &Style) -> String {
    let common: Vec<&Command> = COMMANDS.iter().filter(|c| c.common).collect();
    let width = common
        .iter()
        .map(|c| short_form(c.form).len() + 6)
        .max()
        .unwrap_or(0)
        .min(30);
    let mut out = String::from("igris — a lieutenant for your coding agents\n");
    for topic in Topic::ALL {
        out.push_str(&format!("\n{}\n", topic.title()));
        let listed: Vec<&&Command> = common.iter().filter(|c| c.topic == topic).collect();
        if listed.is_empty() {
            out.push_str(&format!(
                "  {}\n",
                style.muted(&format!("igris help {}", topic.word()))
            ));
        }
        for command in listed {
            let name = format!("igris {}", short_form(command.form));
            out.push_str(&line(style, &name, width, command.summary));
        }
    }
    let words: Vec<&str> = Topic::ALL.iter().map(|t| t.word()).collect();
    out.push_str(&format!(
        "\nMore: {} ({}), {}\n",
        style.act("igris help <topic>"),
        words.join(", "),
        style.act("igris <command> --help")
    ));
    out
}

/// Every command of a topic, with its summary.
pub(crate) fn topic(style: &Style, topic: Topic) -> String {
    let mut out = format!("{}\n", topic.title());
    for command in COMMANDS.iter().filter(|c| c.topic == topic) {
        out.push_str(&format!(
            "\n  {}\n    {}\n",
            style.act(&format!("igris {}", command.form)),
            command.summary
        ));
    }
    out
}

/// The forms of the command `given` names, with their summaries and
/// flags; None when no command starts with these words.
pub(crate) fn command(style: &Style, given: &[&str]) -> Option<String> {
    let matching: Vec<&Command> = COMMANDS.iter().filter(|c| names(c, given)).collect();
    if matching.is_empty() {
        return None;
    }
    let mut out = String::new();
    let mut seen = Vec::new();
    for command in &matching {
        out.push_str(&format!(
            "{}\n  {}\n",
            style.act(&format!("igris {}", command.form)),
            command.summary
        ));
        for flag in flags(command.form) {
            if !seen.contains(&flag) {
                seen.push(flag);
            }
        }
        out.push('\n');
    }
    let described: Vec<(&str, &str)> = seen
        .iter()
        .map(|flag| {
            let meaning = FLAGS
                .iter()
                .find(|(name, _)| name == flag)
                .map(|(_, m)| *m)
                .unwrap_or("");
            (*flag, meaning)
        })
        .collect();
    if !described.is_empty() {
        out.push_str("Flags\n");
        let width = described.iter().map(|(f, _)| f.len()).max().unwrap_or(0);
        for (flag, meaning) in described {
            out.push_str(&line(style, flag, width, meaning));
        }
    }
    Some(out)
}

/// The message for words that name no command, with the closest one
/// when it is near; None when the words start a known command.
pub(crate) fn unknown_command(args: &[String]) -> Option<String> {
    let first = args.first()?.as_str();
    if ["help", "--version", "-V", "--help", "-h"].contains(&first) {
        return None;
    }
    let all: Vec<Vec<Vec<&str>>> = COMMANDS.iter().map(|c| words(c.form)).collect();
    let firsts: Vec<&str> = all
        .iter()
        .filter_map(|w| w.first())
        .flatten()
        .copied()
        .collect();
    if !firsts.contains(&first) {
        return Some(unknown_text(
            &format!("igris {first}"),
            closest(first, &firsts).map(|w| format!("igris {w}")),
        ));
    }
    let group: Vec<&Vec<Vec<&str>>> = all
        .iter()
        .filter(|w| w.first().is_some_and(|choices| choices.contains(&first)))
        .collect();
    if group.iter().any(|w| w.len() == 1) {
        return None;
    }
    let seconds: Vec<&str> = group
        .iter()
        .filter_map(|w| w.get(1))
        .flatten()
        .copied()
        .collect();
    match args.get(1).map(String::as_str) {
        Some(second) if seconds.contains(&second) => None,
        Some(second) => Some(unknown_text(
            &format!("igris {first} {second}"),
            closest(second, &seconds).map(|w| format!("igris {first} {w}")),
        )),
        None => {
            let mut choices = seconds.clone();
            choices.dedup();
            Some(format!(
                "`igris {first}` needs a command: {}\nsee `igris {first} --help`",
                choices.join(", ")
            ))
        }
    }
}

fn unknown_text(typed: &str, suggestion: Option<String>) -> String {
    let style = crate::style::current();
    let mut text = format!("{} unknown command `{typed}`\n", style.bad(style.fail()));
    if let Some(suggestion) = suggestion {
        text.push_str(&format!("did you mean `{suggestion}`?\n"));
    }
    text.push_str("see `igris help`");
    text
}

/// The candidate nearest to `typed`, when it is near enough to be a typo.
fn closest<'a>(typed: &str, candidates: &[&'a str]) -> Option<&'a str> {
    let limit = if typed.chars().count() >= 4 { 2 } else { 1 };
    candidates
        .iter()
        .map(|candidate| (distance(typed, candidate), *candidate))
        .filter(|(d, _)| *d <= limit)
        .min_by_key(|(d, _)| *d)
        .map(|(_, candidate)| candidate)
}

/// Levenshtein distance between two words.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut previous = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = (above + 1)
                .min(row[j] + 1)
                .min(previous + usize::from(ca != *cb));
            previous = above;
        }
    }
    row[b.len()]
}

/// After a command failed: a flag it does not take, the closest one it
/// does, and its forms; None when every flag is one of its own.
pub(crate) fn unknown_flag(args: &[String]) -> Option<String> {
    let end = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    let typed: Vec<&str> = args[..end]
        .iter()
        .map(String::as_str)
        .take_while(|word| !word.starts_with('-'))
        .collect();
    let forms: Vec<&Command> = COMMANDS
        .iter()
        .filter(|c| {
            let length = words(c.form).len();
            length > 0 && typed.len() >= length && names(c, &typed[..length])
        })
        .collect();
    if forms.is_empty() {
        return None;
    }
    let mut known: Vec<&str> = forms.iter().flat_map(|c| flags(c.form)).collect();
    known.extend(["--no-color", "--help"]);
    let wrong = args[..end]
        .iter()
        .filter(|arg| arg.starts_with("--"))
        .map(|arg| arg.split('=').next().unwrap_or(arg))
        .find(|flag| !known.contains(flag))?;
    let length = words(forms[0].form).len();
    let mut text = format!(
        "`igris {}` does not take `{wrong}`",
        typed[..length].join(" ")
    );
    if let Some(near) = closest(wrong, &known) {
        text.push_str(&format!("; did you mean `{near}`?"));
    }
    for form in forms {
        text.push_str(&format!("\n  igris {}", form.form));
    }
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(words: &[&str]) -> Vec<String> {
        words.iter().map(|w| (*w).to_owned()).collect()
    }

    #[test]
    fn a_typo_gets_the_closest_command() {
        let message = unknown_command(&strings(&["sklil", "list"])).expect("unknown");
        assert!(
            message.contains("unknown command `igris sklil`"),
            "{message}"
        );
        assert!(message.contains("did you mean `igris skill`?"), "{message}");
        assert!(message.contains("igris help"), "{message}");
        let message = unknown_command(&strings(&["skill", "lst"])).expect("unknown");
        assert!(
            message.contains("did you mean `igris skill list`?"),
            "{message}"
        );
        let far = unknown_command(&strings(&["banana"])).expect("unknown");
        assert!(!far.contains("did you mean"), "{far}");
        assert!(far.lines().count() <= 3, "never the whole usage: {far}");
    }

    #[test]
    fn every_form_of_the_table_is_known() {
        for command in COMMANDS {
            let typed: Vec<String> = words(command.form)
                .iter()
                .map(|choices| choices[0].to_owned())
                .collect();
            if typed.is_empty() {
                continue;
            }
            assert_eq!(unknown_command(&typed), None, "{}", command.form);
        }
        // A single-word command takes its own arguments.
        assert_eq!(unknown_command(&strings(&["fleet", "whatever"])), None);
    }

    #[test]
    fn a_wrong_flag_gets_the_closest_and_the_forms() {
        let hint = unknown_flag(&strings(&["skill", "add", "x", "--scop", "all"])).expect("hint");
        assert!(
            hint.contains("`--scop`") && hint.contains("`--scope`"),
            "{hint}"
        );
        assert!(hint.contains("igris skill add PATH"), "{hint}");
        assert_eq!(
            unknown_flag(&strings(&["skill", "add", "x", "--scope", "all"])),
            None
        );
        // After `--`, words belong to the program.
        assert_eq!(
            unknown_flag(&strings(&["secret", "run", "--", "tool", "--scop"])),
            None
        );
    }

    #[test]
    fn command_words_stop_at_placeholders_and_flags() {
        assert_eq!(
            words("skill add PATH [--scope SCOPE]"),
            vec![vec!["skill"], vec!["add"]]
        );
        assert_eq!(
            words("node grant|revoke PEER --organization ORG"),
            vec![vec!["node"], vec!["grant", "revoke"]]
        );
        assert_eq!(words("--version"), vec![vec!["--version"]]);
        assert_eq!(words("fleet [--group NAME]"), vec![vec!["fleet"]]);
        assert!(words("NAME [ARGS] (runs the extension igris-NAME)").is_empty());
    }

    #[test]
    fn the_short_help_fits_one_screen_and_names_every_topic() {
        let text = short(&Style::plain());
        assert!(text.lines().count() < 40, "{text}");
        for topic in Topic::ALL {
            assert!(text.contains(topic.title()), "{topic:?}");
        }
        assert!(
            text.contains("igris setup") && text.contains("Connect Igris"),
            "{text}"
        );
        assert!(
            text.contains("igris help <topic>") && text.contains("--help"),
            "{text}"
        );
        assert!(!text.contains("evolve prepare"), "only usual commands");
    }

    #[test]
    fn a_topic_lists_all_its_commands() {
        let text = topic(&Style::plain(), Topic::Evolving);
        assert!(
            text.contains("igris evolve prepare --source PATH"),
            "{text}"
        );
        assert!(text.contains("Replay your changes"), "{text}");
        assert!(!text.contains("igris skill"), "{text}");
    }

    #[test]
    fn a_command_help_shows_its_forms_and_flags() {
        let text = command(&Style::plain(), &["skill", "add"]).expect("skill add");
        assert!(
            text.contains("igris skill add PATH [--scope SCOPE]"),
            "{text}"
        );
        assert!(
            text.contains("igris skill add URL [--folder DIR]"),
            "{text}"
        );
        assert!(text.contains("--scope") && text.contains("--ref"), "{text}");
        assert!(!text.contains("skill list"), "{text}");
        let group = command(&Style::plain(), &["skill"]).expect("skill");
        assert!(
            group.contains("skill list") && group.contains("skill sync"),
            "{group}"
        );
        assert!(
            command(&Style::plain(), &["node", "revoke"])
                .expect("revoke")
                .contains("node grant|revoke PEER")
        );
        assert!(command(&Style::plain(), &["nothing"]).is_none());
    }
}
