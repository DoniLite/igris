mod autostart;
mod context;
mod daemon;
mod doctor;
mod evolution;
mod hook;
mod mcp;
mod memory;
mod models;
mod policy;
mod registry;
mod setup;
mod update;

use std::path::PathBuf;
use std::process::ExitCode;

pub fn run(args: Vec<String>) -> ExitCode {
    match dispatch(&args) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("igris: {error}");
            ExitCode::FAILURE
        }
    }
}

/// `igris <version>`, as `--version` prints it.
pub fn version_text() -> String {
    format!("igris {}", env!("CARGO_PKG_VERSION"))
}

fn dispatch(args: &[String]) -> Result<(), String> {
    match args {
        [flag] if flag == "--version" || flag == "-V" => {
            println!("{}", version_text());
            Ok(())
        }
        [group, command, rest @ ..] if group == "registry" && command == "init" => {
            registry::init(rest)
        }
        [group, command, rest @ ..] if group == "registry" && command == "validate" => {
            registry::validate(rest)
        }
        [group, command, rest @ ..] if group == "models" && command == "show" => {
            models::show(rest)
        }
        [command, rest @ ..] if command == "doctor" => doctor::run(rest),
        [command, rest @ ..] if command == "setup" => setup::run(rest),
        [group, command, rest @ ..] if group == "daemon" => daemon::run(command, rest),
        [group, command, rest @ ..] if group == "memory" => memory::run(command, rest),
        [command, rest @ ..] if command == "update" => update::run(rest),
        [group, command, rest @ ..] if group == "context" && command == "resolve" => {
            context::resolve(rest)
        }
        [group, command, rest @ ..] if group == "hook" && command == "pre-tool-use" => {
            hook::pre_tool_use(rest)
        }
        [group, command, rest @ ..] if group == "hook" && command == "session-start" => {
            hook::session_start(rest)
        }
        [group, command, rest @ ..] if group == "policy" && command == "apply" => {
            policy::apply(rest)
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
        _ => Err("usage: igris --version | registry init [--apply] [--path PATH] | registry validate [--path PATH] | models show --harness ID [--path PATH] | context resolve [--cwd PATH] [--json] [--path PATH] [--policies DIR] | setup [--harness claude-code|codex|opencode|hermes|daemon]... [--apply] [--remove] [--home DIR] [--exe PATH] [--path PATH] [--state DIR] | daemon run|start|stop|status [--path PATH] [--port PORT] | memory reindex [--json] [--path PATH] | memory search QUERY [--organization ORG] [--limit N] [--json] [--path PATH] | update [--check] [--source URL] [--path PATH] | doctor [--path PATH] [--policies DIR] [--state DIR] | hook pre-tool-use --harness claude-code|codex|hermes [--path PATH] [--policies DIR] | hook session-start --harness claude-code|codex [--path PATH] [--policies DIR] | policy apply --harness claude-code|opencode|codex --project ID [--apply] [--path PATH] [--policies DIR] [--state DIR] | evolve export --source PATH --sync-root PATH --base REVISION [--apply] | evolve prepare --source PATH --sync-root PATH --set PATH --upstream REVISION --candidate PATH [--apply] [--build] | evolve continue --candidate PATH [--build] | evolve skip --candidate PATH | evolve abort --candidate PATH | evolve build --candidate PATH | mcp serve [--root PATH] [--harness NAME] [--path PATH]".to_owned()),
    }
}

/// `--policies`, or `policies/` next to the registry.
pub(super) fn policies_dir(
    args: &[String],
    registry_path: &std::path::Path,
) -> Result<PathBuf, String> {
    match option_value(args, "--policies") {
        Some(dir) => Ok(PathBuf::from(dir)),
        None => Ok(registry_path
            .parent()
            .ok_or_else(|| "registry path has no parent directory".to_owned())?
            .join("policies")),
    }
}

pub(super) fn parse_path(args: &[String]) -> Result<PathBuf, String> {
    match option_value(args, "--path") {
        Some(path) => Ok(PathBuf::from(path)),
        None => igris_core::application::registry::default_path(),
    }
}

pub(super) fn option_value(args: &[String], option: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == option)
        .map(|pair| pair[1].clone())
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_version_comes_from_the_package() {
        assert_eq!(
            super::version_text(),
            format!("igris {}", env!("CARGO_PKG_VERSION"))
        );
    }
}
