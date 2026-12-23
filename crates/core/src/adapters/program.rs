//! Finding a program on `PATH`, the way a shell would on each system.

use std::ffi::OsStr;
use std::path::PathBuf;

/// The first `program` on the process `PATH`.
pub fn find(program: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_owned());
    find_in(program, &path, if cfg!(windows) { &extensions } else { "" })
}

/// The first `program` on `path`. With Windows `extensions`, each is tried
/// before the bare name: npm puts a shell script named `codex` beside
/// `codex.cmd`, and Windows cannot start the script.
pub fn find_in(program: &str, path: &OsStr, extensions: &str) -> Option<PathBuf> {
    if program.contains('/') || program.contains('\\') {
        let candidate = PathBuf::from(program);
        return candidate.is_file().then_some(candidate);
    }
    let mut names: Vec<String> = extensions
        .split(';')
        .filter(|extension| !extension.is_empty())
        .map(|extension| format!("{program}{}", extension.to_ascii_lowercase()))
        .collect();
    names.push(program.to_owned());
    std::env::split_paths(path).find_map(|dir| {
        names
            .iter()
            .map(|name| dir.join(name))
            .find(|candidate| candidate.is_file())
    })
}

/// The first `program` on the process `PATH` that Igris may start on the
/// owner's behalf: see [`find_trusted_in`].
pub fn find_trusted(program: &str, projects: &[PathBuf]) -> Option<PathBuf> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let extensions = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_owned());
    find_trusted_in(
        program,
        &path,
        if cfg!(windows) { &extensions } else { "" },
        projects,
    )
}

/// Like [`find_in`], but never from the current folder or a project: an
/// absolute `program` or a `PATH` folder must be absolute and outside every
/// folder of `projects`, and a relative path such as `./x` is refused.
pub fn find_trusted_in(
    program: &str,
    path: &OsStr,
    extensions: &str,
    projects: &[PathBuf],
) -> Option<PathBuf> {
    let inside_project = |candidate: &std::path::Path| {
        projects
            .iter()
            .any(|project| candidate.starts_with(project))
    };
    if program.contains('/') || program.contains('\\') {
        let candidate = PathBuf::from(program);
        return (candidate.is_absolute() && !inside_project(&candidate))
            .then(|| find_in(program, path, extensions))
            .flatten();
    }
    let trusted: Vec<PathBuf> = std::env::split_paths(path)
        .filter(|dir| dir.is_absolute() && !inside_project(dir))
        .collect();
    let trusted = std::env::join_paths(trusted).ok()?;
    find_in(program, &trusted, extensions)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_trusted_search_skips_relative_entries_and_project_folders() {
        let dir = std::env::temp_dir().join(format!("igris-trusted-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        for folder in ["project/bin", "tools"] {
            fs::create_dir_all(dir.join(folder)).expect("dir");
            fs::write(dir.join(folder).join("helper"), "#!/bin/sh").expect("program");
        }
        let path = std::env::join_paths([
            std::path::PathBuf::from("."),
            dir.join("project/bin"),
            dir.join("tools"),
        ])
        .expect("path");
        let projects = [dir.join("project")];
        assert_eq!(
            find_trusted_in("helper", &path, "", &projects),
            Some(dir.join("tools/helper"))
        );
        assert_eq!(
            find_trusted_in("helper", &path, "", &[]),
            Some(dir.join("project/bin/helper"))
        );
        assert_eq!(
            find_trusted_in(
                &dir.join("project/bin/helper").display().to_string(),
                &path,
                "",
                &projects
            ),
            None,
            "an absolute program inside a project"
        );
        assert_eq!(
            find_trusted_in("./helper", &path, "", &[]),
            None,
            "a relative program"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn windows_extensions_win_over_a_bare_script() {
        let dir = std::env::temp_dir().join(format!("igris-program-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).expect("dir");
        fs::write(dir.join("bin/codex"), "#!/bin/sh").expect("script");
        fs::write(dir.join("bin/codex.cmd"), "@echo off").expect("cmd");
        let path = std::env::join_paths([dir.join("empty"), dir.join("bin")]).expect("path");
        assert_eq!(
            find_in("codex", &path, ".EXE;.CMD"),
            Some(dir.join("bin/codex.cmd"))
        );
        assert_eq!(find_in("codex", &path, ""), Some(dir.join("bin/codex")));
        assert_eq!(find_in("claude", &path, ".EXE;.CMD"), None);
        let _ = fs::remove_dir_all(&dir);
    }
}
