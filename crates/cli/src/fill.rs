//! In a terminal, a command missing a required value asks for it instead
//! of failing (spec 0021 U2). What is missing is decided here, without a
//! terminal; [`complete`] then asks the person.

/// What a question chooses from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Choices {
    Harnesses,
    Projects,
    Kits,
    /// The functions of the kit named earlier in the arguments.
    Functions,
    Fixed(Vec<&'static str>),
}

/// One value to ask for: written as `flag VALUE`, or as the next
/// positional word when `flag` is None.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Ask {
    pub flag: Option<&'static str>,
    pub question: &'static str,
    pub choices: Option<Choices>,
}

fn ask(flag: Option<&'static str>, question: &'static str, choices: Option<Choices>) -> Ask {
    Ask {
        flag,
        question,
        choices,
    }
}

/// The words after the command words, before any `--`, that are not
/// flags or the values of flags.
fn positionals(rest: &[String]) -> Vec<&str> {
    let mut found = Vec::new();
    let mut words = rest.iter().take_while(|word| *word != "--");
    while let Some(word) = words.next() {
        if word.starts_with("--") {
            if !SWITCHES.contains(&word.as_str()) && !word.contains('=') {
                words.next();
            }
        } else {
            found.push(word.as_str());
        }
    }
    found
}

/// Flags that take no value.
const SWITCHES: &[&str] = &[
    "--json",
    "--apply",
    "--force",
    "--protected",
    "--stdin",
    "--follow",
];

fn has(rest: &[String], flag: &str) -> bool {
    rest.iter()
        .take_while(|word| *word != "--")
        .any(|word| word == flag)
}

/// What `args` lacks for the commands that ask; empty when nothing does.
pub(crate) fn missing(args: &[String]) -> Vec<Ask> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let rest = &args[2.min(args.len())..];
    let mut asks = Vec::new();
    match words.as_slice() {
        ["task", "spawn", ..] => {
            if !has(rest, "--harness") {
                asks.push(ask(
                    Some("--harness"),
                    "Which harness?",
                    Some(Choices::Harnesses),
                ));
            }
            if !has(rest, "--project") {
                asks.push(ask(
                    Some("--project"),
                    "Which project?",
                    Some(Choices::Projects),
                ));
            }
            if !has(rest, "--title") {
                asks.push(ask(Some("--title"), "A short title:", None));
            }
            if !has(rest, "--instruction") && !has(rest, "--instruction-file") {
                asks.push(ask(Some("--instruction"), "What should it do?", None));
            }
        }
        ["skill", "add", ..] if positionals(rest).is_empty() => {
            asks.push(ask(None, "The skill's folder, or a Git URL:", None));
        }
        ["mcp", "add", ..] => {
            if positionals(rest).is_empty() {
                asks.push(ask(None, "A name for the server:", None));
            }
            if !has(rest, "--url") && !args.iter().any(|word| word == "--") {
                asks.push(ask(
                    None,
                    "How is it reached?",
                    Some(Choices::Fixed(vec!["a command it runs", "a URL"])),
                ));
            }
        }
        ["secret", "set", ..] if positionals(rest).is_empty() => {
            asks.push(ask(None, "The secret's id:", None));
        }
        ["kit", "call", ..] => {
            let given = positionals(rest).len();
            if given == 0 {
                asks.push(ask(None, "Which kit?", Some(Choices::Kits)));
            }
            if given < 2 {
                asks.push(ask(None, "Which function?", Some(Choices::Functions)));
            }
        }
        _ => {}
    }
    asks
}

/// `args` with what [`missing`] found asked of the person at the terminal.
pub(crate) fn complete(mut args: Vec<String>) -> Result<Vec<String>, String> {
    for ask in missing(&args) {
        let answer = match &ask.choices {
            Some(choices) => {
                let options = options(choices, &args)?;
                crate::prompt::select(ask.question, options)?
            }
            None => crate::prompt::text(ask.question, None)?,
        };
        if answer.is_empty() {
            return Err(format!(
                "{} needs an answer",
                ask.question.trim_end_matches([':', '?'])
            ));
        }
        place(&mut args, &ask, answer)?;
    }
    Ok(args)
}

/// Puts an answer where the command reads it.
fn place(args: &mut Vec<String>, ask: &Ask, answer: String) -> Result<(), String> {
    let end = args
        .iter()
        .position(|word| word == "--")
        .unwrap_or(args.len());
    match (ask.flag, answer.as_str()) {
        (Some(flag), _) => {
            args.insert(end, answer);
            args.insert(end, flag.to_owned());
        }
        (None, "a URL") => {
            let url = crate::prompt::text("The server's URL:", None)?;
            args.insert(end, url);
            args.insert(end, "--url".to_owned());
        }
        (None, "a command it runs") => {
            let command =
                crate::prompt::text("The command it runs (program and arguments):", None)?;
            args.push("--".to_owned());
            args.extend(command.split_whitespace().map(str::to_owned));
        }
        (None, _) => {
            // The next positional word goes right after the existing ones.
            let at = 2 + leading_positionals(&args[2.min(args.len())..end]);
            args.insert(at.min(end), answer);
        }
    }
    Ok(())
}

