//! Organization sharing on the peer API (spec 0008 §9, W7). A node that
//! serves an organization (`igris org init`) accepts join requests from
//! nodes it does not know yet, on this endpoint only: with a valid
//! invitation the node is admitted and granted the invitation's shares;
//! without one the request waits for an admin. A peer with a `shares`
//! grant reads the shares of its project, nothing else.

use super::{Caller, PeerState, error};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use igris::adapters::clock;
use igris::application::{org, registry};
use igris::domain::peer::Peer;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

pub(super) fn routes() -> Router<PeerState> {
    Router::new()
        .route("/peer/v1/join", post(join))
        .route("/peer/v1/shares", get(shares))
}

#[derive(Deserialize)]
struct Join {
    node: String,
    #[serde(default)]
    address: String,
    person: String,
    project: String,
    #[serde(default)]
    invitation: Option<String>,
}

async fn join(
    State(state): State<PeerState>,
    Extension(Caller(fingerprint)): Extension<Caller>,
    body: Result<Json<Join>, axum::extract::rejection::JsonRejection>,
) -> Response {
    let Ok(Json(body)) = body else {
        return error(
            StatusCode::BAD_REQUEST,
            "a join request is JSON: node, person, project, and an optional invitation",
        );
    };
    let answer = tokio::task::spawn_blocking(move || {
        let dir = org_state(&state);
        let organization = org::serving(&dir)
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "this node serves no organization"))?;
        let now = clock::now();
        let request = org::JoinRequest {
            node: body.node,
            fingerprint,
            address: body.address,
            person: body.person,
            project: body.project,
            organization: organization.clone(),
            time: now.clone(),
        };
        let invitation = match &body.invitation {
            Some(token) => org::redeem(&dir, token, &request.project, &now)
                .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?,
            None => None,
        };
        match invitation {
            Some(invitation) if invitation.organization == organization => {
                org::admit(
                    &state.registry_path,
                    &request,
                    &invitation.shares,
                    invitation.grant_expires.as_deref(),
                    &now,
                )
                .map_err(|message| error(StatusCode::CONFLICT, &message))?;
                Ok::<_, Response>(
                    Json(json!({
                        "status": "joined",
                        "organization": organization,
                        "project": request.project,
                        "shares": invitation.shares,
                    }))
                    .into_response(),
                )
            }
            _ => {
                let invited = body.invitation.is_some();
                org::record_request(&dir, request)
                    .map_err(|message| error(StatusCode::BAD_REQUEST, &message))?;
                Ok((
                    StatusCode::ACCEPTED,
                    Json(json!({
                        "status": "waiting",
                        "organization": organization,
                        "note": if invited {
                            "the invitation is not valid for this project, spent, or expired; an admin can still approve the request"
                        } else {
                            "an admin of the organization approves the request"
                        },
                    })),
                )
                    .into_response())
            }
        }
    })
    .await;
    answer
        .unwrap_or_else(|_| Err(error(StatusCode::INTERNAL_SERVER_ERROR, "join failed")))
        .unwrap_or_else(|response| response)
}

async fn shares(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let answer = tokio::task::spawn_blocking(move || {
        let organization = org::serving(&org_state(&state))
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "this node serves no organization"))?;
        let project = params
            .get("project")
            .ok_or_else(|| error(StatusCode::BAD_REQUEST, "shares needs ?project=ID"))?;
        let granted = peer
            .shares(&organization, project, &clock::now())
            .ok_or_else(|| {
                error(
                    StatusCode::FORBIDDEN,
                    &format!("no shares of {organization} are granted to this node for {project}"),
                )
            })?;
        let root = registry::load(&state.registry_path)
            .ok()
            .and_then(|registry| registry.workspace)
            .map(|workspace| PathBuf::from(workspace.path))
            .ok_or_else(|| {
                error(
                    StatusCode::SERVICE_UNAVAILABLE,
                    "the organization workspace is not attached",
                )
            })?;
        let served = org::serve(&root, project, &granted)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?;
        // The contributor drops its cache when the grant ends.
        let until = peer.shares_until(&organization, project, &clock::now());
        Ok::<_, Response>(
            Json(json!({ "organization": organization, "project": project, "shares": served, "until": until }))
                .into_response(),
        )
    })
    .await;
    answer
        .unwrap_or_else(|_| Err(error(StatusCode::INTERNAL_SERVER_ERROR, "shares failed")))
        .unwrap_or_else(|response| response)
}

