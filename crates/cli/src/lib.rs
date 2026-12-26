mod activation;
mod autostart;
mod commands;
mod context;
mod daemon;
mod doctor;
mod evolution;
mod extension;
mod fill;
mod fleet;
mod focus;
mod group;
mod harnesses;
mod help;
mod hook;
mod idea;
mod kit;
mod mcp;
mod mcp_install;
mod mcp_relay;
mod mcp_servers;
mod memory;
mod models;
mod node;
mod notices;
mod org;
mod policy;
mod project;
mod prompt;
mod reconcile;
#[cfg(test)]
mod reference;
mod registry;
mod secret;
mod server;
mod setup;
mod skill;
mod skill_install;
mod space;
mod ssh;
mod start;
mod style;
mod task;
mod trust;
mod update;
mod welcome;

use std::path::PathBuf;
use std::process::ExitCode;

pub fn run(args: Vec<String>) -> ExitCode {
    let (args, no_color) = style::take_no_color(args);
    style::init(no_color);
    let kit = std::env::var("IGRIS_KIT").ok();
    let uses = std::env::var("IGRIS_USES").unwrap_or_default();
    let servers = std::env::var("IGRIS_SERVERS").unwrap_or_default();
    if let Err(error) = kit_guard(&args, kit.as_deref(), &uses, &servers) {
        eprintln!("igris: {error}");
        return ExitCode::FAILURE;
    }
    if let Some(code) = extension::dispatch(&args) {
        return code;
    }
    if let Some(code) = help_or_unknown(&args) {
        return code;
    }
    let args = if prompt::interactive() && !fill::missing(&args).is_empty() {
        match fill::complete(args.clone()) {
            Ok(completed) => {
                println!("{} igris {}", style::current().arrow(), completed.join(" "));
                completed
            }
            Err(error) => {
                eprintln!("igris: {error}");
                return if error == prompt::CANCELLED {
                    ExitCode::from(130)
                } else {
                    ExitCode::FAILURE
                };
            }
        }
    } else {
        args
    };
    match dispatch(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) if error == prompt::CANCELLED => {
            eprintln!("igris: {error}");
            ExitCode::from(130)
        }
        Err(error) => {
            match help::unknown_flag(&args) {
                Some(hint) if error.starts_with("usage:") => eprintln!("igris: {hint}"),
                Some(hint) => eprintln!("igris: {error}\nigris: {hint}"),
                None => eprintln!("igris: {error}"),
            }
            ExitCode::FAILURE
        }
    }
}

/// Help asked for (`igris help`, `--help`, `-h`), no command at all, or
/// words that name no command: answered here, before any command runs.
fn help_or_unknown(args: &[String]) -> Option<ExitCode> {
    let style = style::current();
    let end = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    let asked = args[..end].iter().any(|arg| arg == "--help" || arg == "-h");
    match args.first().map(String::as_str) {
        None if prompt::interactive() => Some(welcome::run()),
        None => {
            // Today's exit status, with the short help instead of the
            // whole usage.
            eprint!("{}", help::short(&style::Style::plain()));
            Some(ExitCode::FAILURE)
        }
        Some("help") => {
            let rest: Vec<&str> = args[1..].iter().map(String::as_str).collect();
            let topic = commands::Topic::ALL
                .into_iter()
                .find(|topic| rest.len() == 1 && rest[0] == topic.word());
            let text = match (rest.is_empty(), topic) {
                (true, _) => Some(help::short(&style)),
                (false, Some(topic)) => Some(help::topic(&style, topic)),
                (false, None) => help::command(&style, &rest),
            };
            Some(answer(text, &args[1..]))
        }
        Some(_) if asked => {
            let words: Vec<&str> = args[..end]
                .iter()
                .map(String::as_str)
                .take_while(|word| !word.starts_with('-'))
                .collect();
            let text = if words.is_empty() {
                Some(help::short(&style))
            } else {
                help::command(&style, &words)
            };
            Some(answer(text, args))
        }
        Some(_) => help::unknown_command(args).map(|message| {
            eprintln!("igris: {message}");
            ExitCode::FAILURE
        }),
    }
}

