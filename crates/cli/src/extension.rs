//! `igris <name>`: runs `igris-<name>`, an extension the owner installed,
//! found in the folders the registry lists (`[extensions] dirs`), then on
//! `PATH`; never in a project or the current folder, and never under a
//! built-in command's name. An extension runs with the same limits as a
//! task: a time limit (default two hours) that ends its process tree, and
//! the user's environment with only `IGRIS_REGISTRY` and `IGRIS_EXE` added.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Commands of `igris` itself: no extension takes their names.
const BUILT_IN: &[&str] = &[
    "context",
    "daemon",
    "doctor",
    "evolve",
    "extensions",
    "focus",
    "help",
    "hook",
    "idea",
    "mcp",
    "memory",
    "models",
    "node",
    "policy",
    "registry",
    "setup",
    "space",
    "task",
    "update",
    "version",
];

/// Default time an extension may run, as a task.
const DEFAULT_TIME_LIMIT: Duration = Duration::from_secs(igris::domain::task::DEFAULT_TIME_LIMIT);

/// An extension name: a lowercase letter, then lowercase letters, digits,
/// and `-`; never a built-in command.
fn is_extension_name(name: &str) -> bool {
    let mut characters = name.chars();
    name.len() <= 40
        && characters
            .next()
            .is_some_and(|first| first.is_ascii_lowercase())
        && characters.all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == '-'
        })
        && !BUILT_IN.contains(&name)
}

fn trusted_dirs(dirs: &[PathBuf], projects: &[PathBuf]) -> Vec<PathBuf> {
    dirs.iter()
        .filter(|dir| dir.is_absolute() && !projects.iter().any(|project| dir.starts_with(project)))
        .cloned()
        .collect()
}

/// The program of extension `name`: in the owner's `dirs`, then on `path`.
fn find_in(
    name: &str,
    dirs: &[PathBuf],
    path: &OsStr,
    extensions: &str,
    projects: &[PathBuf],
) -> Option<PathBuf> {
    if !is_extension_name(name) {
        return None;
    }
    let program = format!("igris-{name}");
    trusted_dirs(dirs, projects)
        .iter()
        .find_map(|dir| igris::adapters::program::find_in(&program, dir.as_os_str(), extensions))
        .or_else(|| igris::adapters::program::find_trusted_in(&program, path, extensions, projects))
}

/// Every extension found, by name, the first of each name winning.
fn list_in(
    dirs: &[PathBuf],
    path: &OsStr,
    extensions: &str,
    projects: &[PathBuf],
) -> Vec<(String, PathBuf)> {
    let on_path: Vec<PathBuf> = std::env::split_paths(path).collect();
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    for dir in trusted_dirs(dirs, projects)
        .into_iter()
        .chain(trusted_dirs(&on_path, projects))
    {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut names: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.path().is_file())
            .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
            .collect();
        names.sort();
        for file in names {
            let Some(rest) = file.strip_prefix("igris-") else {
                continue;
            };
            let name = if extensions.is_empty() {
                Some(rest)
            } else {
                extensions
                    .split(';')
                    .filter(|extension| !extension.is_empty())
                    .find_map(|extension| {
                        let cut = rest.len().checked_sub(extension.len())?;
                        (rest.is_char_boundary(cut) && rest[cut..].eq_ignore_ascii_case(extension))
                            .then(|| &rest[..cut])
                    })
            };
            if let Some(name) = name
                && is_extension_name(name)
                && !found.iter().any(|(known, _)| known == name)
            {
                found.push((name.to_owned(), dir.join(&file)));
            }
        }
    }
    found.sort();
    found
}

/// The owner's extension folders, the projects, and the time limit.
fn settings(registry_path: &Path) -> (Vec<PathBuf>, Vec<PathBuf>, Duration) {
    let registry = igris::application::registry::load_if_exists(registry_path)
        .ok()
        .flatten();
    let Some(registry) = registry else {
        return (Vec::new(), Vec::new(), DEFAULT_TIME_LIMIT);
    };
    let extensions = registry.extensions.clone().unwrap_or_default();
    (
        extensions.dirs.iter().map(PathBuf::from).collect(),
        registry
            .projects
            .iter()
            .map(|project| PathBuf::from(&project.path))
            .collect(),
        extensions
            .time_limit
            .map_or(DEFAULT_TIME_LIMIT, Duration::from_secs),
    )
}

fn path_and_extensions() -> (std::ffi::OsString, String) {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let extensions = if cfg!(windows) {
        std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_owned())
    } else {
        String::new()
    };
    (path, extensions)
}

/// Runs `igris <name> ...` when `name` is an installed extension; `None`
/// leaves the arguments to the built-in commands.
pub(crate) fn dispatch(args: &[String]) -> Option<std::process::ExitCode> {
    let (name, rest) = args.split_first()?;
    if !is_extension_name(name) {
        return None;
    }
    let registry_path = igris::application::registry::default_path().ok()?;
    let (dirs, projects, limit) = settings(&registry_path);
    let (path, extensions) = path_and_extensions();
    let program = find_in(name, &dirs, &path, &extensions, &projects)?;
    Some(match run_program(&program, rest, &registry_path, limit) {
        Ok(code) => std::process::ExitCode::from(u8::try_from(code).unwrap_or(1)),
        Err(error) => {
            eprintln!("igris: {error}");
            std::process::ExitCode::FAILURE
        }
    })
}

