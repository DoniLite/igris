//! Managing a peer from this node (spec 0014 M3): the person's requests,
//! relayed to the peer's admin endpoints with this node's key. Refused to
//! agents (requests scoped to an organization). Each request is recorded
//! in this node's audit log too, with the peer's answer.

use super::{AppState, error};
use crate::peer::{self, Identity};
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use igris::application::registry;
use serde_json::Value;
use std::collections::HashMap;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route(
            "/v1/peers/{node}/admin/grants",
            get(list_grants).post(grant),
        )
        .route("/v1/peers/{node}/admin/revoke", post(revoke))
        .route("/v1/peers/{node}/admin/executors", get(executors))
        .route("/v1/peers/{node}/admin/audit", get(audit))
        .route("/v1/peers/{node}/admin/secrets", get(secrets))
}

async fn list_grants(
    State(state): State<AppState>,
    Path(node): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    relay(state, node, params, "GET", "grants", None).await
}

async fn grant(
    State(state): State<AppState>,
    Path(node): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    body: String,
) -> Response {
    relay(state, node, params, "POST", "grants", Some(body)).await
}

async fn revoke(
    State(state): State<AppState>,
    Path(node): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    body: String,
) -> Response {
    relay(state, node, params, "POST", "revoke", Some(body)).await
}

async fn executors(
    State(state): State<AppState>,
    Path(node): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    relay(state, node, params, "GET", "executors", None).await
}

async fn secrets(
    State(state): State<AppState>,
    Path(node): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    relay(state, node, params, "GET", "secrets", None).await
}

async fn audit(
    State(state): State<AppState>,
    Path(node): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    let action = match params
        .get("limit")
        .and_then(|limit| limit.parse::<usize>().ok())
    {
        Some(limit) => format!("audit?limit={limit}"),
        None => "audit".to_owned(),
    };
    relay(state, node, params, "GET", &action, None).await
}

