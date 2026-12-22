//! Git worktrees for tasks: each launched task works on its own branch in
//! its own folder, never in the person's checkout.

use std::path::Path;
use std::process::Command;

/// Creates `path` as a worktree of `repository` on a new `branch` from
/// `base` (a commit, branch, or `HEAD`).
pub fn add(repository: &Path, path: &Path, branch: &str, base: &str) -> Result<(), String> {
    run(
        repository,
        &[
            "worktree".as_ref(),
            "add".as_ref(),
            "-b".as_ref(),
            branch.as_ref(),
            path.as_os_str(),
            base.as_ref(),
        ],
    )
}

fn run(repository: &Path, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(repository)
        .args(args)
        .output()
        .map_err(|error| format!("cannot run git: {error}"))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(format!(
            "git worktree failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn a_worktree_gets_its_own_branch_and_folder() {
        let dir = std::env::temp_dir().join(format!("igris-worktree-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let repo = dir.join("repo");
        fs::create_dir_all(&repo).expect("repo");
        let git = |args: &[&str]| {
            assert!(
                Command::new("git")
                    .arg("-C")
                    .arg(&repo)
                    .args(args)
                    .output()
                    .expect("git")
                    .status
                    .success(),
                "{args:?}"
            );
        };
        git(&["init", "-q", "-b", "main"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "--allow-empty",
            "-m",
            "start",
        ]);
        let path = dir.join("task");
        add(&repo, &path, "igris/task/t-1", "HEAD").expect("worktree");
        assert!(path.join(".git").exists());
        assert!(add(&repo, &dir.join("again"), "igris/task/t-1", "HEAD").is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
