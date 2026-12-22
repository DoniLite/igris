//! `igris setup`: adds the Igris MCP server and hooks to each harness's
//! user configuration. Preview by default; `--apply` writes; `--remove`
//! takes out what Igris added.

use igris_integration_shared::setup::{self, Setup};
use std::env;
use std::path::{Path, PathBuf};

use super::{option_value, policy::locations};

const HARNESSES: [&str; 4] = ["claude-code", "codex", "opencode", "hermes"];

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let apply = args.iter().any(|arg| arg == "--apply");
    let remove = args.iter().any(|arg| arg == "--remove");
    let (_, _, state_dir) = locations(args)?;
    let exe = match option_value(args, "--exe") {
        Some(path) => PathBuf::from(path),
        None => env::current_exe()
            .map_err(|error| format!("cannot find the igris executable: {error}"))?,
    };
    let exe = exe.display().to_string().replace('\\', "/");
    let home_option = option_value(args, "--home").map(PathBuf::from);
    let chosen = chosen_harnesses(args)?;
    let explicit = !chosen.is_empty();
    let harnesses = if explicit {
        chosen
    } else {
        HARNESSES.map(str::to_owned).to_vec()
    };

    let mut failed = false;
    for harness in &harnesses {
        let dir = harness_dir(harness, home_option.as_deref(), &|name| env::var(name).ok())?;
        println!("== {harness} ({})", dir.display());
        if !explicit && !dir.exists() {
            println!("   not found; skipped (pass --harness {harness} to set it up anyway)");
            continue;
        }
        let setup = harness_setup(harness, &exe, &dir);
        if let Err(error) = report(&setup, &state_dir, apply, remove) {
            println!("   error: {error}");
            failed = true;
        }
    }
    if !apply {
        println!("\nPreview only. Run again with --apply to write these changes.");
    }
    if failed {
        Err("setup did not complete for every harness".to_owned())
    } else {
        Ok(())
    }
}

fn chosen_harnesses(args: &[String]) -> Result<Vec<String>, String> {
    let mut chosen = Vec::new();
    for pair in args.windows(2) {
        if pair[0] == "--harness" {
            if !HARNESSES.contains(&pair[1].as_str()) {
                return Err(format!(
                    "unsupported harness `{}`; supported: {}",
                    pair[1],
                    HARNESSES.join(", ")
                ));
            }
            chosen.push(pair[1].clone());
        }
    }
    Ok(chosen)
}

/// The harness's user configuration directory. `home` replaces the user's
/// home and ignores the harnesses' own variables, for disposable setups.
fn harness_dir(
    harness: &str,
    home: Option<&Path>,
    var: &dyn Fn(&str) -> Option<String>,
) -> Result<PathBuf, String> {
    let own_variable = match harness {
        "claude-code" => Some("CLAUDE_CONFIG_DIR"),
        "codex" => Some("CODEX_HOME"),
        "hermes" => Some("HERMES_HOME"),
        _ => None,
    };
    if home.is_none()
        && let Some(dir) = own_variable.and_then(var).filter(|dir| !dir.is_empty())
    {
        return Ok(PathBuf::from(dir));
    }
    let home = match home {
        Some(home) => home.to_path_buf(),
        None => var("USERPROFILE")
            .or_else(|| var("HOME"))
            .map(PathBuf::from)
            .ok_or("cannot find the home directory; pass --home DIR")?,
    };
    Ok(match harness {
        "claude-code" => home.join(".claude"),
        "codex" => home.join(".codex"),
        "opencode" => home.join(".config").join("opencode"),
        _ => home.join(".hermes"),
    })
}

fn harness_setup(harness: &str, exe: &str, dir: &Path) -> Setup {
    match harness {
        "claude-code" => igris_integration_claude::setup(exe, dir),
        "codex" => igris_integration_codex::setup(exe, dir),
        "opencode" => igris_integration_opencode::setup(exe, dir),
        _ => igris_integration_hermes::setup(exe, dir),
    }
}

fn report(setup: &Setup, state_dir: &Path, apply: bool, remove: bool) -> Result<(), String> {
    let files = setup::prepare(setup, state_dir, remove)?;
    for file in &files {
        let plan = &file.plan;
        if plan.changes_nothing() {
            println!("   {}: up to date", file.path.display());
        } else {
            println!("   {}:", file.path.display());
            for entry in &plan.added {
                println!("     + {entry}");
            }
            for entry in &plan.removed {
                println!("     - {entry}");
            }
        }
        for key in &plan.kept {
            println!("     = `{key}` is already set, not by Igris; left unchanged");
        }
        if apply {
            setup::write(file)?;
        }
    }
    if !remove {
        for step in &setup.manual {
            println!("   to do by hand: {}", step.replace('\n', "\n     "));
        }
        for note in &setup.notes {
            println!("   note: {note}");
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn harness_directories_follow_their_own_variables() {
        let env = vars(&[("USERPROFILE", "C:/u"), ("CODEX_HOME", "D:/codex")]);
        assert_eq!(
            harness_dir("claude-code", None, &env).expect("dir"),
            Path::new("C:/u/.claude")
        );
        assert_eq!(
            harness_dir("codex", None, &env).expect("dir"),
            Path::new("D:/codex")
        );
        assert_eq!(
            harness_dir("opencode", None, &env).expect("dir"),
            Path::new("C:/u/.config/opencode")
        );
        assert_eq!(
            harness_dir("hermes", None, &env).expect("dir"),
            Path::new("C:/u/.hermes")
        );
    }

    #[test]
    fn an_explicit_home_ignores_harness_variables() {
        let env = vars(&[("CODEX_HOME", "D:/codex")]);
        assert_eq!(
            harness_dir("codex", Some(Path::new("T:/tmp")), &env).expect("dir"),
            Path::new("T:/tmp/.codex")
        );
    }

    #[test]
    fn unknown_harnesses_are_refused() {
        let args = ["--harness".to_owned(), "cursor".to_owned()];
        assert!(chosen_harnesses(&args).is_err());
    }
}