/// How long a contributor waits for its organization's node.
const SHARES_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(3);

/// The organization context of `checkout`, for a contributor's package:
/// `None` when its `.igris/` names no organization node, or one the person
/// has not accepted (never contacted then). The node answers with the
/// shares granted to this machine; those that allow it are cached beside
/// the registry, never in a workspace, and used when the node is offline;
/// a refusal drops the cache at once.
pub fn organization_shares(
    registry_path: &std::path::Path,
    checkout: &std::path::Path,
) -> Option<igris::domain::context::OrganizationShares> {
    use igris::application::project_files;
    use igris::domain::context::OrganizationShares;
    let found = project_files::read(checkout).ok().flatten()?;
    let node = found.node?;
    if !project_files::may_contact(&project_files::nodes_path(registry_path), &node) {
        return None;
    }
    let organization = found
        .organization
        .clone()
        .unwrap_or_else(|| node.id.clone());
    let unavailable = |note: String| {
        Some(OrganizationShares {
            organization: organization.clone(),
            note: Some(note),
            items: Vec::new(),
        })
    };
    let pinned = project_files::pinned(&project_files::nodes_path(registry_path), &node);
    let Some(fingerprint) = node.fingerprint.clone().or(pinned) else {
        return unavailable(format!(
            "node `{}` has no pinned fingerprint yet: join with `igris org join`",
            node.id
        ));
    };
    let identity =
        match super::Identity::dir(registry_path).and_then(|dir| super::Identity::load(&dir)) {
            Ok(identity) => identity,
            Err(_) => {
                return unavailable(
                    "this machine has no node identity: run `igris node init`".to_owned(),
                );
            }
        };
    let cache = registry_path
        .parent()
        .unwrap_or_else(|| std::path::Path::new("."))
        .join("cache/organizations")
        .join(&organization)
        .join(format!("{}.json", found.id));
    if !igris::domain::peer::is_plain_name(&organization) {
        return None;
    }
    let peer = Peer {
        id: node.id.clone(),
        address: node.address.clone(),
        fingerprint,
        grants: Vec::new(),
    };
    let path = format!("/peer/v1/shares?project={}", found.id);
    let items = |shares: &[org::Served]| -> Vec<igris::domain::context::Instruction> {
        let mut items = Vec::new();
        for share in shares {
            let label = format!("{organization} share {}", share.id);
            for item in share.rules.iter().chain(&share.documents) {
                items.push(igris::domain::context::Instruction {
                    path: item.path.clone(),
                    label: label.clone(),
                    text: item.text.clone(),
                });
            }
            for item in &share.policies {
                items.push(igris::domain::context::Instruction {
                    path: item.path.clone(),
                    label: format!(
                        "{label}, policy (shown; Igris does not enforce shared policies yet)"
                    ),
                    text: item.text.clone(),
                });
            }
        }
        items
    };
    match super::request_within(&identity, &peer, "GET", &path, SHARES_TIMEOUT) {
        Ok((200, body)) => {
            let answer: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let shares: Vec<org::Served> =
                serde_json::from_value(answer["shares"].clone()).unwrap_or_default();
            let cacheable: Vec<&org::Served> = shares.iter().filter(|share| share.cache).collect();
            if cacheable.is_empty() {
                let _ = std::fs::remove_file(&cache);
            } else if let Some(dir) = cache.parent()
                && std::fs::create_dir_all(dir).is_ok()
            {
                let saved =
                    json!({ "time": clock::now(), "until": answer["until"], "shares": cacheable });
                let _ = std::fs::write(&cache, saved.to_string());
            }
            let items = items(&shares);
            if items.is_empty() {
                return unavailable("no share of the organization covers this project".to_owned());
            }
            Some(OrganizationShares {
                organization: organization.clone(),
                note: None,
                items,
            })
        }
        Ok((403 | 404, _)) => {
            let _ = std::fs::remove_file(&cache);
            unavailable(format!(
                "its node has not granted this machine shares for `{}`; ask an admin or join with an invitation (`igris org join`)",
                found.id
            ))
        }
        Ok((status, _)) => cached(
            &cache,
            &organization,
            &format!("the node answered {status}"),
            &items,
        ),
        Err(_) => cached(
            &cache,
            &organization,
            "the node did not answer in time",
            &items,
        ),
    }
}

