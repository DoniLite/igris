//! `igris trust`: a person lets one session's grant requests apply without
//! a prompt, within a ceiling, until an end (spec 0010 G3).

use igris::application::{registry, trust};
use std::io::{BufRead, IsTerminal, Write};

use super::{option_value, parse_path};

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    match command {
        "list" => {
            let trusts = trust::list(&registry_path);
            if trusts.is_empty() {
                println!("no trusted sessions");
            }
            for trusted in trusts {
                println!(
                    "{} until {} ({}), by {}; {} grants so far",
                    trusted.session,
                    trusted.until,
                    trust::describe(&trusted.ceiling),
                    trusted.started_by,
                    trusted.granted.len()
                );
            }
            Ok(())
        }
        "off" => {
            let session = args
                .first()
                .filter(|arg| !arg.starts_with("--"))
                .ok_or("usage: igris trust off SESSION")?;
            match trust::end(&registry_path, session)? {
                Some(ended) => {
                    audit(&registry_path, &ended.summary());
                    println!("{}", ended.summary());
                }
                None => println!("{session} was not trusted"),
            }
            Ok(())
        }
        session => start(&registry_path, session, args),
    }
}

/// Starts a trust after the person at the terminal agrees to it: an
/// agent's shell has no terminal, so a session cannot trust itself.
fn start(registry_path: &std::path::Path, session: &str, args: &[String]) -> Result<(), String> {
    let usage = "usage: igris trust SESSION --ceiling ORG:context,workspace,tasks [--ceiling ...] [--until 4h]";
    if session.starts_with("--") {
        return Err(usage.to_owned());
    }
    let ceiling = args
        .windows(2)
        .filter(|pair| pair[0] == "--ceiling")
        .map(|pair| trust::parse_ceiling(&pair[1]))
        .collect::<Result<Vec<_>, _>>()?;
    if ceiling.is_empty() {
        return Err(usage.to_owned());
    }
    let until = option_value(args, "--until").unwrap_or_else(|| "4h".to_owned());
    let limit = registry::load_if_exists(registry_path)?.map_or(
        igris::domain::registry::CHAT_GRANT_HOURS * 3600,
        |registry| registry.chat_grant_seconds(),
    );
    if !std::io::stdin().is_terminal() {
        return Err("a person turns trust on in a terminal: run `igris trust` there".to_owned());
    }
    println!(
        "{session} will grant peer access without asking you, within {}, for {until}.",
        trust::describe(&ceiling)
    );
    println!("You own what it grants; `igris trust off {session}` ends it and lists its grants.");
    print!("trust it? [y/N] ");
    std::io::stdout()
        .flush()
        .map_err(|error| error.to_string())?;
    let mut line = String::new();
    std::io::stdin()
        .lock()
        .read_line(&mut line)
        .map_err(|error| error.to_string())?;
    if !matches!(line.trim(), "y" | "yes") {
        return Err("not trusted".to_owned());
    }
    let started = trust::start(registry_path, session, ceiling, &until, limit, "person")?;
    audit(
        registry_path,
        &format!("trust {session}: {}", trust::describe(&started.ceiling)),
    );
    println!(
        "trusted until {}; it also ends with the session",
        started.until
    );
    Ok(())
}

/// Records a trust's start or end in the node's audit log.
fn audit(registry_path: &std::path::Path, request: &str) {
    if let Ok(dir) = ::daemon::peer::Identity::dir(registry_path) {
        ::daemon::peer::audit_change(&dir.join("audit.log"), "-", request, "person", "terminal");
    }
}

#[cfg(test)]
mod tests {
    use igris::application::trust;

    #[test]
    fn trust_needs_a_terminal_and_off_lists_the_grants() {
        let dir = std::env::temp_dir().join(format!("igris-cli-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("registry.toml").display().to_string();
        let session = "t-20261224-100000-codex-3f2a";
        let refused = crate::dispatch(&[
            "trust".into(),
            session.into(),
            "--ceiling".into(),
            "Gurren:context".into(),
            "--path".into(),
            path.clone(),
        ])
        .expect_err("tests have no terminal, like an agent's shell");
        assert!(refused.contains("in a terminal"), "{refused}");
        assert!(trust::active(&dir.join("registry.toml"), session).is_none());

        let ceiling = vec![trust::parse_ceiling("Gurren:context").expect("ceiling")];
        trust::start(
            &dir.join("registry.toml"),
            session,
            ceiling,
            "1h",
            3600 * 12,
            "person",
        )
        .expect("start");
        crate::dispatch(&["trust".into(), "list".into(), "--path".into(), path.clone()])
            .expect("list");
        crate::dispatch(&[
            "trust".into(),
            "off".into(),
            session.into(),
            "--path".into(),
            path,
        ])
        .expect("off");
        assert!(trust::active(&dir.join("registry.toml"), session).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
