//! This node and its peers in the registry: pairing, grants, and their
//! removal. Every change keeps the registry's comments and layout.

use crate::adapters::registry_file;
use crate::domain::peer::{Capability, Peer};
use std::path::Path;
use toml_edit::{Array, ArrayOfTables, DocumentMut, Item, Table, value};

/// Sets this node's id and, when given, its peer listener address.
pub fn set_node(registry_path: &Path, id: &str, listen: Option<&str>) -> Result<(), String> {
    registry_file::update(registry_path, |document| {
        let node = document
            .entry("node")
            .or_insert_with(|| Item::Table(Table::new()))
            .as_table_mut()
            .ok_or("`node` in the registry is not a table")?;
        node["id"] = value(id);
        if let Some(listen) = listen {
            node["listen"] = value(listen);
        }
        Ok(())
    })
}

/// Records `peer` without grants, or updates the address of a peer already
/// known with the same fingerprint. A different certificate under the same
/// id is refused unless `replace`: after the other node rotated its key,
/// the person pairing again says so, and its grants are kept.
pub fn add_peer(registry_path: &Path, peer: &Peer, replace: bool) -> Result<(), String> {
    registry_file::update(registry_path, |document| {
        let peers = peers(document)?;
        if let Some(existing) = peers
            .iter_mut()
            .find(|table| table.get("id").and_then(Item::as_str) == Some(peer.id.as_str()))
        {
            if existing.get("fingerprint").and_then(Item::as_str) != Some(peer.fingerprint.as_str())
            {
                if !replace {
                    return Err(format!(
                        "peer {} is already paired with another certificate; if it rotated its key, pair again with --replace after comparing the verification code",
                        peer.id
                    ));
                }
                existing["fingerprint"] = value(&peer.fingerprint);
            }
            existing["address"] = value(&peer.address);
            return Ok(());
        }
        let mut table = Table::new();
        table["id"] = value(&peer.id);
        table["address"] = value(&peer.address);
        table["fingerprint"] = value(&peer.fingerprint);
        peers.push(table);
        Ok(())
    })
}

/// What `grant` adds to a peer's grant for one organization.
pub struct GrantChange<'a> {
    pub organization: &'a str,
    pub capabilities: &'a [Capability],
    /// When given, replaces when the grant ends.
    pub expires: Option<&'a str>,
    /// When given, replaces the projects the grant is narrowed to.
    pub projects: &'a [String],
    /// When given, replaces the shares a `shares` grant is narrowed to.
    pub shares: &'a [String],
    /// A grant for one task or observed session of the peer: kept apart
    /// from the node's grant for the same organization.
    pub session: Option<&'a str>,
}

/// Adds `change.capabilities` to a peer's grant for the organization. An
/// active grant keeps its end and projects unless the change gives new
/// ones; a grant expired at `now` is replaced whole. Returns when the
/// grant now ends, if it does.
pub fn grant(
    registry_path: &Path,
    peer_id: &str,
    change: &GrantChange<'_>,
    now: &str,
) -> Result<Option<String>, String> {
    let GrantChange {
        organization,
        capabilities,
        expires,
        projects,
        shares,
        session,
    } = *change;
    if let Some(session) = session
        && !crate::domain::task::is_task_id(session)
    {
        return Err(format!("`{session}` is not a task or session id"));
    }
    let mut ends = expires.map(str::to_owned);
    registry_file::update(registry_path, |document| {
        let peer = peer_table(document, peer_id)?;
        let grants = grants(peer)?;
        if let Some(grant) = grants.iter_mut().find(|grant| {
            grant.get("organization").and_then(Item::as_str) == Some(organization)
                && grant.get("session").and_then(Item::as_str) == session
        }) {
            let previous = grant
                .get("expires")
                .and_then(Item::as_str)
                .map(str::to_owned);
            let expired = previous.as_deref().is_some_and(|previous| previous <= now);
            let mut current = if expired {
                grant.remove("expires");
                grant.remove("projects");
                grant.remove("shares");
                Vec::new()
            } else {
                capabilities_of(grant)
            };
            current.extend_from_slice(capabilities);
            grant["capabilities"] = capability_array(current);
            match expires {
                Some(expires) => grant["expires"] = value(expires),
                None if !expired => ends = previous,
                None => {}
            }
            if !projects.is_empty() {
                grant["projects"] = project_array(projects);
            }
            if !shares.is_empty() {
                grant["shares"] = project_array(shares);
            }
            return Ok(());
        }
        let mut grant = Table::new();
        grant["organization"] = value(organization);
        grant["capabilities"] = capability_array(capabilities.to_vec());
        if let Some(expires) = expires {
            grant["expires"] = value(expires);
        }
        if !projects.is_empty() {
            grant["projects"] = project_array(projects);
        }
        if !shares.is_empty() {
            grant["shares"] = project_array(shares);
        }
        if let Some(session) = session {
            grant["session"] = value(session);
        }
        grants.push(grant);
        Ok(())
    })?;
    Ok(ends)
}