/// The cached shares, when the node allowed caching them.
fn cached(
    cache: &std::path::Path,
    organization: &str,
    why: &str,
    items: &dyn Fn(&[org::Served]) -> Vec<igris::domain::context::Instruction>,
) -> Option<igris::domain::context::OrganizationShares> {
    let saved: Option<serde_json::Value> = std::fs::read_to_string(cache)
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    // A cache never outlives the grant it came with.
    let ended = saved
        .as_ref()
        .and_then(|saved| saved["until"].as_str())
        .is_some_and(|until| until <= clock::now().as_str());
    if ended {
        let _ = std::fs::remove_file(cache);
    }
    let (time, shares) = match saved.filter(|_| !ended) {
        Some(saved) => (
            saved["time"].as_str().unwrap_or("?").to_owned(),
            serde_json::from_value::<Vec<org::Served>>(saved["shares"].clone()).unwrap_or_default(),
        ),
        None => (String::new(), Vec::new()),
    };
    let items = items(&shares);
    Some(igris::domain::context::OrganizationShares {
        organization: organization.to_owned(),
        note: Some(if items.is_empty() {
            format!("{why}; nothing cached")
        } else {
            format!("{why}; from this machine's cache of {time}")
        }),
        items,
    })
}

pub(super) fn org_state(state: &PeerState) -> PathBuf {
    org::state_dir(&state.registry_path)
}

