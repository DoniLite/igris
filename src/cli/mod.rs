mod models;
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
        [group, command, rest @ ..] if group == "mcp" && command == "serve" => {
            let root = match option_value(rest, "--root") {
                Some(path) => PathBuf::from(path),
                None => env::current_dir().map_err(|error| error.to_string())?,
            };
            crate::protocols::mcp::serve_stdio(&root)
        }
        _ => Err("usage: igris registry init [--apply] [--path PATH] | registry validate [--path PATH] | models show --harness ID [--path PATH] | mcp serve [--root PATH]".to_owned()),
    }
}

pub(super) fn parse_path(args: &[String]) -> Result<PathBuf, String> {
    match option_value(args, "--path") {
        Some(path) => Ok(PathBuf::from(path)),
        None => crate::application::registry::default_path(),
    }
}

pub(super) fn option_value(args: &[String], option: &str) -> Option<String> {
    args.windows(2)
        .find(|pair| pair[0] == option)
        .map(|pair| pair[1].clone())
}
