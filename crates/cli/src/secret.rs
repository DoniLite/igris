//! `igris secret set|list|remove`: secrets a person gives Igris on this
//! machine (spec 0012). A value is read without being shown and never
//! printed.

use igris::adapters::keystore;
use igris::application::{registry, secrets};
use std::io::{IsTerminal, Read};

use super::{option_value, parse_path};

const USAGE: &str = "usage: igris secret set ID [--scope SCOPE] [--env NAME] [--description TEXT] [--stdin] | secret list [--json] | secret remove ID [--description] | secret run [--project ID] -- COMMAND ARGS...";

pub(super) fn run(command: &str, args: &[String]) -> Result<(), String> {
    // What follows `--` is the command `secret run` launches.
    let split = args.iter().position(|arg| arg == "--");
    let (args, launched) = match split {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &args[args.len()..]),
    };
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
        "run" => {
            let program = launched.first().ok_or(USAGE)?;
            let project = project(&registry_path, args)?;
            let gift = secrets::for_project(&root, &state, &os, &project)?;
            for note in &gift.notes {
                eprintln!("igris: not given: {note}");
            }
            let code = launch(program, &launched[1..], &gift.given)?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    }
}

/// The project `secret run` works for: `--project`, the project of the
/// Igris task this runs in (`IGRIS_PROJECT`), or the one containing the
/// current folder. Never a guess.
fn project(
    registry_path: &std::path::Path,
    args: &[String],
) -> Result<igris::domain::registry::Project, String> {
    let registry = registry::load(registry_path)?;
    let named = chosen(
        option_value(args, "--project"),
        std::env::var("IGRIS_TASK_ID")
            .ok()
            .filter(|id| !id.is_empty()),
        std::env::var("IGRIS_PROJECT")
            .ok()
            .filter(|id| !id.is_empty()),
    )?;
    let found = match &named {
        Some(id) => registry.projects.iter().find(|project| &project.id == id),
        None => {
            let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
            registry.project_containing(&cwd.display().to_string())
        }
    };
    match (found, named) {
        (Some(project), _) => Ok(project.clone()),
        (None, Some(id)) => Err(format!("no project `{id}` in the registry")),
        (None, None) => {
            Err("this folder is in no registered project: name it with --project ID".to_owned())
        }
    }
}

/// The project named for `secret run`. Inside an Igris task it is the
/// task's own project: another one is refused, so a task's agent does not
/// reach the secrets of a scope it was not launched for by mistake. (Igris
/// is no sandbox: a process of the same user can still read the store.)
fn chosen(
    flag: Option<String>,
    task: Option<String>,
    task_project: Option<String>,
) -> Result<Option<String>, String> {
    match (task, task_project, flag) {
        (Some(task), Some(own), Some(other)) if other != own => Err(format!(
            "task {task} works for project `{own}`: it receives only that project's secrets, not `{other}`'s"
        )),
        (Some(_), Some(own), _) => Ok(Some(own)),
        (_, own, flag) => Ok(flag.or(own)),
    }
}

/// Runs `program` with the secrets' variables, passing its output on with
/// every value replaced by `[secret ID]`; answers its exit code.
fn launch(program: &str, args: &[String], given: &[secrets::Given]) -> Result<i32, String> {
    use std::process::{Command, Stdio};
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for secret in given {
        command.env(&secret.env, &secret.value);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start `{program}`: {error}"))?;
    let pairs: Vec<(String, String)> = given
        .iter()
        .map(|secret| (secret.id.clone(), secret.value.clone()))
        .collect();
    let redactor = std::sync::Arc::new(igris::domain::redact::Redactor::new(&pairs));
    let out = child.stdout.take().map(|pipe| {
        let redactor = redactor.clone();
        std::thread::spawn(move || relay(pipe, std::io::stdout(), &redactor))
    });
    let err = child.stderr.take().map(|pipe| {
        let redactor = redactor.clone();
        std::thread::spawn(move || relay(pipe, std::io::stderr(), &redactor))
    });
    for handle in [out, err].into_iter().flatten() {
        let _ = handle.join();
    }
    let status = child
        .wait()
        .map_err(|error| format!("`{program}` did not finish: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return Ok(128 + signal);
        }
    }
    Ok(status.code().unwrap_or(1))
}

/// Copies `from` to `to` through the redactor, chunk by chunk, keeping
/// UTF-8 characters whole; bytes that are not UTF-8 are shown replaced.
fn relay(
    mut from: impl Read,
    mut to: impl std::io::Write,
    redactor: &igris::domain::redact::Redactor,
) {
    let mut stream = redactor.stream();
    let mut pending: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        };
        pending.extend_from_slice(&buffer[..read]);
        let text = igris::domain::redact::take_utf8(&mut pending);
        let _ = to.write_all(stream.push(&text).as_bytes());
        let _ = to.flush();
    }
    let rest = String::from_utf8_lossy(&pending).into_owned();
    let mut tail = stream.push(&rest);
    tail.push_str(&stream.finish());
    let _ = to.write_all(tail.as_bytes());
    let _ = to.flush();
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
    use super::{chosen, positional};

    #[test]
    fn inside_a_task_only_its_own_project_is_served() {
        let some = |text: &str| Some(text.to_owned());
        assert!(chosen(some("acme-site"), some("t1"), some("billing")).is_err());
        assert_eq!(
            chosen(None, some("t1"), some("billing")),
            Ok(some("billing"))
        );
        assert_eq!(
            chosen(some("billing"), some("t1"), some("billing")),
            Ok(some("billing"))
        );
        assert_eq!(
            chosen(some("site"), None, some("billing")),
            Ok(some("site"))
        );
        assert_eq!(chosen(None, None, None), Ok(None));
    }

    #[test]
    fn the_id_is_never_an_option_s_value() {
        let args: Vec<String> = ["--scope", "organization:acme", "acme.coolify", "--env", "X"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(positional(&args).as_deref(), Some("acme.coolify"));
    }
}
