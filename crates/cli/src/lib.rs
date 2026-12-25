mod activation;
mod autostart;
mod context;
mod daemon;
mod doctor;
mod evolution;
mod extension;
mod fleet;
mod focus;
mod group;
mod harnesses;
mod hook;
mod idea;
mod kit;
mod mcp;
mod mcp_install;
mod mcp_servers;
mod memory;
mod models;
mod node;
mod org;
mod policy;
mod project;
#[cfg(test)]
mod reference;
mod registry;
mod secret;
mod setup;
mod skill;
mod skill_install;
mod space;
mod start;
mod style;
mod task;
mod trust;
mod update;

use std::path::PathBuf;
use std::process::ExitCode;

/// Every command and flag, the single list the CLI reference is checked
/// against (`docs/reference/cli.md`).
pub(crate) const USAGE: &str = "usage: igris --version | registry init [--apply] [--path PATH] | registry validate [--path PATH] | models show --harness ID [--path PATH] | context resolve [--cwd PATH] [--json] [--path PATH] [--policies DIR] | setup [--harness claude-code|codex|opencode|hermes|antigravity|daemon]... [--apply] [--remove] [--home DIR] [--exe PATH] [--path PATH] [--state DIR] | setup --headless [--listen HOST:PORT] [--apply] [--path REGISTRY] [--home DIR] [--exe PATH] | daemon run|start|stop|status [--path PATH] [--state DIR] [--policies DIR] [--port PORT] | memory reindex [--json] [--path PATH] | memory search QUERY [--organization ORG] [--limit N] [--json] [--path PATH] | node init [--id ID] [--listen HOST:PORT] | node show | node pair [CODE] [--replace] [--address HOST:PORT] | node peers | node grant PEER --organization ORG|all --capability NAMES|all|admin [--project IDS] [--session ID] [--expires 7d|DATE] | node revoke PEER [--organization ORG] [--capability NAMES] | node grant|revoke PEER --organization ORG [--capability NAMES] --on NODE | node peers|executors|audit [--on NODE] | node secrets --on NODE | node revoke PEER --session ID | node pending | node confirm ID [--refuse] | node unpair PEER | trust SESSION --ceiling ORG:CAPS [--ceiling ...] [--until 4h] | trust list | trust off SESSION | node rotate --yes [--address HOST:PORT] | node audit [--peer PEER] [--limit N] | task spawn --harness ID --project ID --title TEXT [--instruction TEXT | --instruction-file FILE] [--base REF] [--protected] [--node PEER|auto]... [--nodes A,B] [--group NAME] | fleet [--group NAME] [--json] [--follow] | task list [--node PEER] | task show ID [--node PEER] | task cancel ID [--confirm | --node PEER] | task resume ID | task protect ID | task message ID TEXT [--node PEER] | group notes GROUP [--organization ORG] | group note GROUP [TEXT] [--area AREA]... [--organization ORG] | --version --verbose | update [--check] [--source URL] [--path PATH] | doctor [--path PATH] [--policies DIR] [--state DIR] | hook pre-tool-use --harness claude-code|codex|hermes|antigravity [--path PATH] [--policies DIR] | hook session-start --harness claude-code|codex|antigravity [--path PATH] [--policies DIR] | hook observe --harness claude-code|codex|antigravity [--path PATH] | policy apply --harness claude-code|opencode|codex --project ID [--apply] [--path PATH] [--policies DIR] [--state DIR] | evolve start [--name NAME] [--base REVISION] [--upstream URL] | evolve save | evolve apply | evolve status [--json] | evolve channel stable|evolved | evolve check [--candidate PATH] | evolve activate --candidate PATH | evolve confirm ID [--refuse] | evolve rollback | evolve export --source PATH --sync-root PATH --base REVISION [--apply] | evolve prepare --source PATH --sync-root PATH --set PATH --upstream REVISION --candidate PATH [--apply] [--build] | evolve continue --candidate PATH [--build] | evolve skip --candidate PATH | evolve abort --candidate PATH | evolve build --candidate PATH | mcp serve [--root PATH] [--harness NAME] [--path PATH] | mcp add ID [--scope SCOPE] [--secret ID]... [--env NAME=VALUE]... -- COMMAND ARGS... | mcp add ID --url URL [--scope SCOPE] | mcp list [--json] | mcp remove ID | mcp run ID [--project ID] | kit new NAME [--runtime mise|none|docker] [--dir DIR] | kit list [--json] [--dir DIR] | kit show NAME [--json] [--dir DIR] | kit call NAME FUNCTION [--args JSON] [--json] | kit publish NAME | kit revoke NAME [--version V] | kit accept NAME | kit clean [NAME] | kit add URL NAME [--version V] [--as ALIAS] | kit remove NAME | space start [--join URL | --owner NAME [--kind personal|organization] [--remote URL | --create github --name NAME | --local]] [--context NAME[:KIND]]... [--organization NAME]... [--projects DIR]... [--import DIR]... [--yes] [--dir DIR] | space init --owner NAME [--kind personal|organization] [--dir DIR] [--remote URL] | space attach DIR [--remote URL] | space show|check [--dir DIR] [--json] | space import DIR [--label NAME] | space import --apply PLAN | space import --undo LABEL | space add FILE [--id ID] [--note TEXT] [--location WHERE | --recipe -- COMMAND ARGS...] | space resolve ID | project init [DIR] [--id ID] [--organization ORG] [--node ID --address HOST:PORT [--fingerprint F]] [--share] | project check [DIR] | project clone ID [--dir DIR] | project node accept|refuse [DIR] | org init --id ORG | org invite --project IDS [--share IDS] [--expires 7d] [--uses N] [--grant-expires 90d] [--address HOST:PORT] | org requests | org approve NODE [--share IDS] [--grant-expires 90d] | org refuse NODE | org revoke NODE | org join CODE [--project ID] [--name NAME] [--address HOST:PORT] | org request [DIR] [--name NAME] [--address HOST:PORT] | org shares [DIR] | space migrate [--apply] | space sync [--json] | space clone URL [--dir DIR] | space fetch PATH... | space remote URL | extensions [--path PATH] | focus [--session ID [PROJECT | --clear]] [--path PATH] | secret set ID [--scope SCOPE] [--env NAME] [--description TEXT] [--stdin] | secret list [--json] | secret remove ID [--description] | secret run [--project ID] -- COMMAND ARGS... | skill add PATH [--scope SCOPE] | skill add URL [--folder DIR] [--ref REF] [--scope SCOPE] | skill update NAME [--apply] [--force] | skill scope NAME SCOPE | skill list [--json] | skill remove NAME | skill sync [--apply] [--force] [--harness NAME]... [--home DIR] [--path PATH] [--state DIR] | skill sync --hide|--unhide CHECKOUT | idea add TITLE [--text TEXT] [--scope SCOPE] | idea list [--all] [--json] | idea show ID | idea review|ripe ID | idea promote ID --to SPEC | idea drop ID --reason TEXT | NAME [ARGS] (runs the extension igris-NAME)";