/// How many words at the start of `rest` are positional.
fn leading_positionals(rest: &[String]) -> usize {
    rest.iter()
        .take_while(|word| !word.starts_with("--"))
        .count()
}

/// The options a question offers.
fn options(choices: &Choices, args: &[String]) -> Result<Vec<String>, String> {
    Ok(match choices {
        Choices::Harnesses => ["claude-code", "codex", "opencode", "hermes", "antigravity"]
            .map(str::to_owned)
            .to_vec(),
        Choices::Fixed(list) => list.iter().map(|item| (*item).to_owned()).collect(),
        Choices::Projects => {
            let registry = igris::application::registry::load(&crate::parse_path(args)?)?;
            registry
                .projects
                .iter()
                .map(|project| project.id.clone())
                .collect()
        }
        Choices::Kits => crate::kit::summaries(args)?
            .into_iter()
            .map(|kit| kit.name)
            .collect(),
        Choices::Functions => {
            let name = positionals(&args[2.min(args.len())..])
                .first()
                .map(|n| (*n).to_owned());
            crate::kit::summaries(args)?
                .into_iter()
                .find(|kit| Some(&kit.name) == name.as_ref())
                .map(|kit| kit.functions.into_iter().map(|f| f.name).collect())
                .unwrap_or_default()
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn words(list: &[&str]) -> Vec<String> {
        list.iter().map(|w| (*w).to_owned()).collect()
    }

    fn flags(asks: &[Ask]) -> Vec<Option<&'static str>> {
        asks.iter().map(|ask| ask.flag).collect()
    }

    #[test]
    fn task_spawn_asks_only_what_is_missing() {
        let asks = missing(&words(&["task", "spawn"]));
        assert_eq!(
            flags(&asks),
            vec![
                Some("--harness"),
                Some("--project"),
                Some("--title"),
                Some("--instruction")
            ]
        );
        assert_eq!(asks[0].choices, Some(Choices::Harnesses));
        assert_eq!(asks[1].choices, Some(Choices::Projects));
        let some = missing(&words(&[
            "task",
            "spawn",
            "--harness",
            "codex",
            "--instruction-file",
            "f",
        ]));
        assert_eq!(flags(&some), vec![Some("--project"), Some("--title")]);
        assert!(
            missing(&words(&[
                "task",
                "spawn",
                "--harness",
                "codex",
                "--project",
                "p",
                "--title",
                "t",
                "--instruction",
                "i"
            ]))
            .is_empty()
        );
    }

    #[test]
    fn positional_values_are_asked_when_absent() {
        assert_eq!(missing(&words(&["skill", "add"])).len(), 1);
        assert!(missing(&words(&["skill", "add", "./pdf", "--scope", "all"])).is_empty());
        // A flag's value is not a positional word.
        assert_eq!(
            missing(&words(&["skill", "add", "--scope", "all"])).len(),
            1
        );
        assert_eq!(missing(&words(&["secret", "set"])).len(), 1);
        assert!(missing(&words(&["secret", "set", "token", "--stdin"])).is_empty());
        let kit = missing(&words(&["kit", "call", "fmt"]));
        assert_eq!(kit.len(), 1);
        assert_eq!(kit[0].choices, Some(Choices::Functions));
    }

    #[test]
    fn mcp_add_asks_how_the_server_is_reached() {
        let asks = missing(&words(&["mcp", "add"]));
        assert_eq!(asks.len(), 2);
        assert!(missing(&words(&["mcp", "add", "db", "--", "db-mcp"])).is_empty());
        assert!(missing(&words(&["mcp", "add", "db", "--url", "https://x"])).is_empty());
        // Words after `--` belong to the server's command.
        assert_eq!(missing(&words(&["mcp", "add", "--", "tool"])).len(), 1);
    }

    #[test]
    fn answers_go_where_the_command_reads_them() {
        let mut args = words(&["task", "spawn", "--title", "t"]);
        place(
            &mut args,
            &ask(Some("--harness"), "", None),
            "codex".to_owned(),
        )
        .expect("place");
        assert_eq!(
            args,
            words(&["task", "spawn", "--title", "t", "--harness", "codex"])
        );
        let mut args = words(&["skill", "add", "--scope", "all"]);
        place(&mut args, &ask(None, "", None), "./pdf".to_owned()).expect("place");
        assert_eq!(args, words(&["skill", "add", "./pdf", "--scope", "all"]));
        let mut args = words(&["kit", "call", "fmt", "--json"]);
        place(&mut args, &ask(None, "", None), "run".to_owned()).expect("place");
        assert_eq!(args, words(&["kit", "call", "fmt", "run", "--json"]));
    }

    #[test]
    fn other_commands_ask_nothing() {
        assert!(missing(&words(&["fleet"])).is_empty());
        assert!(missing(&words(&["skill", "list"])).is_empty());
        assert!(missing(&words(&[])).is_empty());
    }
}
