use super::*;
use crate::domain::space::WorkspaceKind;
use std::path::PathBuf;

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn workspace(name: &str) -> (Scratch, PathBuf) {
    let dir = std::env::temp_dir().join(format!("igris-nodes-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    let root = dir.join("space");
    space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
    first_commit(&root);
    (Scratch(dir), root)
}

fn first_commit(root: &Path) {
    space_sync::init_repo(root).expect("repo");
    space_sync::git(root, &["add", "-A"]).expect("add");
    space_sync::git(
        root,
        &[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "-m",
            "start",
        ],
    )
    .expect("commit");
}

fn key(digit: char) -> String {
    format!("sha256:{}", digit.to_string().repeat(64))
}

fn git(dir: &Path, args: &[&str]) -> String {
    space_sync::git(dir, args).expect("git")
}

#[test]
fn adopted_nodes_are_listed_committed_and_disowned() {
    let (_scratch, root) = workspace("adopt");
    let path = adopt(&root, "laptop", &key('a'), Some("Work laptop"), "pc").unwrap();
    assert_eq!(path, "nodes/laptop.toml");
    adopt(&root, "vps", &key('b'), None, "pc").unwrap();
    let listed = members(&root).unwrap();
    assert_eq!(
        listed
            .iter()
            .map(|m| (m.id.as_str(), m.fingerprint.clone(), m.name.clone()))
            .collect::<Vec<_>>(),
        [
            ("laptop", key('a'), Some("Work laptop".to_owned())),
            ("vps", key('b'), None)
        ]
    );
    assert_eq!(git(&root, &["status", "--porcelain"]), "", "committed");
    assert!(git(&root, &["log", "-1", "--format=%s"]).contains("vps"));
    assert_eq!(
        adopt(&root, "vps", &key('b'), None, "pc").unwrap(),
        "nodes/vps.toml",
        "again: no change"
    );
    assert_eq!(disown(&root, "vps", "pc").unwrap(), "nodes/vps.toml");
    assert_eq!(members(&root).unwrap().len(), 1);
    assert_eq!(git(&root, &["status", "--porcelain"]), "");
    assert!(disown(&root, "vps", "pc").unwrap_err().contains("vps"));
}

#[test]
fn a_node_is_listed_once_by_id_and_by_key() {
    let (_scratch, root) = workspace("once");
    adopt(&root, "laptop", &key('a'), None, "pc").unwrap();
    assert!(
        adopt(&root, "laptop", &key('b'), None, "pc")
            .unwrap_err()
            .contains("another key")
    );
    assert!(
        adopt(&root, "other", &key('a'), None, "pc")
            .unwrap_err()
            .contains("laptop")
    );
    assert!(adopt(&root, "../x", &key('c'), None, "pc").is_err());
    assert!(adopt(&root, "x", "sha256:abc", None, "pc").is_err());
    assert_eq!(members(&root).unwrap().len(), 1);
}

#[test]
fn clones_share_the_identity_and_other_workspaces_do_not() {
    let (scratch, root) = workspace("identity");
    let first = identity(&root).unwrap();
    assert_eq!(first.len(), 40, "{first}");
    let clone = scratch.0.join("clone");
    git(
        &scratch.0,
        &[
            "clone",
            "-q",
            root.to_str().unwrap(),
            clone.to_str().unwrap(),
        ],
    );
    adopt(&root, "laptop", &key('a'), None, "pc").unwrap();
    assert_eq!(
        identity(&clone).unwrap(),
        first,
        "later commits do not change it"
    );
    let other = scratch.0.join("other");
    space::init(&other, WorkspaceKind::Personal, "Someone else").expect("init");
    first_commit(&other);
    assert_ne!(identity(&other).unwrap(), first);
    assert!(identity(&scratch.0.join("missing")).is_err());
}