/// Prints help text, or says the words name no command.
fn answer(text: Option<String>, words: &[String]) -> ExitCode {
    match text {
        Some(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        None => {
            let message = help::unknown_command(words)
                .unwrap_or_else(|| "no help for these words; see `igris help`".to_owned());
            eprintln!("igris: {message}");
            ExitCode::FAILURE
        }
    }
}

/// Inside a kit (`IGRIS_KIT`), Igris runs only the features the kit
/// declares in `uses.igris` (`IGRIS_USES`), and never what a person does:
/// pairing, grants, trust, secrets, setup, publishing (spec 0009 K4).
/// Calling another kit is checked against `uses.kits` when it runs; `igris
/// ssh` reaches only the servers in `uses.servers` (`IGRIS_SERVERS`), from
/// the caller's place.
fn kit_guard(args: &[String], kit: Option<&str>, uses: &str, servers: &str) -> Result<(), String> {
    let Some(kit) = kit else {
        return Ok(());
    };
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let feature = match words.as_slice() {
        ["--version" | "-V"] => return Ok(()),
        ["kit", "call" | "list" | "show", ..] => return Ok(()),
        ["context", "resolve", ..] => "context",
        ["memory", "search", ..] => "memory.search",
        ["fleet", ..] => "tasks",
        ["task", "spawn" | "list" | "show" | "cancel" | "message", ..]
            if !words.contains(&"--confirm") =>
        {
            "tasks"
        }
        ["idea", "add" | "list" | "show", ..] => "ideas",
        ["ssh", rest @ ..] => {
            if rest.iter().any(|word| {
                ["--project", "--context"]
                    .iter()
                    .any(|flag| word == flag || word.starts_with(&format!("{flag}=")))
            }) {
                return Err(format!(
                    "kit `{kit}` reaches servers from its caller's place: no --project or --context"
                ));
            }
            let id = rest
                .iter()
                .take_while(|word| **word != "--")
                .find(|word| !word.starts_with('-'));
            if !id.is_some_and(|id| servers.split(',').any(|listed| listed == *id)) {
                return Err(format!(
                    "kit `{kit}` reaches only the servers in its uses.servers ({servers})"
                ));
            }
            "ssh"
        }
        _ => {
            return Err(format!(
                "kit `{kit}` cannot run `igris {}`: a kit calls only other kits and the Igris features it declares in uses.igris ({})",
                words.iter().take(2).copied().collect::<Vec<_>>().join(" "),
                igris::domain::kit::FEATURES.join(", ")
            ));
        }
    };
    if uses.split(',').any(|declared| declared == feature) {
        Ok(())
    } else {
        Err(format!(
            "kit `{kit}` does not declare `{feature}` in uses.igris"
        ))
    }
}

/// Inside a kit: the call chain, for the records, and the caller's
/// organization, which the kit's tasks and searches stay in. `None`
/// outside a kit.
pub(crate) fn kit_scope() -> Result<Option<(String, String)>, String> {
    let Ok(kit) = std::env::var("IGRIS_KIT") else {
        return Ok(None);
    };
    let chain = std::env::var("IGRIS_CALL").unwrap_or(kit);
    let organization = std::env::var("IGRIS_ORGANIZATION").map_err(|_| {
        "a kit reaches tasks and memory only when its caller works in a registered project"
            .to_owned()
    })?;
    Ok(Some((chain, organization)))
}

/// `igris <version>`, as `--version` prints it.
pub fn version_text() -> String {
    format!("igris {}", env!("CARGO_PKG_VERSION"))
}

fn dispatch(args: &[String]) -> Result<(), String> {
    match args {
        [flag] if flag == "--version" || flag == "-V" => {
            if style::terminal() {
                print!(
                    "{}",
                    style::banner(&style::current(), env!("CARGO_PKG_VERSION"))
                );
            } else {
                println!("{}", version_text());
            }
            Ok(())
        }
        [flag, rest @ ..]
            if (flag == "--version" || flag == "-V")
                && rest.iter().any(|arg| arg == "--verbose") =>
        {
            println!("{}", version_text());
            let install =
                ::update::install::load(&::update::install::path(&update::target(rest)?))?;
            println!("{}", update::status_text(&install));
            Ok(())
        }
        [group, command, rest @ ..] if group == "evolve" && command == "check" => {
            if option_value(rest, "--candidate").is_some() {
                activation::check(rest)
            } else {
                evolution::check_current(rest)
            }
        }
        [group, command, rest @ ..] if group == "evolve" && command == "activate" => {
            activation::activate(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "confirm" => {
            activation::confirm(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "rollback" => {
            update::rollback(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "channel" => {
            update::channel(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "status" => {
            update::status(rest)?;
            if !rest.iter().any(|arg| arg == "--json")
                && let Some(line) = evolution::rebuild_line(&parse_path(rest)?)
            {
                println!("{line}");
            }
            Ok(())
        }
        [group, command, rest @ ..] if group == "registry" && command == "init" => {
            registry::init(rest)
        }
        [group, command, rest @ ..] if group == "registry" && command == "validate" => {
            registry::validate(rest)
        }
        [group, command, rest @ ..] if group == "models" && command == "show" => models::show(rest),
        [group, command, rest @ ..] if group == "models" && command == "list" => models::list(rest),
        [command, rest @ ..] if command == "doctor" => doctor::run(rest),
        [command, rest @ ..] if command == "setup" => setup::run(rest),
        [group, command, rest @ ..] if group == "daemon" => daemon::run(command, rest),
        [group, command, rest @ ..] if group == "memory" => memory::run(command, rest),
        [group, command, rest @ ..] if group == "node" => node::run(command, rest),
        [group, command, rest @ ..] if group == "task" => task::run(command, rest),
        [group, command, rest @ ..] if group == "group" => group::run(command, rest),
        [group, command, rest @ ..] if group == "space" => space::run(command, rest),
        [group, command, rest @ ..] if group == "kit" => kit::run(command, rest),
        [group, command, rest @ ..] if group == "trust" => trust::run(command, rest),
        [group, command, rest @ ..] if group == "project" => project::run(command, rest),
        [group, command, rest @ ..] if group == "org" => org::run(command, rest),
        [group, command, rest @ ..] if group == "idea" => idea::run(command, rest),
        [group, command, rest @ ..] if group == "secret" => secret::run(command, rest),
        [group, command, rest @ ..] if group == "server" => server::run(command, rest),
        [group, command, rest @ ..] if group == "skill" => skill::run(command, rest),
        [command, rest @ ..] if command == "update" => update::run(rest),
        [command, rest @ ..] if command == "ssh" => ssh::run(rest),
        [command, rest @ ..] if command == "fleet" => fleet::run(rest),
        [command, rest @ ..] if command == "notices" => notices::run(rest),
        [command, rest @ ..] if command == "extensions" => extension::list(rest),
        [command, rest @ ..] if command == "focus" => focus::run(rest),
        [group, command, rest @ ..] if group == "context" && command == "resolve" => {
            context::resolve(rest)
        }
        [group, command, rest @ ..] if group == "hook" && command == "pre-tool-use" => {
            hook::pre_tool_use(rest)
        }
        [group, command, rest @ ..] if group == "hook" && command == "observe" => {
            hook::observe(rest)
        }
        [group, command, rest @ ..] if group == "hook" && command == "session-start" => {
            hook::session_start(rest)
        }
        [group, command, rest @ ..] if group == "policy" && command == "apply" => {
            policy::apply(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "start" => {
            evolution::start(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "save" => {
            evolution::save(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "apply" => {
            evolution::apply(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "export" => {
            evolution::export(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "prepare" => {
            evolution::prepare(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "continue" => {
            evolution::continue_candidate(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "skip" => {
            evolution::skip(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "abort" => {
            evolution::abort(rest)
        }
        [group, command, rest @ ..] if group == "evolve" && command == "build" => {
            evolution::build(rest)
        }
        [group, command, rest @ ..] if group == "mcp" && command == "serve" => mcp::serve(rest),
        [group, command, rest @ ..] if group == "mcp" => mcp_servers::run(command, rest),
        _ => Err(format!(
            "`igris {}` is not complete; see `igris {} --help`",
            args.join(" "),
            args.first().map(String::as_str).unwrap_or("")
        )),
    }
}

/// Where Igris keeps its machine data.
pub(crate) struct Locations {
    /// `--path`, or the default registry.
    pub registry: PathBuf,
    /// `--policies`, or `policies/` next to the registry.
    pub policies: PathBuf,
    /// `--state`, or `state/` next to the registry.
    pub state: PathBuf,
}

pub(crate) fn locations(args: &[String]) -> Result<Locations, String> {
    let registry = parse_path(args)?;
    let config_dir = registry
        .parent()
        .ok_or_else(|| "registry path has no parent directory".to_owned())?
        .to_path_buf();
    let dir = |option: &str, default: &str| {
        option_value(args, option)
            .map(PathBuf::from)
            .unwrap_or_else(|| config_dir.join(default))
    };
    Ok(Locations {
        policies: dir("--policies", "policies"),
        state: dir("--state", "state"),
        registry,
    })
}

/// The registry path, absolute: a daemon started from it works in
/// another folder.
pub(crate) fn parse_path(args: &[String]) -> Result<PathBuf, String> {
    match option_value(args, "--path") {
        Some(path) => std::path::absolute(&path)
            .map_err(|error| format!("cannot resolve the registry path {path}: {error}")),
        // Inside a kit, Igris uses the registry its caller used.
        None => match (
            std::env::var_os("IGRIS_KIT"),
            std::env::var_os("IGRIS_REGISTRY"),
        ) {
            (Some(_), Some(registry)) => Ok(PathBuf::from(registry)),
            _ => igris::application::registry::default_path(),
        },
    }
}

pub(crate) fn option_value(args: &[String], option: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == option)
        .map(|pair| pair[1].clone())
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_relative_registry_path_becomes_absolute() {
        let args = ["--path".to_owned(), "b/registry.toml".to_owned()];
        let path = super::parse_path(&args).expect("path");
        assert!(path.is_absolute(), "{}", path.display());
        assert!(path.ends_with("b/registry.toml"));
    }

    #[test]
    fn inside_a_kit_only_declared_features_run() {
        let args = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let guard = |line: &str, uses: &str| super::kit_guard(&args(line), Some("ci"), uses, "");
        assert!(
            super::kit_guard(&args("secret list"), None, "", "").is_ok(),
            "outside a kit"
        );
        assert!(guard("task spawn --harness codex", "tasks").is_ok());
        assert!(
            guard("task spawn --harness codex", "context").is_err(),
            "undeclared"
        );
        assert!(guard("memory search x", "memory.search").is_ok());
        assert!(
            guard("kit call other run", "").is_ok(),
            "checked by uses.kits"
        );
        for person_only in [
            "secret list",
            "node grant cloud-1",
            "trust t-1 --ceiling a:context",
            "kit publish ci",
            "skill add some/folder",
            "setup --apply",
            "task cancel t-1 --confirm",
            "task protect t-1",
            "my-extension",
        ] {
            assert!(
                guard(person_only, "context,memory.search,tasks,ideas").is_err(),
                "{person_only}"
            );
        }
    }

    #[test]
    fn inside_a_kit_ssh_reaches_only_the_listed_servers_from_the_call_s_place() {
        let args = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        let guard = |line: &str, uses: &str, servers: &str| {
            super::kit_guard(&args(line), Some("mailer"), uses, servers)
        };
        guard("ssh stalwart -- uptime", "ssh", "coolify,stalwart").expect("listed");
        for (line, uses, servers, expected) in [
            (
                "ssh stalwart -- uptime",
                "context",
                "stalwart",
                "uses.igris",
            ),
            ("ssh other -- uptime", "ssh", "stalwart", "uses.servers"),
            ("ssh -- stalwart", "ssh", "stalwart", "uses.servers"),
            (
                "ssh --project billing stalwart",
                "ssh",
                "stalwart",
                "caller's place",
            ),
            (
                "ssh --context=acme stalwart",
                "ssh",
                "stalwart",
                "caller's place",
            ),
        ] {
            let error = guard(line, uses, servers).expect_err(line);
            assert!(error.contains(expected), "{line}: {error}");
        }
    }

    #[test]
    fn the_version_comes_from_the_package() {
        assert_eq!(
            super::version_text(),
            format!("igris {}", env!("CARGO_PKG_VERSION"))
        );
    }
}