pub fn run(args: Vec<String>) -> ExitCode {
    let (args, no_color) = style::take_no_color(args);
    style::init(no_color);
    let kit = std::env::var("IGRIS_KIT").ok();
    let uses = std::env::var("IGRIS_USES").unwrap_or_default();
    if let Err(error) = kit_guard(&args, kit.as_deref(), &uses) {
        eprintln!("igris: {error}");
        return ExitCode::FAILURE;
    }
    if let Some(code) = extension::dispatch(&args) {
        return code;
    }
    match dispatch(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("igris: {error}");
            ExitCode::FAILURE
        }
    }
}

/// Inside a kit (`IGRIS_KIT`), Igris runs only the features the kit
/// declares in `uses.igris` (`IGRIS_USES`), and never what a person does:
/// pairing, grants, trust, secrets, setup, publishing (spec 0009 K4).
/// Calling another kit is checked against `uses.kits` when it runs.
fn kit_guard(args: &[String], kit: Option<&str>, uses: &str) -> Result<(), String> {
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
        [group, command, rest @ ..] if group == "skill" => skill::run(command, rest),
        [command, rest @ ..] if command == "update" => update::run(rest),
        [command, rest @ ..] if command == "fleet" => fleet::run(rest),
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
        _ => Err(USAGE.to_owned()),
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
        let guard = |line: &str, uses: &str| super::kit_guard(&args(line), Some("ci"), uses);
        assert!(
            super::kit_guard(&args("secret list"), None, "").is_ok(),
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
    fn the_version_comes_from_the_package() {
        assert_eq!(
            super::version_text(),
            format!("igris {}", env!("CARGO_PKG_VERSION"))
        );
    }
}