/// Lets (with `on`) or stops a peer starting tasks for a context of
/// `organization` with no project (spec 0027 C3): the `context` field of
/// its node grant for that organization, which must give `tasks`.
pub fn set_context(
    registry_path: &Path,
    peer_id: &str,
    organization: &str,
    on: bool,
) -> Result<(), String> {
    registry_file::update(registry_path, |document| {
        let peer = peer_table(document, peer_id)?;
        let grants = grants(peer)?;
        let grant = grants
            .iter_mut()
            .find(|grant| {
                grant.get("organization").and_then(Item::as_str) == Some(organization)
                    && grant.get("session").is_none()
            })
            .ok_or_else(|| format!("{peer_id} has no grant for {organization}"))?;
        if on && !capabilities_of(grant).contains(&Capability::Tasks) {
            return Err(format!(
                "{peer_id} may not start tasks for {organization}: grant `tasks` first"
            ));
        }
        if on {
            grant["context"] = value(true);
        } else {
            grant.remove("context");
        }
        Ok(())
    })
}

/// Takes capabilities back: all of them for every organization when
/// `organization` is `None`, all of one organization's when `capabilities`
/// is empty.
pub fn revoke(
    registry_path: &Path,
    peer_id: &str,
    organization: Option<&str>,
    capabilities: &[Capability],
) -> Result<(), String> {
    registry_file::update(registry_path, |document| {
        let peer = peer_table(document, peer_id)?;
        let grants = grants(peer)?;
        let mut kept = ArrayOfTables::new();
        for mut grant in grants.iter().cloned() {
            let matches = organization.is_none_or(|organization| {
                grant.get("organization").and_then(Item::as_str) == Some(organization)
            });
            if matches {
                if capabilities.is_empty() {
                    continue;
                }
                let remaining: Vec<Capability> = capabilities_of(&grant)
                    .into_iter()
                    .filter(|capability| !capabilities.contains(capability))
                    .collect();
                if remaining.is_empty() {
                    continue;
                }
                grant["capabilities"] = capability_array(remaining);
            }
            kept.push(grant);
        }
        *grants = kept;
        Ok(())
    })
}

/// Removes the grants a peer holds for one of its sessions, once that
/// session ended; how many were removed. Node grants stay.
pub fn end_session(registry_path: &Path, peer_id: &str, session: &str) -> Result<usize, String> {
    let mut removed = 0;
    registry_file::update(registry_path, |document| {
        let grants = grants(peer_table(document, peer_id)?)?;
        let mut kept = ArrayOfTables::new();
        for grant in grants.iter() {
            if grant.get("session").and_then(Item::as_str) == Some(session) {
                removed += 1;
            } else {
                kept.push(grant.clone());
            }
        }
        *grants = kept;
        Ok(())
    })?;
    Ok(removed)
}

