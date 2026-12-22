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

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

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
