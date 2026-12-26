//! Servers kept in the workspace (spec 0028 A3): listing them and pinning
//! a server's host key once a person has confirmed it.

use crate::application::{space, space_sync};
use crate::domain::server::{self, ServerFile};
use crate::domain::space::{CATALOG, Entry, FileType};
use std::fs;
use std::path::Path;

/// The workspace's valid servers, sorted by id.
pub fn servers(root: &Path) -> Result<Vec<(Entry, ServerFile)>, String> {
    let mut found = Vec::new();
    for entry in space::scan(root)?.entries {
        if entry.file_type != FileType::Server {
            continue;
        }
        let Ok(text) = fs::read_to_string(root.join(&entry.path)) else {
            continue;
        };
        if let Ok(file) = server::validate(&text) {
            found.push((entry, file));
        }
    }
    found.sort_by(|a, b| a.1.id.cmp(&b.1.id));
    Ok(found)
}

/// Server `id` of the workspace.
pub fn find(root: &Path, id: &str) -> Result<(Entry, ServerFile), String> {
    servers(root)?
        .into_iter()
        .find(|(_, file)| file.id == id)
        .ok_or_else(|| format!("no server `{id}` in the workspace (servers/{id}.toml)"))
}

/// Records `host_key` as server `id`'s pinned host key and commits it;
/// returns the file's path. The rest of the file is kept as written.
pub fn pin(root: &Path, id: &str, host_key: &str, machine: &str) -> Result<String, String> {
    let (entry, _) = find(root, id)?;
    let path = root.join(&entry.path);
    if !fs::symlink_metadata(&path).is_ok_and(|metadata| metadata.is_file()) {
        return Err(format!(
            "{} is a link: Igris does not write through it",
            entry.path
        ));
    }
    let text = fs::read_to_string(&path)
        .map_err(|error| format!("cannot read {}: {error}", entry.path))?;
    let mut document: toml_edit::DocumentMut = text
        .parse()
        .map_err(|error| format!("{}: {error}", entry.path))?;
    document["host_key"] = toml_edit::value(host_key);
    let written = document.to_string();
    server::validate(&written)?;
    fs::write(&path, &written).map_err(|error| format!("cannot write {}: {error}", entry.path))?;
    space::check(root)?;
    space_sync::commit_paths(
        root,
        machine,
        &[entry.path.clone(), CATALOG.to_owned()],
        &format!("igris: pin the host key of server {id}"),
    )?;
    Ok(entry.path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::space::WorkspaceKind;

    const KEY: &str =
        "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJT65ZG03VDciRGtXoQUsPpSB8uSCYtng8lKN3Ix8MCL";

    struct Space(std::path::PathBuf);

    impl Drop for Space {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn workspace(name: &str) -> (Space, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("igris-servers-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        fs::create_dir_all(root.join("servers")).expect("servers");
        fs::write(
            root.join("servers/stalwart.toml"),
            "# The mail server.\ntype = \"server\"\nschema = 1\nid = \"stalwart\"\nhost = \"mail.example.com\"\nuser = \"igris-audit\"\nkey = \"mail.ssh\"\n",
        )
        .expect("server");
        fs::write(
            root.join("servers/broken.toml"),
            "type = \"server\"\nschema = 1\nid = \"broken\"\nhost = \"-x\"\nuser = \"u\"\nkey = \"k\"\n",
        )
        .expect("broken");
        fs::write(
            root.join("servers/a.toml"),
            "type = \"server\"\nschema = 1\nid = \"zeta\"\nhost = \"10.0.0.2\"\nuser = \"deploy\"\nkey = \"zeta.ssh\"\n",
        )
        .expect("zeta");
        space_sync::init_repo(&root).expect("repo");
        space::check(&root).expect("check");
        (Space(dir), root)
    }

    #[test]
    fn servers_are_listed_and_a_host_key_is_pinned_in_place() {
        let (_dir, root) = workspace("pin");
        let listed = servers(&root).expect("servers");
        assert_eq!(
            listed
                .iter()
                .map(|(_, file)| file.id.as_str())
                .collect::<Vec<_>>(),
            ["stalwart", "zeta"],
            "sorted by id, an invalid server left out"
        );
        assert_eq!(listed[0].0.path, "servers/stalwart.toml");
        let path = pin(&root, "stalwart", KEY, "m").expect("pin");
        let text = fs::read_to_string(root.join(&path)).expect("file");
        assert!(
            text.starts_with("# The mail server."),
            "kept as written: {text}"
        );
        assert_eq!(
            find(&root, "stalwart")
                .expect("found")
                .1
                .host_key
                .as_deref(),
            Some(KEY)
        );
        let log = std::process::Command::new("git")
            .arg("-C")
            .arg(&root)
            .args(["log", "-1", "--format=%s"])
            .output()
            .expect("git");
        assert!(
            String::from_utf8_lossy(&log.stdout).contains("pin the host key of server stalwart"),
            "committed"
        );
    }

    #[test]
    fn only_a_known_server_takes_a_well_formed_host_key() {
        let (_dir, root) = workspace("refused");
        assert!(
            pin(&root, "stalwart", "ssh-ed25519", "m")
                .unwrap_err()
                .contains("<type> <base64>")
        );
        assert!(
            pin(&root, "nowhere", KEY, "m")
                .unwrap_err()
                .contains("no server `nowhere`")
        );
        assert!(find(&root, "stalwart").expect("found").1.host_key.is_none());
    }
}
