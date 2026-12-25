//! Keeps `docs/reference/cli.md` in step with the CLI's usage text: every
//! command and flag the CLI knows has its place in the reference.

use super::commands::usage;

/// Each alternative of the usage text: its command words (subcommands
/// written `a|b` give one entry each) and its flags, in order. The
/// extension line (`NAME [ARGS]`) is left out.
fn usage_commands(usage: &str) -> Vec<(String, Vec<String>)> {
    let body = usage.strip_prefix("usage: igris ").unwrap_or(usage);
    let mut commands = Vec::new();
    for alternative in alternatives(body) {
        let words: Vec<&str> = alternative.split_whitespace().collect();
        let flags: Vec<String> = words
            .iter()
            .flat_map(|word| word.split(['[', ']', '|', '(', ')', '.']))
            .filter(|word| word.starts_with("--") && word.len() > 2)
            .map(|word| word.trim_end_matches(',').to_owned())
            .collect();
        let leading: Vec<&str> = words
            .iter()
            .take_while(|word| is_command_word(word))
            .copied()
            .collect();
        let leading = if leading.is_empty() {
            match words.first() {
                Some(word) if word.starts_with("--") => vec![*word],
                _ => continue,
            }
        } else {
            leading
        };
        let mut names = vec![String::new()];
        for word in leading {
            names = names
                .iter()
                .flat_map(|prefix| {
                    word.split('|').map(move |part| {
                        if prefix.is_empty() {
                            part.to_owned()
                        } else {
                            format!("{prefix} {part}")
                        }
                    })
                })
                .collect();
        }
        for name in names {
            commands.push((name, flags.clone()));
        }
    }
    commands
}

/// The usage text split on ` | ` outside brackets.
fn alternatives(body: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut depth = 0i32;
    let mut current = String::new();
    let characters: Vec<char> = body.chars().collect();
    let mut index = 0;
    while index < characters.len() {
        let character = characters[index];
        match character {
            '[' | '(' => depth += 1,
            ']' | ')' => depth -= 1,
            _ => {}
        }
        if depth == 0
            && character == '|'
            && index > 0
            && characters[index - 1] == ' '
            && characters.get(index + 1) == Some(&' ')
        {
            parts.push(current.trim().to_owned());
            current.clear();
        } else {
            current.push(character);
        }
        index += 1;
    }
    parts.push(current.trim().to_owned());
    parts
}

fn is_command_word(word: &str) -> bool {
    !word.is_empty()
        && word
            .chars()
            .all(|c| c.is_ascii_lowercase() || c == '-' || c == '|')
        && !word.starts_with('-')
}

#[test]
fn usage_commands_split_alternatives() {
    let usage = "usage: igris node grant PEER --organization ORG [--expires 7d | --session ID] | fleet [--group NAME] | daemon run|stop [--port PORT] | --version --verbose | NAME [ARGS] (runs the extension igris-NAME)";
    assert_eq!(
        usage_commands(usage),
        vec![
            (
                "node grant".to_owned(),
                vec![
                    "--organization".to_owned(),
                    "--expires".to_owned(),
                    "--session".to_owned()
                ]
            ),
            ("fleet".to_owned(), vec!["--group".to_owned()]),
            ("daemon run".to_owned(), vec!["--port".to_owned()]),
            ("daemon stop".to_owned(), vec!["--port".to_owned()]),
            (
                "--version".to_owned(),
                vec!["--version".to_owned(), "--verbose".to_owned()]
            ),
        ]
    );
}

#[test]
fn every_cli_command_and_flag_is_in_the_reference() {
    let reference = include_str!("../../../docs/reference/cli.md");
    let mut missing = Vec::new();
    for (command, flags) in usage_commands(&usage()) {
        if !reference.contains(&format!("igris {command}")) {
            missing.push(format!("`igris {command}`"));
        }
        for flag in flags {
            if !reference.contains(&flag) {
                missing.push(format!("{flag} of `igris {command}`"));
            }
        }
    }
    missing.dedup();
    assert!(
        missing.is_empty(),
        "docs/reference/cli.md misses: {}",
        missing.join(", ")
    );
}