/// `igris extensions`: the extensions found, with their programs.
pub(crate) fn list(args: &[String]) -> Result<(), String> {
    let registry_path = super::parse_path(args)?;
    let (dirs, projects, _) = settings(&registry_path);
    let (path, extensions) = path_and_extensions();
    let found = list_in(&dirs, &path, &extensions, &projects);
    if found.is_empty() {
        println!(
            "no extensions: put an `igris-<name>` program in a folder of [extensions] dirs or on PATH"
        );
    }
    for (name, program) in found {
        println!("{name}  {}", program.display());
    }
    Ok(())
}

/// Runs an extension to its end or its time limit; its exit code.
fn run_program(
    program: &Path,
    args: &[String],
    registry_path: &Path,
    limit: Duration,
) -> Result<i32, String> {
    use std::io::IsTerminal;
    let mut command = std::process::Command::new(program);
    command.args(args).env("IGRIS_REGISTRY", registry_path);
    if let Ok(exe) = std::env::current_exe() {
        command.env("IGRIS_EXE", exe);
    }
    // At a terminal the extension stays in the foreground process group,
    // so Ctrl-C reaches it; otherwise it leads its own, ended as a whole.
    let grouped = !std::io::stdin().is_terminal();
    if grouped {
        daemon::tasks::tree::prepare(&mut command);
    }
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start {}: {error}", program.display()))?;
    let group = daemon::tasks::tree::contain(&child);
    let deadline = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Ok(status.code().unwrap_or(1)),
            Ok(None) if std::time::Instant::now() >= deadline => {
                if let Ok(group) = &group
                    && (grouped || cfg!(windows))
                {
                    group.terminate();
                }
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!(
                    "{} was ended after its time limit of {} s",
                    program.display(),
                    limit.as_secs()
                ));
            }
            Ok(None) => std::thread::sleep(Duration::from_millis(50)),
            Err(error) => return Err(format!("cannot wait for {}: {error}", program.display())),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("igris-ext-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        Scratch(dir)
    }

    const EXTENSIONS: &str = if cfg!(windows) { ".CMD" } else { "" };

    /// Writes the extension `igris-<name>` in `dir`.
    fn extension(dir: &Path, name: &str, windows: &str, unix: &str) -> PathBuf {
        fs::create_dir_all(dir).expect("dir");
        let (file, body) = if cfg!(windows) {
            (
                format!("igris-{name}.cmd"),
                format!("@echo off\r\n{}\r\n", windows.replace('\n', "\r\n")),
            )
        } else {
            (format!("igris-{name}"), format!("#!/bin/sh\n{unix}\n"))
        };
        let path = dir.join(file);
        fs::write(&path, body).expect("script");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("mode");
        }
        path
    }

    #[test]
    fn extensions_come_from_owner_folders_then_path_never_projects_or_built_ins() {
        let scratch = scratch("find");
        let owner = scratch.0.join("owner");
        let on_path = scratch.0.join("path");
        let project = scratch.0.join("project");
        let mine = extension(&owner, "hello", "echo", "echo");
        extension(&on_path, "hello", "echo", "echo");
        let lint = extension(&on_path, "lint", "echo", "echo");
        extension(&on_path, "task", "echo", "echo");
        extension(&project.join("bin"), "planted", "echo", "echo");
        let path = std::env::join_paths([PathBuf::from("."), project.join("bin"), on_path.clone()])
            .expect("path");
        let dirs = [owner.clone(), project.join("bin")];
        let projects = [project.clone()];
        let found = |name: &str| find_in(name, &dirs, &path, EXTENSIONS, &projects);
        assert_eq!(
            found("hello"),
            Some(mine.clone()),
            "the owner's folder comes first"
        );
        assert_eq!(found("lint"), Some(lint.clone()));
        assert_eq!(found("task"), None, "an extension took a built-in name");
        assert_eq!(found("planted"), None, "an extension came from a project");
        assert_eq!(found("../x"), None);
        assert_eq!(
            list_in(&dirs, &path, EXTENSIONS, &projects),
            [("hello".to_owned(), mine), ("lint".to_owned(), lint)]
        );
    }

    #[test]
    fn an_extension_gets_the_registry_and_its_exit_code_comes_back() {
        let scratch = scratch("run");
        let program = extension(
            &scratch.0,
            "code",
            "echo %IGRIS_REGISTRY%> \"%~dp0seen.txt\"\nexit /b 3",
            "echo \"$IGRIS_REGISTRY\" > \"$(dirname \"$0\")/seen.txt\"\nexit 3",
        );
        let registry = scratch.0.join("registry.toml");
        let code = run_program(&program, &[], &registry, Duration::from_secs(30)).expect("ran");
        assert_eq!(code, 3);
        let seen = fs::read_to_string(scratch.0.join("seen.txt")).expect("seen");
        assert_eq!(seen.trim(), registry.display().to_string());
    }

    #[test]
    fn an_extension_past_its_time_limit_is_ended() {
        let scratch = scratch("limit");
        let program = extension(
            &scratch.0,
            "loop",
            ":loop\nping -n 2 127.0.0.1 >nul\ngoto loop",
            "while true; do sleep 0.2; done",
        );
        let started = std::time::Instant::now();
        let error = run_program(
            &program,
            &[],
            &scratch.0.join("r.toml"),
            Duration::from_secs(1),
        )
        .expect_err("ran past its limit");
        assert!(error.contains("time limit"), "{error}");
        assert!(started.elapsed() < Duration::from_secs(15));
    }
}