#[cfg(test)]
mod tests {
    use super::super::testing::serve_state;
    use super::super::{Identity, PeerState, request};
    use igris::application::{node, org, space};
    use igris::domain::peer::Peer;
    use igris::domain::space::WorkspaceKind;
    use serde_json::Value;
    use std::fs;
    use std::path::{Path, PathBuf};

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn put(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().expect("parent")).expect("dir");
        fs::write(path, text).expect("write");
    }

    /// An organization node serving `acme`, with shares `engineering` (for
    /// `billing`) and `ops` (for `infra`), and an invitation `tok` for
    /// `billing`.
    fn organization(name: &str, open: bool) -> (Scratch, Identity, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("igris-org-peer-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let identity = Identity::create(&dir.join("node"), "acme-hq").expect("identity");
        let root = dir.join("acme");
        space::init(&root, WorkspaceKind::Organization, "Acme").expect("init");
        put(
            &root.join("shares/engineering.toml"),
            "type = \"share\"\nschema = 1\nid = \"engineering\"\naudience = \"contributors\"\nprojects = [\"billing\"]\ninclude = [\"AGENTS.md\"]\ncache = true\n",
        );
        put(
            &root.join("shares/ops.toml"),
            "type = \"share\"\nschema = 1\nid = \"ops\"\naudience = \"contributors\"\nprojects = [\"billing-ops\"]\ninclude = [\"AGENTS.md\"]\n",
        );
        let registry = dir.join("registry.toml");
        fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"hq\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
                root.display()
            ),
        )
        .expect("registry");
        if open {
            let state = org::state_dir(&registry);
            org::open(&state, "acme").expect("open");
            org::invite(
                &state,
                org::Invitation {
                    id: "i1".to_owned(),
                    token_sha256: org::token_hash("tok"),
                    organization: "acme".to_owned(),
                    projects: vec!["billing".to_owned()],
                    shares: Vec::new(),
                    expires: None,
                    uses: 1,
                    grant_expires: None,
                },
            )
            .expect("invite");
        }
        (Scratch(dir), identity, registry)
    }

    fn serve(identity: &Identity, registry: &Path) -> super::super::testing::Serving {
        let state = PeerState::new(
            registry.to_path_buf(),
            "acme-hq".to_owned(),
            registry.parent().expect("dir").join("node/audit.log"),
            None,
            Vec::new(),
        );
        serve_state(identity, registry, state)
    }

    fn contributor(name: &str) -> (Scratch, Identity) {
        let dir =
            std::env::temp_dir().join(format!("igris-org-contrib-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let identity = Identity::create(&dir.join("node"), "laptop").expect("identity");
        (Scratch(dir), identity)
    }

    fn target(server: &Identity, address: &str) -> Peer {
        Peer {
            id: "acme-hq".to_owned(),
            address: address.to_owned(),
            fingerprint: server.fingerprint(),
            grants: Vec::new(),
        }
    }

    #[test]
    fn a_contributor_joins_with_an_invitation_gets_its_share_and_loses_it_when_revoked() {
        let (_org, server, registry) = organization("join", true);
        let (_me, laptop) = contributor("join");
        let (address, shutdown, handle) = serve(&server, &registry);
        let hq = target(&server, &address);

        let (status, body) = request(&laptop, &hq, "GET", "/peer/v1/health", None).expect("health");
        assert_eq!(
            status, 403,
            "an unknown node reaches only the join endpoint: {body}"
        );

        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok"}"#;
        let (status, body) =
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join)).expect("join");
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"joined\""), "{body}");

        let (status, body) =
            request(&laptop, &hq, "GET", "/peer/v1/shares?project=billing", None).expect("shares");
        assert_eq!(status, 200, "{body}");
        let value: Value = serde_json::from_str(&body).expect("json");
        let ids: Vec<&str> = value["shares"]
            .as_array()
            .expect("shares")
            .iter()
            .filter_map(|share| share["id"].as_str())
            .collect();
        assert_eq!(ids, ["engineering"], "{body}");
        assert!(
            value["shares"][0]["rules"][0]["text"]
                .as_str()
                .is_some_and(|t| !t.is_empty())
        );

        let (status, _) = request(
            &laptop,
            &hq,
            "GET",
            "/peer/v1/shares?project=billing-ops",
            None,
        )
        .expect("other");
        assert_eq!(status, 403, "another project's share is not granted");

        node::revoke(&registry, "laptop", Some("acme"), &[]).expect("revoke");
        let (status, _) =
            request(&laptop, &hq, "GET", "/peer/v1/shares?project=billing", None).expect("revoked");
        assert_eq!(status, 403, "revocation applies at once");

        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn without_an_invitation_a_request_waits_and_a_closed_node_refuses_strangers() {
        let (_org, server, registry) = organization("wait", true);
        let (_me, laptop) = contributor("wait");
        let (address, shutdown, handle) = serve(&server, &registry);
        let hq = target(&server, &address);
        let join = r#"{"node":"laptop","person":"Doni","project":"billing"}"#;
        let (status, body) =
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join)).expect("join");
        assert_eq!(status, 202, "{body}");
        let waiting = org::requests(&org::state_dir(&registry)).expect("requests");
        assert_eq!(waiting.len(), 1);
        assert_eq!(
            waiting[0].fingerprint,
            laptop.fingerprint(),
            "pinned from the handshake"
        );
        let (status, _) =
            request(&laptop, &hq, "GET", "/peer/v1/shares?project=billing", None).expect("shares");
        assert_eq!(status, 403);
        shutdown.notify_one();
        handle.join().expect("join");

        let (_closed, server, registry) = organization("closed", false);
        let (address, shutdown, handle) = serve(&server, &registry);
        let result = request(
            &laptop,
            &target(&server, &address),
            "POST",
            "/peer/v1/join",
            Some(join),
        );
        assert!(result.is_err(), "refused at the handshake: {result:?}");
        shutdown.notify_one();
        handle.join().expect("join");
    }

    /// A contributor machine: a registry, its node identity, and a checkout
    /// whose `.igris/` names `acme-hq`, accepted.
    fn contributor_machine(
        name: &str,
        server: &Identity,
        address: &str,
    ) -> (Scratch, Identity, PathBuf, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("igris-org-machine-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let registry = dir.join("registry.toml");
        put(
            &registry,
            "schema_version = 1\n[machine]\nid = \"laptop\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[node]\nid = \"laptop\"\n",
        );
        let identity =
            Identity::create(&Identity::dir(&registry).expect("dir"), "laptop").expect("identity");
        let checkout = dir.join("billing");
        put(
            &checkout.join(".igris/project.toml"),
            &format!(
                "type = \"project\"\nschema = 1\nid = \"billing\"\norganization = \"acme\"\n[organization_node]\nid = \"acme-hq\"\naddress = \"{address}\"\nfingerprint = \"{}\"\n",
                server.fingerprint()
            ),
        );
        let node = igris::application::project_files::read(&checkout)
            .expect("read")
            .expect("present")
            .node
            .expect("node");
        igris::application::project_files::remember(
            &igris::application::project_files::nodes_path(&registry),
            &node,
            true,
        )
        .expect("accept");
        (Scratch(dir), identity, registry, checkout)
    }

    #[test]
    fn the_context_gets_granted_shares_caches_what_may_be_cached_and_drops_it_when_revoked() {
        let (_org, server, org_registry) = organization("fetch", true);
        let (address, shutdown, handle) = serve(&server, &org_registry);
        let (_me, laptop, registry, checkout) = contributor_machine("fetch", &server, &address);

        let before = super::organization_shares(&registry, &checkout).expect("named");
        assert!(before.items.is_empty(), "{before:?}");
        assert!(
            before
                .note
                .as_deref()
                .is_some_and(|note| note.contains("not granted")),
            "{before:?}"
        );

        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok"}"#;
        let hq = target(&server, &address);
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        let shared = super::organization_shares(&registry, &checkout).expect("named");
        assert_eq!(shared.organization, "acme");
        assert_eq!(shared.items.len(), 1, "{shared:?}");
        assert_eq!(shared.items[0].label, "acme share engineering");
        let cache = registry
            .parent()
            .expect("dir")
            .join("cache/organizations/acme/billing.json");
        assert!(cache.is_file(), "the share allows caching");

        node::revoke(&org_registry, "laptop", Some("acme"), &[]).expect("revoke");
        let revoked = super::organization_shares(&registry, &checkout).expect("named");
        assert!(revoked.items.is_empty(), "{revoked:?}");
        assert!(!cache.exists(), "a revoked share leaves no copy");
        shutdown.notify_one();
        handle.join().expect("join");
    }

    #[test]
    fn an_offline_node_falls_back_to_the_cache_it_allowed() {
        let (_org, server, org_registry) = organization("offline", true);
        let (address, shutdown, handle) = serve(&server, &org_registry);
        let (_me, laptop, registry, checkout) = contributor_machine("offline", &server, &address);
        let join = r#"{"node":"laptop","person":"Doni","project":"billing","invitation":"tok"}"#;
        let hq = target(&server, &address);
        assert_eq!(
            request(&laptop, &hq, "POST", "/peer/v1/join", Some(join))
                .expect("join")
                .0,
            200
        );
        assert_eq!(
            super::organization_shares(&registry, &checkout)
                .expect("named")
                .items
                .len(),
            1
        );
        shutdown.notify_one();
        handle.join().expect("join");
        let offline = super::organization_shares(&registry, &checkout).expect("named");
        assert_eq!(offline.items.len(), 1, "{offline:?}");
        assert!(
            offline
                .note
                .as_deref()
                .is_some_and(|note| note.contains("cache")),
            "{offline:?}"
        );

        // A cache outliving the grant it came with is never used.
        let folder = registry
            .parent()
            .expect("dir")
            .join("cache/organizations/acme");
        let cache = std::fs::read_dir(&folder)
            .expect("cache folder")
            .flatten()
            .next()
            .expect("cache file")
            .path();
        let mut saved: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&cache).expect("cache")).expect("json");
        saved["until"] = serde_json::json!("2020-01-01T00:00:00Z");
        std::fs::write(&cache, saved.to_string()).expect("age");
        let ended = super::organization_shares(&registry, &checkout).expect("named");
        assert!(ended.items.is_empty(), "{ended:?}");
        assert!(!cache.exists(), "the stale cache stays");
    }
}
