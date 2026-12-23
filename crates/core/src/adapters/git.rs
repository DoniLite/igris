//! Read-only Git facts about a project checkout. Outside a repository, or
//! when Git fails, every function returns nothing rather than an error:
//! session facts are best effort.

use std::path::Path;
use std::process::Command;

pub fn branch(root: &Path) -> Option<String> {
    first_line(git(root, &["rev-parse", "--abbrev-ref", "HEAD"])?)
}

pub fn head(root: &Path) -> Option<String> {
    first_line(git(root, &["rev-parse", "--short", "HEAD"])?)
}

/// Paths changed since `since` (committed or not) plus untracked files;
/// with no `since`, only uncommitted and untracked paths.
pub fn changed_files(root: &Path, since: Option<&str>) -> Vec<String> {
    let base = since.unwrap_or("HEAD");
    let mut paths: Vec<String> = [
        git(root, &["diff", "--name-only", base, "--"]),
        git(root, &["ls-files", "--others", "--exclude-standard"]),
    ]
    .into_iter()
    .flatten()
    .flat_map(|output| output.lines().map(str::to_owned).collect::<Vec<_>>())
    .filter(|line| !line.is_empty())
    .collect();
    paths.sort();
    paths.dedup();
    paths
}

/// `<short hash> <subject>` of commits after `since`, newest first.
pub fn commits_since(root: &Path, since: &str, limit: usize) -> Vec<String> {
    let range = format!("{since}..HEAD");
    let count = format!("--max-count={limit}");
    git(root, &["log", "--format=%h %s", &count, &range])
        .map(|output| output.lines().map(str::to_owned).collect())
        .unwrap_or_default()
}

/// The checkout's `origin` remote URL, when it has one.
pub fn origin(root: &Path) -> Option<String> {
    git(root, &["remote", "get-url", "origin"]).and_then(first_line)
}

fn first_line(output: String) -> Option<String> {
    output
        .lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.quotepath=off"])
        .args(args)
        .output()
        .ok()?;
    output
        .status
        .success()
        .then(|| String::from_utf8_lossy(&output.stdout).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::PathBuf;

    struct Repo(PathBuf);

    impl Repo {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("igris-git-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("repo dir");
            let repo = Repo(path);
            repo.run(&["init", "-q", "-b", "main"]);
            repo
        }

        fn run(&self, args: &[&str]) {
            let status = Command::new("git")
                .arg("-C")
                .arg(&self.0)
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .status()
                .expect("git runs");
            assert!(status.success(), "git {args:?}");
        }

        fn commit(&self, file: &str, message: &str) {
            fs::write(self.0.join(file), message).expect("write");
            self.run(&["add", file]);
            self.run(&["commit", "-q", "-m", message]);
        }
    }

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn branch_and_head_describe_the_checkout() {
        let repo = Repo::new("head");
        repo.commit("a.txt", "first");
        assert_eq!(branch(&repo.0).as_deref(), Some("main"));
        assert!(head(&repo.0).is_some_and(|hash| hash.len() >= 7));
    }

    #[test]
    fn changes_since_a_commit_include_commits_edits_and_untracked_files() {
        let repo = Repo::new("changes");
        repo.commit("a.txt", "first");
        let start = head(&repo.0).expect("head");
        repo.commit("b.txt", "second");
        fs::write(repo.0.join("a.txt"), "edited").expect("edit");
        fs::write(repo.0.join("new.txt"), "new").expect("untracked");
        assert_eq!(
            changed_files(&repo.0, Some(&start)),
            vec!["a.txt".to_owned(), "b.txt".to_owned(), "new.txt".to_owned()]
        );
        assert_eq!(
            changed_files(&repo.0, None),
            vec!["a.txt".to_owned(), "new.txt".to_owned()]
        );
    }

    #[test]
    fn commits_since_list_newer_commits_first() {
        let repo = Repo::new("commits");
        repo.commit("a.txt", "first");
        let start = head(&repo.0).expect("head");
        repo.commit("b.txt", "second");
        repo.commit("c.txt", "third");
        let commits = commits_since(&repo.0, &start, 10);
        assert_eq!(commits.len(), 2);
        assert!(
            commits[0].ends_with(" third") && commits[1].ends_with(" second"),
            "{commits:?}"
        );
        assert_eq!(commits_since(&repo.0, &start, 1).len(), 1);
    }

    #[test]
    fn outside_a_repository_there_are_no_facts() {
        let dir = std::env::temp_dir().join(format!("igris-git-none-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        assert_eq!(branch(&dir), None);
        assert_eq!(head(&dir), None);
        assert!(changed_files(&dir, None).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }
}
