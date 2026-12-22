mod doctor;
mod evolution;
mod hook;
mod models;
mod policy;
mod registry;

use std::env;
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

fn dispatch(args: &[String]) -> Result<(), String> {
    match args {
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
        [group, command, rest @ ..] if group == "hook" && command == "pre-tool-use" => {
            hook::pre_tool_use(rest)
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
        [group, command, rest @ ..] if group == "mcp" && command == "serve" => {
            let root = match option_value(rest, "--root") {
                Some(path) => PathBuf::from(path),
                None => env::current_dir().map_err(|error| error.to_string())?,
            };
            igris_protocol_mcp::serve_stdio(&root)
        }
        _ => Err("usage: igris registry init [--apply] [--path PATH] | registry validate [--path PATH] | models show --harness ID [--path PATH] | doctor [--path PATH] [--policies DIR] [--state DIR] | hook pre-tool-use --harness claude-code|codex|hermes [--path PATH] [--policies DIR] | policy apply --harness claude-code|opencode|codex --project ID [--apply] [--path PATH] [--policies DIR] [--state DIR] | evolve export --source PATH --sync-root PATH --base REVISION [--apply] | evolve prepare --source PATH --sync-root PATH --set PATH --upstream REVISION --candidate PATH [--apply] [--build] | evolve continue --candidate PATH [--build] | evolve skip --candidate PATH | evolve abort --candidate PATH | evolve build --candidate PATH | mcp serve [--root PATH]".to_owned()),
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