async fn relay(
    state: AppState,
    node: String,
    params: HashMap<String, String>,
    method: &'static str,
    action: &str,
    body: Option<String>,
) -> Response {
    if params.contains_key("organization") {
        return error(
            StatusCode::FORBIDDEN,
            "only a person manages another node: use `igris node ... --on PEER`",
        );
    }
    if !igris::domain::peer::is_plain_name(&node) {
        return error(StatusCode::BAD_REQUEST, "invalid peer id");
    }
    let path = format!("/peer/v1/admin/{action}");
    let answer = tokio::task::spawn_blocking(move || {
        let registry = registry::load_if_exists(&state.config.registry_path)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "no registry"))?;
        let target = registry
            .peer(&node)
            .cloned()
            .ok_or_else(|| error(StatusCode::NOT_FOUND, &format!("no peer `{node}`")))?;
        let identity_dir = Identity::dir(&state.config.registry_path)
            .map_err(|message| error(StatusCode::CONFLICT, &message))?;
        let identity = Identity::of_registry(&state.config.registry_path)
            .map_err(|message| error(StatusCode::CONFLICT, &message))?;
        let result = peer::request(&identity, &target, method, &path, body.as_deref());
        let summary = body
            .as_deref()
            .map(|body| format!(" {}", body.chars().take(300).collect::<String>()))
            .unwrap_or_default();
        let (status, outcome) = match &result {
            Ok((status, _)) => (*status, "sent".to_owned()),
            Err(problem) => (0, format!("failed: {problem}")),
        };
        peer::audit_sent(
            &identity_dir.join("audit.log"),
            &node,
            &format!("sent {method} {path}{summary}"),
            status,
            &outcome,
        );
        let (status, text) = result.map_err(|message| error(StatusCode::BAD_GATEWAY, &message))?;
        let value: Value = serde_json::from_str(&text).map_err(|_| {
            error(
                StatusCode::BAD_GATEWAY,
                &format!("peer {node} answered something that is not JSON"),
            )
        })?;
        let status = StatusCode::from_u16(status).unwrap_or(StatusCode::BAD_GATEWAY);
        Ok::<_, Response>((status, axum::Json(value)).into_response())
    })
    .await;
    match answer {
        Ok(Ok(response) | Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixture::Fixture;
    use crate::peer::testing::serve_state;
    use crate::peer::{Identity, PeerState};
    use crate::tasks::testing::scratch;
    use std::fs::{self, OpenOptions};
    use std::io::Write as _;
    use std::sync::Arc;

    #[test]
    fn a_node_with_admin_manages_the_peers_grants_within_its_organizations_only() {
        let fixture = Fixture::start("admin", None);
        let local = Identity::create(&fixture.dir.join("node"), "m").expect("identity");
        let other = format!("sha256:{}", "b".repeat(64));
        let peers = format!(
            "[[peers]]\nid = \"m\"\naddress = \"127.0.0.1:1\"\nfingerprint = \"{}\"\n[[peers.grants]]\norganization = \"acme\"\ncapabilities = [\"admin\"]\n[[peers]]\nid = \"other\"\naddress = \"127.0.0.1:2\"\nfingerprint = \"{other}\"\n[[peers.grants]]\norganization = \"beta\"\ncapabilities = [\"tasks\"]\n",
            local.fingerprint()
        );
        let (cloud, _) = scratch("admin-cloud", &peers);
        let cloud_identity = Identity::create(&cloud.dir.join("node"), "cloud").expect("identity");
        let tasks = crate::tasks::Tasks::open(cloud.dir.join("tasks"), cloud.dir.join("signals"))
            .expect("tasks");
        let cloud_registry = cloud.dir.join("registry.toml");
        let state = PeerState::new(
            cloud_registry.clone(),
            "cloud".to_owned(),
            cloud.dir.join("node/audit.log"),
            Some(Arc::new(tasks)),
            Vec::new(),
        );
        let (address, shutdown, handle) = serve_state(&cloud_identity, &cloud_registry, state);
        let mut registry = OpenOptions::new()
            .append(true)
            .open(fixture.dir.join("registry.toml"))
            .expect("registry");
        write!(
            registry,
            "[[peers]]\nid = \"cloud\"\naddress = \"{address}\"\nfingerprint = \"{}\"\n",
            cloud_identity.fingerprint(),
        )
        .expect("peers");
        drop(registry);
        let cloud_grants = || fs::read_to_string(&cloud_registry).expect("registry");

        // Listing shows only the organizations the admin grant covers.
        let (status, listed) = fixture.get("/v1/peers/cloud/admin/grants");
        assert_eq!(status, 200, "{listed}");
        let text = listed.to_string();
        assert!(text.contains("acme") && !text.contains("beta"), "{text}");
        assert!(
            !text.contains("other"),
            "a peer of another organization only: {text}"
        );

        let grant = |body: &str| fixture.call("POST", "/v1/peers/cloud/admin/grants", Some(body));
        let (status, granted) = grant(
            r#"{"peer":"other","organization":"acme","capabilities":["tasks","context"],"expires":"7d"}"#,
        );
        assert_eq!(status, 200, "{granted}");
        assert!(granted["expires"].is_string(), "{granted}");
        assert!(cloud_grants().contains("organization = \"acme\""));

        // Never admin, never another organization, never `all`.
        let (status, _) =
            grant(r#"{"peer":"other","organization":"acme","capabilities":["admin"]}"#);
        assert_eq!(status, 403);
        let (status, _) =
            grant(r#"{"peer":"other","organization":"beta","capabilities":["tasks"]}"#);
        assert_eq!(status, 403);
        let (status, _) =
            grant(r#"{"peer":"other","organization":"all","capabilities":["tasks"]}"#);
        assert_eq!(status, 400);
        let (status, _) =
            grant(r#"{"peer":"nobody","organization":"acme","capabilities":["tasks"]}"#);
        assert_eq!(status, 404);

        // Revoking without a list takes back all but admin.
        let (status, revoked) = fixture.call(
            "POST",
            "/v1/peers/cloud/admin/revoke",
            Some(r#"{"peer":"m","organization":"acme"}"#),
        );
        assert_eq!(status, 200, "{revoked}");
        assert!(
            cloud_grants().contains("\"admin\""),
            "admin stays: {}",
            cloud_grants()
        );
        let (status, _) = fixture.call(
            "POST",
            "/v1/peers/cloud/admin/revoke",
            Some(r#"{"peer":"m","organization":"acme","capabilities":["admin"]}"#),
        );
        assert_eq!(status, 403);

        let (status, executors) = fixture.get("/v1/peers/cloud/admin/executors");
        assert_eq!(status, 200, "{executors}");
        let (status, _) = fixture.get("/v1/peers/cloud/admin/audit");
        assert_eq!(
            status, 403,
            "the audit log needs admin for every organization"
        );

        // Which secret ids the peer lacks, for its organizations only.
        let space = cloud.dir.join("space");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("space");
        fs::create_dir_all(space.join("secrets")).expect("secrets");
        for (id, scope) in [
            ("acme.token", "organization:acme"),
            ("beta.token", "organization:beta"),
            ("any.token", "all"),
        ] {
            fs::write(
                space.join(format!("secrets/{id}.toml")),
                format!("type = \"secret\"\nschema = 1\nid = \"{id}\"\nscope = \"{scope}\"\nenv = \"TOKEN\"\n"),
            )
            .expect("describe");
        }
        igris::application::space::check(&space).expect("check");
        let mut text = fs::read_to_string(&cloud_registry).expect("registry");
        text.push_str(&format!(
            "[workspace]\npath = \"{}\"\n",
            space.display().to_string().replace('\\', "/")
        ));
        fs::write(&cloud_registry, text).expect("registry");
        let (status, secrets) = fixture.get("/v1/peers/cloud/admin/secrets");
        assert_eq!(status, 200, "{secrets}");
        let ids: Vec<&str> = secrets["missing"]
            .as_array()
            .expect("missing")
            .iter()
            .filter_map(|secret| secret["id"].as_str())
            .collect();
        assert_eq!(ids, ["acme.token"], "{secrets}");
        assert!(!secrets.to_string().contains("value"), "{secrets}");

        // An agent never manages another node.
        let (status, _) = fixture.get("/v1/peers/cloud/admin/grants?organization=Gurren");
        assert_eq!(status, 403);

        // Both nodes recorded the change.
        let here = fs::read_to_string(fixture.dir.join("node/audit.log")).expect("audit here");
        assert!(here.contains("sent POST /peer/v1/admin/grants"), "{here}");
        assert!(
            here.contains("\"status\":403"),
            "a refusal is recorded as one: {here}"
        );
        let there = fs::read_to_string(cloud.dir.join("node/audit.log")).expect("audit there");
        assert!(
            there.contains("admin grant context,tasks for acme") && there.contains("peer:m"),
            "{there}"
        );

        // With admin for every organization, the audit log is readable.
        let all = cloud_grants().replace(
            "organization = \"acme\"\ncapabilities = [\"admin\"]",
            "organization = \"all\"\ncapabilities = [\"admin\"]",
        );
        fs::write(&cloud_registry, all).expect("widen");
        let (status, audit) = fixture.get("/v1/peers/cloud/admin/audit?limit=5");
        assert_eq!(status, 200, "{audit}");
        assert!(
            audit["entries"]
                .as_array()
                .is_some_and(|entries| entries.len() <= 5)
        );

        // Without admin, the endpoints do not exist for that peer.
        let none =
            cloud_grants().replace("capabilities = [\"admin\"]", "capabilities = [\"tasks\"]");
        fs::write(&cloud_registry, none).expect("narrow");
        let (status, _) = fixture.get("/v1/peers/cloud/admin/grants");
        assert_eq!(status, 404);

        shutdown.notify_one();
        handle.join().expect("join");
    }
}
