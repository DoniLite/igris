//! `igris secret set|list|remove`: secrets a person gives Igris on this
//! machine (spec 0012). A value is read without being shown and never
//! printed.

use igris::adapters::keystore;
use igris::application::{registry, secrets};
use std::io::{IsTerminal, Read};

use super::{option_value, parse_path};

const USAGE: &str = "usage: igris secret set ID [--scope SCOPE] [--env NAME] [--description TEXT] [--stdin] | secret list [--json] | secret remove ID [--description]";

pub(super) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let root = super::space::root(&registry_path, args)?;
    let state = super::locations(args)?.state;
    let os = keystore::Os::for_registry(&registry_path);
    let machine = registry::load_if_exists(&registry_path)
        .ok()
        .flatten()
        .map(|registry| registry.machine.id)
        .unwrap_or_else(|| "machine".to_owned());
    match command {
        "set" => {
            let id = positional(args).ok_or(USAGE)?;
            let wanted = secrets::Description {
                id: id.clone(),
                scope: option_value(args, "--scope"),
                env: option_value(args, "--env"),
                description: option_value(args, "--description"),
            };
            let value = read_value(args.iter().any(|arg| arg == "--stdin"), &id)?;
            let set = secrets::set(&root, &state, &os, &wanted, &value, &machine)?;
            match set.store {
                secrets::Kept::Os => println!("`{id}` is kept by this system's credential store"),
                secrets::Kept::File => println!(
                    "`{id}` is kept in a file of this machine's state, readable only by you: this system offers no credential store here"
                ),
            }
            if let Some(path) = set.described {
                println!("described in the workspace (no value): {path}");
            }
            Ok(())
        }
        "list" => {
            let listed = secrets::list(&root, &state, &os)?;
            if args.iter().any(|arg| arg == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&listed).map_err(|error| error.to_string())?
                );
                return Ok(());
            }
            if listed.is_empty() {
                println!(
                    "the workspace describes no secret yet: `igris secret set ID --scope SCOPE --env NAME`"
                );
            }
            for secret in &listed {
                let state = match secret.state {
                    secrets::State::Present => "present",
                    secrets::State::Missing => "missing on this machine",
                    secrets::State::FileStore => "present, in the file store",
                };
                println!(
                    "{}  {}  {}  {state}",
                    secret.id,
                    secret.scope,
                    secret.env.as_deref().unwrap_or("(no variable)")
                );
            }
            Ok(())
        }
        "remove" => {
            let id = positional(args).ok_or(USAGE)?;
            let description = args.iter().any(|arg| arg == "--description");
            secrets::remove(&root, &state, &os, &id, description, &machine)?;
            println!("the value of `{id}` is deleted on this machine");
            if description {
                println!("its description is removed from the workspace");
            }
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    }
}

/// The value, typed without being shown or read from standard input; never
/// from an argument, which shells keep in their history.
fn read_value(from_stdin: bool, id: &str) -> Result<String, String> {
    if from_stdin {
        let mut value = String::new();
        std::io::stdin()
            .take(secrets::VALUE_LIMIT as u64 + 3)
            .read_to_string(&mut value)
            .map_err(|error| format!("cannot read the value: {error}"))?;
        // One line ending closes the value; anything longer is refused,
        // never cut.
        let value = value
            .strip_suffix("\r\n")
            .or_else(|| value.strip_suffix('\n'))
            .unwrap_or(&value);
        if value.len() > secrets::VALUE_LIMIT {
            return Err(format!(
                "the value is longer than {} bytes",
                secrets::VALUE_LIMIT
            ));
        }
        return Ok(value.to_owned());
    }
    if !std::io::stdin().is_terminal() {
        return Err(
            "type the value in a terminal, or pass it on standard input with --stdin".to_owned(),
        );
    }
    rpassword::prompt_password(format!("value of {id} (not shown): "))
        .map_err(|error| format!("cannot read the value: {error}"))
}

/// The first argument that is neither an option nor an option's value.
fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        if matches!(
            arg.as_str(),
            "--scope" | "--env" | "--description" | "--path" | "--dir" | "--state" | "--policies"
        ) {
            skip = true;
            continue;
        }
        if !arg.starts_with("--") {
            return Some(arg.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::positional;

    #[test]
    fn the_id_is_never_an_option_s_value() {
        let args: Vec<String> = ["--scope", "organization:acme", "acme.coolify", "--env", "X"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(positional(&args).as_deref(), Some("acme.coolify"));
    }
}