/// Forgets a peer and its grants.
pub fn unpair(registry_path: &Path, peer_id: &str) -> Result<(), String> {
    registry_file::update(registry_path, |document| {
        let peers = peers(document)?;
        let before = peers.len();
        peers.retain(|table| table.get("id").and_then(Item::as_str) != Some(peer_id));
        if peers.len() == before {
            return Err(format!("no peer `{peer_id}` in the registry"));
        }
        Ok(())
    })
}

fn peers(document: &mut DocumentMut) -> Result<&mut ArrayOfTables, String> {
    document
        .entry("peers")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| "`peers` in the registry is not an array of tables".to_owned())
}

fn peer_table<'a>(document: &'a mut DocumentMut, peer_id: &str) -> Result<&'a mut Table, String> {
    peers(document)?
        .iter_mut()
        .find(|table| table.get("id").and_then(Item::as_str) == Some(peer_id))
        .ok_or_else(|| format!("no peer `{peer_id}` in the registry; pair it first"))
}

fn grants(peer: &mut Table) -> Result<&mut ArrayOfTables, String> {
    peer.entry("grants")
        .or_insert_with(|| Item::ArrayOfTables(ArrayOfTables::new()))
        .as_array_of_tables_mut()
        .ok_or_else(|| "`grants` of a peer is not an array of tables".to_owned())
}

fn capabilities_of(grant: &Table) -> Vec<Capability> {
    grant
        .get("capabilities")
        .and_then(Item::as_array)
        .map(|array| {
            array
                .iter()
                .filter_map(|item| item.as_str())
                .filter_map(|name| Capability::parse(name).ok())
                .collect()
        })
        .unwrap_or_default()
}

fn project_array(projects: &[String]) -> Item {
    let mut sorted = projects.to_vec();
    sorted.sort();
    sorted.dedup();
    let mut array = Array::new();
    for project in sorted {
        array.push(project);
    }
    value(array)
}

