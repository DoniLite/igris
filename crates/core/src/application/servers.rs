//! Servers kept in the workspace (spec 0028 A3): listing them and pinning
//! a server's host key once a person has confirmed it.

use crate::application::{secrets, space, space_sync};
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

/// What `igris ssh` needs to reach a server: where, the host key to
/// expect, and the private key.
pub struct Access {
    pub server: ServerFile,
    pub host_key: String,
    pub key: String,
}

impl std::fmt::Debug for Access {
    /// Never the private key, even in a debug print.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("Access")
            .field("server", &self.server)
            .field("host_key", &self.host_key)
            .finish_non_exhaustive()
    }
}

/// Server `id`, reached from `place`: its host key is pinned, and both its
/// scope and its key's cover the place, as for a secret.
pub fn access(
    root: &Path,
    state: &Path,
    os: &dyn secrets::Keystore,
    place: Option<&crate::domain::registry::Project>,
    id: &str,
) -> Result<Access, String> {
    let (_, server) = find(root, id)?;
    let host_key = server.host_key.clone().ok_or_else(|| {
        format!("server `{id}` has no pinned host key: a person runs `igris server pin {id}` first")
    })?;
    let scope = server.scope.clone().unwrap_or_else(|| "all".to_owned());
    if !secrets::covers_place(root, &scope, place)? {
        return Err(format!(
            "server `{id}` has scope {scope}: not reachable {}",
            secrets::place_text(place)
        ));
    }
    let key = secrets::ssh_key(root, state, os, place, &server.key)?;
    Ok(Access {
        server,
        host_key,
        key,
    })
}

