//! `igris focus`: shows or sets the project a harness session works on
//! (spec 0011). Agents set it with `igris_focus`; this is the person's way
//! to see or change it from a terminal.

use igris::adapters::focus;
use igris::application::registry;

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let super::Locations {
        registry: registry_path,
        ..
    } = super::locations(args)?;
    let dir = focus::dir(&registry_path);
    let session = super::option_value(args, "--session");
    let project = positional(args);
    let clear = args.iter().any(|arg| arg == "--clear");
    match (session, project) {
        (None, None) if !clear => {
            let all = focus::list(&dir);
            if all.is_empty() {
                println!("No session has chosen a project.");
            }
            for (session, project) in all {
                println!("{session}\t{project}");
            }
            Ok(())
        }
        (Some(session), None) if clear => {
            focus::clear(&dir, &session)?;
            println!("{session} has no focus now.");
            Ok(())
        }
        (Some(session), None) => {
            match focus::get(&dir, &session) {
                Some(project) => println!("{project}"),
                None => println!("{session} has no focus."),
            }
            Ok(())
        }
        (Some(session), Some(project)) if !clear => {
            let registry = registry::load(&registry_path)?;
            if !registry.projects.iter().any(|known| known.id == project) {
                return Err(format!("no project `{project}` in the Igris registry"));
            }
            focus::set(&dir, &session, &project)?;
            println!("{session} now works on {project}.");
            Ok(())
        }
        _ => Err("usage: igris focus [--session ID [PROJECT | --clear]] [--path PATH]".to_owned()),
    }
}

/// The first argument that is neither an option nor an option's value.
fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        match arg.as_str() {
            "--session" | "--path" => skip = true,
            "--clear" => {}
            _ => return Some(arg.clone()),
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_project_is_the_argument_outside_options() {
        let args = |list: &[&str]| list.iter().map(|arg| (*arg).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            positional(&args(&[
                "--session",
                "o-codex-1",
                "app",
                "--path",
                "r.toml"
            ]))
            .as_deref(),
            Some("app")
        );
        assert_eq!(
            positional(&args(&["--session", "o-codex-1", "--clear"])),
            None
        );
    }
}