fn capability_array(mut capabilities: Vec<Capability>) -> Item {
    capabilities.sort();
    capabilities.dedup();
    let mut array = Array::new();
    for capability in capabilities {
        array.push(capability.name());
    }
    value(array)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::application::registry;
    use std::fs;

    struct Fixture(std::path::PathBuf);

    impl Fixture {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("igris-node-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).expect("dir");
            fs::write(
                dir.join("registry.toml"),
                "# my registry\nschema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n",
            )
            .expect("registry");
            Fixture(dir)
        }

        fn path(&self) -> std::path::PathBuf {
            self.0.join("registry.toml")
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn cloud() -> Peer {
        Peer {
            id: "cloud-1".to_owned(),
            address: "100.64.0.9:7843".to_owned(),
            fingerprint: format!("sha256:{}", "ab".repeat(32)),
            grants: Vec::new(),
        }
    }

    #[test]
    fn pairing_and_grants_edit_the_registry_keeping_comments() {
        let fixture = Fixture::new("grants");
        set_node(&fixture.path(), "laptop", Some("127.0.0.1:7843")).expect("node");
        add_peer(&fixture.path(), &cloud(), false).expect("pair");
        grant(
            &fixture.path(),
            "cloud-1",
            &GrantChange {
                organization: "Gurren",
                capabilities: &[Capability::Tasks, Capability::Context],
                expires: None,
                projects: &[],
                shares: &[],
                session: None,
            },
            "2026-01-01T00:00:00Z",
        )
        .expect("grant");
        grant(
            &fixture.path(),
            "cloud-1",
            &GrantChange {
                organization: "Gurren",
                capabilities: &[Capability::Control],
                expires: None,
                projects: &[],
                shares: &[],
                session: None,
            },
            "2026-01-01T00:00:00Z",
        )
        .expect("grant");
        let text = fs::read_to_string(fixture.path()).expect("read");
        assert!(text.starts_with("# my registry\n"), "{text}");
        let loaded = registry::load(&fixture.path()).expect("valid");
        assert_eq!(
            loaded.node.as_ref().map(|node| node.id.as_str()),
            Some("laptop")
        );
        let peer = loaded.peer("cloud-1").expect("peer");
        assert!(peer.allows("Gurren", "app", Capability::Control, "2026-01-01T00:00:00Z"));
        assert!(peer.allows("Gurren", "app", Capability::Context, "2026-01-01T00:00:00Z"));
        assert!(!peer.allows(
            "Gurren",
            "app",
            Capability::Workspace,
            "2026-01-01T00:00:00Z"
        ));
        assert!(!peer.allows("OBAAS", "app", Capability::Tasks, "2026-01-01T00:00:00Z"));
    }

    #[test]
    fn context_tasks_are_granted_apart_on_a_tasks_grant() {
        let fixture = Fixture::new("context-grant");
        add_peer(&fixture.path(), &cloud(), false).expect("pair");
        let now = "2026-01-01T00:00:00Z";
        let give = |capabilities: &[Capability]| {
            grant(
                &fixture.path(),
                "cloud-1",
                &GrantChange {
                    organization: "acme",
                    capabilities,
                    expires: None,
                    projects: &[],
                    shares: &[],
                    session: None,
                },
                now,
            )
            .expect("grant");
        };
        give(&[Capability::Context]);
        let refused = set_context(&fixture.path(), "cloud-1", "acme", true).expect_err("no tasks");
        assert!(refused.contains("tasks"), "{refused}");
        assert!(
            set_context(&fixture.path(), "cloud-1", "other", true).is_err(),
            "no grant"
        );
        give(&[Capability::Tasks]);
        let peer = |path: &Path| {
            registry::load(path)
                .expect("valid")
                .peer("cloud-1")
                .cloned()
                .expect("peer")
        };
        assert!(
            !peer(&fixture.path()).allows_context("acme", now),
            "off by default"
        );
        set_context(&fixture.path(), "cloud-1", "acme", true).expect("on");
        assert!(peer(&fixture.path()).allows_context("acme", now));
        assert!(!peer(&fixture.path()).allows_context("other", now));
        set_context(&fixture.path(), "cloud-1", "acme", false).expect("off");
        assert!(!peer(&fixture.path()).allows_context("acme", now));
        assert!(
            peer(&fixture.path()).allows("acme", "app", Capability::Tasks, now),
            "the tasks grant stays"
        );
        grant(
            &fixture.path(),
            "cloud-1",
            &GrantChange {
                organization: "solo",
                capabilities: &[Capability::Tasks],
                expires: None,
                projects: &[],
                shares: &[],
                session: Some("t-1"),
            },
            now,
        )
        .expect("session grant");
        assert!(
            set_context(&fixture.path(), "cloud-1", "solo", true).is_err(),
            "a session grant never carries context tasks"
        );
    }

    #[test]
    fn a_session_grant_stands_apart_and_ends_with_its_session() {
        let fixture = Fixture::new("session-grant");
        add_peer(&fixture.path(), &cloud(), false).expect("pair");
        let change = |capabilities, session| GrantChange {
            organization: "Gurren",
            capabilities,
            expires: None,
            projects: &[],
            shares: &[],
            session,
        };
        let now = "2026-01-01T00:00:00Z";
        let task = "t-20261224-100000-hermes-3f2a";
        grant(
            &fixture.path(),
            "cloud-1",
            &change(&[Capability::Context], None),
            now,
        )
        .expect("node grant");
        grant(
            &fixture.path(),
            "cloud-1",
            &change(&[Capability::Workspace], Some(task)),
            now,
        )
        .expect("session grant");
        let peer = registry::load(&fixture.path())
            .expect("valid")
            .peer("cloud-1")
            .cloned()
            .expect("peer");
        assert!(
            !peer
                .for_session(None)
                .allows("Gurren", "app", Capability::Workspace, now)
        );
        assert!(
            peer.for_session(Some(task))
                .allows("Gurren", "app", Capability::Workspace, now)
        );
        assert!(
            peer.for_session(None)
                .allows("Gurren", "app", Capability::Context, now)
        );

        assert_eq!(
            end_session(&fixture.path(), "cloud-1", "t-other").expect("end"),
            0
        );
        assert_eq!(
            end_session(&fixture.path(), "cloud-1", task).expect("end"),
            1
        );
        let peer = registry::load(&fixture.path())
            .expect("valid")
            .peer("cloud-1")
            .cloned()
            .expect("peer");
        assert!(
            !peer
                .for_session(Some(task))
                .allows("Gurren", "app", Capability::Workspace, now)
        );
        assert!(
            peer.for_session(Some(task))
                .allows("Gurren", "app", Capability::Context, now),
            "the node grant stays"
        );
        assert!(
            grant(
                &fixture.path(),
                "cloud-1",
                &change(&[Capability::Workspace], Some("../x")),
                now
            )
            .is_err(),
            "a session that is not a task id"
        );
    }

    #[test]
    fn revoking_takes_back_capabilities_then_organizations() {
        let fixture = Fixture::new("revoke");
        add_peer(&fixture.path(), &cloud(), false).expect("pair");
        grant(
            &fixture.path(),
            "cloud-1",
            &GrantChange {
                organization: "Gurren",
                capabilities: &Capability::ALL,
                expires: None,
                projects: &[],
                shares: &[],
                session: None,
            },
            "2026-01-01T00:00:00Z",
        )
        .expect("grant");
        grant(
            &fixture.path(),
            "cloud-1",
            &GrantChange {
                organization: "OBAAS",
                capabilities: &[Capability::Context],
                expires: None,
                projects: &[],
                shares: &[],
                session: None,
            },
            "2026-01-01T00:00:00Z",
        )
        .expect("grant");
        revoke(
            &fixture.path(),
            "cloud-1",
            Some("Gurren"),
            &[Capability::Control],
        )
        .expect("revoke");
        let peer = registry::load(&fixture.path())
            .expect("valid")
            .peer("cloud-1")
            .cloned()
            .expect("peer");
        assert!(!peer.allows("Gurren", "app", Capability::Control, "2026-01-01T00:00:00Z"));
        assert!(peer.allows("Gurren", "app", Capability::Tasks, "2026-01-01T00:00:00Z"));
        revoke(&fixture.path(), "cloud-1", None, &[]).expect("revoke all");
        let peer = registry::load(&fixture.path())
            .expect("valid")
            .peer("cloud-1")
            .cloned()
            .expect("peer");
        assert!(peer.grants.is_empty());
    }

    #[test]
    fn a_different_certificate_under_a_known_id_is_refused() {
        let fixture = Fixture::new("conflict");
        add_peer(&fixture.path(), &cloud(), false).expect("pair");
        let mut moved = cloud();
        moved.address = "10.0.0.2:7843".to_owned();
        add_peer(&fixture.path(), &moved, false).expect("same certificate, new address");
        assert_eq!(
            registry::load(&fixture.path()).expect("valid").peers[0].address,
            "10.0.0.2:7843"
        );
        let mut other = cloud();
        other.fingerprint = format!("sha256:{}", "cd".repeat(32));
        assert!(add_peer(&fixture.path(), &other, false).is_err());
        unpair(&fixture.path(), "cloud-1").expect("unpair");
        assert!(
            registry::load(&fixture.path())
                .expect("valid")
                .peers
                .is_empty()
        );
        assert!(unpair(&fixture.path(), "cloud-1").is_err());
    }

    #[test]
    fn a_rotated_peer_is_replaced_keeping_its_grants() {
        let fixture = Fixture::new("rotated");
        add_peer(&fixture.path(), &cloud(), false).expect("pair");
        grant(
            &fixture.path(),
            "cloud-1",
            &GrantChange {
                organization: "Gurren",
                capabilities: &[Capability::Tasks],
                expires: Some("2027-01-01T00:00:00Z"),
                projects: &[],
                shares: &[],
                session: None,
            },
            "2026-01-01T00:00:00Z",
        )
        .expect("grant");
        let mut rotated = cloud();
        rotated.fingerprint = format!("sha256:{}", "cd".repeat(32));
        add_peer(&fixture.path(), &rotated, true).expect("replace");
        let loaded = registry::load(&fixture.path()).expect("valid");
        let peer = loaded.peer("cloud-1").expect("peer");
        assert_eq!(peer.fingerprint, rotated.fingerprint);
        assert_eq!(
            peer.grants[0].expires.as_deref(),
            Some("2027-01-01T00:00:00Z")
        );
        assert!(peer.allows("Gurren", "app", Capability::Tasks, "2026-12-31T00:00:00Z"));
        assert!(!peer.allows("Gurren", "app", Capability::Tasks, "2027-01-02T00:00:00Z"));
    }

    #[test]
    fn granting_again_after_expiry_starts_a_fresh_grant() {
        let fixture = Fixture::new("regrant");
        add_peer(&fixture.path(), &cloud(), false).expect("pair");
        let first = grant(
            &fixture.path(),
            "cloud-1",
            &GrantChange {
                organization: "Gurren",
                capabilities: &[Capability::Tasks],
                expires: Some("2026-06-01T00:00:00Z"),
                projects: &[],
                shares: &[],
                session: None,
            },
            "2026-01-01T00:00:00Z",
        );
        assert_eq!(first, Ok(Some("2026-06-01T00:00:00Z".to_owned())));
        let widened = grant(
            &fixture.path(),
            "cloud-1",
            &GrantChange {
                organization: "Gurren",
                capabilities: &[Capability::Control],
                expires: None,
                projects: &[],
                shares: &[],
                session: None,
            },
            "2026-02-01T00:00:00Z",
        );
        assert_eq!(
            widened,
            Ok(Some("2026-06-01T00:00:00Z".to_owned())),
            "an active grant keeps its end"
        );
        let fresh = grant(
            &fixture.path(),
            "cloud-1",
            &GrantChange {
                organization: "Gurren",
                capabilities: &[Capability::Context],
                expires: None,
                projects: &[],
                shares: &[],
                session: None,
            },
            "2026-07-01T00:00:00Z",
        );
        assert_eq!(fresh, Ok(None));
        let peer = registry::load(&fixture.path())
            .expect("valid")
            .peer("cloud-1")
            .cloned()
            .expect("peer");
        assert!(peer.allows("Gurren", "app", Capability::Context, "2030-01-01T00:00:00Z"));
        assert!(
            !peer.allows("Gurren", "app", Capability::Tasks, "2026-07-01T00:00:00Z"),
            "expired capabilities are not revived"
        );
    }

    #[test]
    fn a_grant_can_be_narrowed_to_projects() {
        let fixture = Fixture::new("projects");
        add_peer(&fixture.path(), &cloud(), false).expect("pair");
        let narrowed = ["igris".to_owned()];
        grant(
            &fixture.path(),
            "cloud-1",
            &GrantChange {
                organization: "Gurren",
                capabilities: &[Capability::Workspace],
                expires: None,
                projects: &narrowed,
                shares: &[],
                session: None,
            },
            "2026-01-01T00:00:00Z",
        )
        .expect("grant");
        let peer = registry::load(&fixture.path())
            .expect("valid")
            .peer("cloud-1")
            .cloned()
            .expect("peer");
        assert_eq!(peer.grants[0].projects, ["igris"]);
        assert!(peer.allows(
            "Gurren",
            "igris",
            Capability::Workspace,
            "2026-01-02T00:00:00Z"
        ));
        assert!(!peer.allows(
            "Gurren",
            "other",
            Capability::Workspace,
            "2026-01-02T00:00:00Z"
        ));
    }

    #[test]
    fn an_edit_that_breaks_the_registry_is_not_written() {
        let fixture = Fixture::new("invalid");
        let mut bad = cloud();
        bad.fingerprint = "md5:nope".to_owned();
        assert!(add_peer(&fixture.path(), &bad, false).is_err());
        assert!(
            registry::load(&fixture.path())
                .expect("unchanged")
                .peers
                .is_empty()
        );
    }
}