/// Checks that a kit from `origin` may reach each server it lists in
/// `uses.servers` from `place` (spec 0028 A3): declared here, scoped where
/// a kit from there may reach, and covering the place.
pub fn for_kit(
    root: &Path,
    place: Option<&crate::domain::registry::Project>,
    wanted: &[String],
    origin: secrets::KitOrigin<'_>,
) -> Result<(), String> {
    let declared = servers(root)?;
    for id in wanted {
        let (_, server) = declared
            .iter()
            .find(|(_, server)| &server.id == id)
            .ok_or_else(|| format!("the kit lists server `{id}`, which the workspace does not declare (servers/{id}.toml)"))?;
        let scope = server.scope.clone().unwrap_or_else(|| "all".to_owned());
        if !origin.allows(&scope) {
            return Err(format!(
                "server `{id}` has scope {scope}: a kit {} may not reach it",
                origin.text()
            ));
        }
        if !secrets::covers_place(root, &scope, place)? {
            return Err(format!(
                "server `{id}` has scope {scope}: not reachable {}",
                secrets::place_text(place)
            ));
        }
    }
    Ok(())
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

    /// A machine without a credential store: values go to Igris's file.
    struct NoStore;

    impl secrets::Keystore for NoStore {
        fn set(&self, _: &str, _: &str) -> Result<(), secrets::StoreError> {
            Err(secrets::StoreError::Unavailable("none".to_owned()))
        }
        fn get(&self, _: &str) -> Result<Option<String>, secrets::StoreError> {
            Err(secrets::StoreError::Unavailable("none".to_owned()))
        }
        fn remove(&self, _: &str) -> Result<(), secrets::StoreError> {
            Ok(())
        }
    }

    fn billing() -> crate::domain::registry::Project {
        crate::domain::registry::Project {
            id: "billing".into(),
            organization: "acme".into(),
            remote: "r".into(),
            revision: "main".into(),
            path: "C:/work/billing".into(),
            active: true,
        }
    }

    fn key(id: &str, scope: &str) -> secrets::Description {
        secrets::Description {
            id: id.to_owned(),
            scope: Some(scope.to_owned()),
            env: None,
            description: None,
            kind: Some(secrets::SSH_KEY.to_owned()),
        }
    }

    #[test]
    fn a_pinned_server_is_reached_with_its_key_where_both_scopes_cover_the_place() {
        let (dir, root) = workspace("access");
        let state = dir.0.join("state");
        fs::write(
            root.join("organizations/acme.toml"),
            "type = \"organization\"\nschema = 1\nid = \"acme\"\n",
        )
        .expect("org");
        fs::write(
            root.join("organizations/billing.toml"),
            "type = \"project\"\nschema = 1\nid = \"billing\"\nremote = \"https://example.com/b.git\"\norganization = \"acme\"\n",
        )
        .expect("project");
        fs::write(
            root.join("organizations/other.toml"),
            "type = \"project\"\nschema = 1\nid = \"other\"\nremote = \"https://example.com/o.git\"\norganization = \"acme\"\n",
        )
        .expect("other");
        let text = fs::read_to_string(root.join("servers/stalwart.toml")).expect("server");
        fs::write(
            root.join("servers/stalwart.toml"),
            format!("{text}scope = \"organization:acme\"\n"),
        )
        .expect("scope");
        space::check(&root).expect("check");
        let place = billing();
        let refused = access(&root, &state, &NoStore, Some(&place), "stalwart").unwrap_err();
        assert!(refused.contains("igris server pin stalwart"), "{refused}");
        pin(&root, "stalwart", KEY, "m").expect("pin");
        let outside = access(&root, &state, &NoStore, None, "stalwart").unwrap_err();
        assert!(outside.contains("organization:acme"), "{outside}");
        let missing = access(&root, &state, &NoStore, Some(&place), "stalwart").unwrap_err();
        assert!(missing.contains("igris secret set mail.ssh"), "{missing}");
        let private = crate::domain::ssh::testing::container("none", 1);
        secrets::set(
            &root,
            &state,
            &NoStore,
            &key("mail.ssh", "project:billing"),
            &private,
            "m",
        )
        .expect("key");
        let reached = access(&root, &state, &NoStore, Some(&place), "stalwart").expect("access");
        assert_eq!(reached.key, private);
        assert_eq!(reached.host_key, KEY);
        assert_eq!(reached.server.user, "igris-audit");
        assert!(!format!("{reached:?}").contains("OPENSSH"), "never printed");
        let elsewhere = crate::domain::registry::Project {
            id: "other".into(),
            ..billing()
        };
        let narrow = access(&root, &state, &NoStore, Some(&elsewhere), "stalwart").unwrap_err();
        assert!(
            narrow.contains("secret `mail.ssh` has scope project:billing"),
            "{narrow}"
        );
        let described = root.join("organizations/secrets/mail.ssh.toml");
        let text = fs::read_to_string(&described).expect("description");
        fs::write(
            &described,
            text.replace("project:billing", "organization:acme"),
        )
        .expect("widen");
        let widened = access(&root, &state, &NoStore, Some(&place), "stalwart").unwrap_err();
        assert!(
            widened.contains("igris secret set mail.ssh"),
            "agreed again: {widened}"
        );
    }

    #[test]
    fn a_server_s_key_must_be_an_ssh_key_secret() {
        let (dir, root) = workspace("value");
        let state = dir.0.join("state");
        pin(&root, "stalwart", KEY, "m").expect("pin");
        let plain = secrets::Description {
            env: Some("MAIL_TOKEN".to_owned()),
            kind: None,
            ..key("mail.ssh", "all")
        };
        secrets::set(&root, &state, &NoStore, &plain, "s3cr3t-value", "m").expect("value");
        let error = access(&root, &state, &NoStore, None, "stalwart").unwrap_err();
        assert!(error.contains("not an ssh-key"), "{error}");
    }

    #[test]
    fn a_kit_reaches_only_the_servers_its_origin_and_its_place_allow() {
        use secrets::KitOrigin;
        let (_dir, root) = workspace("kit");
        fs::write(
            root.join("organizations/acme.toml"),
            "type = \"organization\"\nschema = 1\nid = \"acme\"\n",
        )
        .expect("org");
        fs::write(
            root.join("organizations/billing.toml"),
            "type = \"project\"\nschema = 1\nid = \"billing\"\nremote = \"https://example.com/b.git\"\norganization = \"acme\"\n",
        )
        .expect("project");
        let text = fs::read_to_string(root.join("servers/a.toml")).expect("zeta");
        fs::write(
            root.join("servers/a.toml"),
            format!("{text}scope = \"organization:acme\"\n"),
        )
        .expect("scope");
        space::check(&root).expect("check");
        let place = billing();
        let both = ["stalwart".to_owned(), "zeta".to_owned()];
        for_kit(&root, Some(&place), &both, KitOrigin::Own).expect("own kit");
        for_kit(
            &root,
            Some(&place),
            &both[1..],
            KitOrigin::Organization("acme"),
        )
        .expect("acme's kit reaches acme's server");
        for (wanted, origin, expected) in [
            (
                &both[..1],
                KitOrigin::Organization("acme"),
                "shared by acme",
            ),
            (&both[..1], KitOrigin::Elsewhere, "from another workspace"),
            (
                &both[1..],
                KitOrigin::Organization("other"),
                "shared by other",
            ),
        ] {
            let error = for_kit(&root, Some(&place), wanted, origin).unwrap_err();
            assert!(error.contains(expected), "{expected}: {error}");
        }
        for_kit(&root, Some(&place), &both[1..], KitOrigin::Elsewhere)
            .expect("a scoped server, from another workspace");
        let outside = for_kit(&root, None, &both[1..], KitOrigin::Own).unwrap_err();
        assert!(outside.contains("organization:acme"), "{outside}");
        let unknown = for_kit(&root, None, &["nowhere".to_owned()], KitOrigin::Own).unwrap_err();
        assert!(unknown.contains("nowhere"), "{unknown}");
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
