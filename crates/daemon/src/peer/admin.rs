//! Managing this node from another (spec 0014 M3), for a peer holding the
//! `admin` capability: list and change the grants this node gives for the
//! organizations its admin grant names, list the executors, and, with
//! admin for every organization, read the audit log, and learn which
//! secret ids this node lacks for the organizations it covers (ids only). Never pairing,
//! unpairing, key rotation, protected-cancel confirmation, secret values,
//! or granting `admin` itself: those stay with a person on this node. Each
//! change is audited with the peer that asked.

use super::{PeerState, audit_change, error};
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Extension, Json, Router};
use igris::adapters::{clock, program};
use igris::application::{node, registry};
use igris::domain::peer::{ADMIN_ALL, Capability, Peer, expiry_seconds, is_plain_name};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;

/// Most audit entries one request returns.
const AUDIT_LIMIT: usize = 200;

pub(super) fn routes() -> Router<PeerState> {
    Router::new()
        .route("/peer/v1/admin/grants", get(list_grants).post(grant))
        .route("/peer/v1/admin/revoke", post(revoke))
        .route("/peer/v1/admin/executors", get(executors))
        .route("/peer/v1/admin/audit", get(read_audit))
        .route("/peer/v1/admin/secrets", get(missing_secrets))
}

/// A peer without any admin grant learns nothing of these endpoints.
fn any_admin(peer: &Peer) -> Result<(), Response> {
    let now = clock::now();
    if peer
        .grants
        .iter()
        .any(|grant| peer.administers(&grant.organization, &now))
    {
        Ok(())
    } else {
        Err(error(StatusCode::NOT_FOUND, "no such endpoint"))
    }
}

fn covered(peer: &Peer, organization: &str) -> Result<(), Response> {
    if organization == ADMIN_ALL || !is_plain_name(organization) {
        return Err(error(
            StatusCode::BAD_REQUEST,
            &format!("`{organization}` is not an organization this node can grant for"),
        ));
    }
    if peer.administers(organization, &clock::now()) {
        Ok(())
    } else {
        Err(error(
            StatusCode::FORBIDDEN,
            &format!("your admin grant does not cover organization `{organization}`"),
        ))
    }
}

/// Capabilities named by another node: never `admin`.
fn capabilities(names: &[String]) -> Result<Vec<Capability>, Response> {
    let mut capabilities = Vec::new();
    for name in names {
        let capability = if name == "all" {
            capabilities.extend(Capability::ALL);
            continue;
        } else {
            Capability::parse(name).map_err(|message| error(StatusCode::BAD_REQUEST, &message))?
        };
        if capability == Capability::Admin {
            return Err(error(
                StatusCode::FORBIDDEN,
                "admin is granted only by a person on this node, with `igris node grant`",
            ));
        }
        capabilities.push(capability);
    }
    capabilities.sort_by_key(|capability| capability.name());
    capabilities.dedup();
    Ok(capabilities)
}

async fn blocking(work: impl FnOnce() -> Result<Value, Response> + Send + 'static) -> Response {
    match tokio::task::spawn_blocking(work).await {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

async fn list_grants(State(state): State<PeerState>, Extension(peer): Extension<Peer>) -> Response {
    blocking(move || {
        any_admin(&peer)?;
        let registry = registry::load_if_exists(&state.registry_path)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "no registry"))?;
        let now = clock::now();
        let peers: Vec<Value> = registry
            .peers
            .iter()
            .map(|other| {
                let grants: Vec<&igris::domain::peer::Grant> = other
                    .grants
                    .iter()
                    .filter(|grant| {
                        peer.administers_all(&now) || peer.administers(&grant.organization, &now)
                    })
                    .collect();
                (other, grants)
            })
            // Peers known only to other organizations stay unnamed.
            .filter(|(_, grants)| peer.administers_all(&now) || !grants.is_empty())
            .map(|(other, grants)| {
                json!({ "id": other.id, "address": other.address, "grants": grants })
            })
            .collect();
        Ok(json!({ "node": state.node, "peers": peers }))
    })
    .await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantRequest {
    peer: String,
    organization: String,
    capabilities: Vec<String>,
    #[serde(default)]
    projects: Vec<String>,
    /// A duration (`7d`) or a UTC time, read on this node's clock.
    #[serde(default)]
    expires: Option<String>,
}

async fn grant(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    body: axum::body::Bytes,
) -> Response {
    blocking(move || {
        any_admin(&peer)?;
        let request: GrantRequest = serde_json::from_slice(&body).map_err(|problem| {
            error(
                StatusCode::BAD_REQUEST,
                &format!("invalid grant: {problem}"),
            )
        })?;
        covered(&peer, &request.organization)?;
        let capabilities = capabilities(&request.capabilities)?;
        if capabilities.is_empty() {
            return Err(error(
                StatusCode::BAD_REQUEST,
                "name at least one capability",
            ));
        }
        if let Some(project) = request
            .projects
            .iter()
            .find(|project| !is_plain_name(project))
        {
            return Err(error(
                StatusCode::BAD_REQUEST,
                &format!("`{project}` is not a project id"),
            ));
        }
        let expires = request
            .expires
            .as_deref()
            .map(|spec| expiry_seconds(spec, clock::unix_now()).map(clock::format_utc))
            .transpose()
            .map_err(|message| error(StatusCode::BAD_REQUEST, &message))?;
        known_peer(&state, &request.peer)?;
        let ends = node::grant(
            &state.registry_path,
            &request.peer,
            &node::GrantChange {
                organization: &request.organization,
                capabilities: &capabilities,
                expires: expires.as_deref(),
                projects: &request.projects,
                shares: &[],
                session: None,
            },
            &clock::now(),
        )
        .map_err(|message| error(StatusCode::BAD_REQUEST, &message))?;
        let names: Vec<&str> = capabilities
            .iter()
            .map(|capability| capability.name())
            .collect();
        audit_change(
            &state.audit,
            &request.peer,
            &format!(
                "admin grant {} for {}",
                names.join(","),
                request.organization
            ),
            &format!("peer:{}", peer.id),
            "admin",
        );
        Ok(json!({
            "peer": request.peer,
            "organization": request.organization,
            "capabilities": names,
            "expires": ends,
        }))
    })
    .await
}

fn known_peer(state: &PeerState, id: &str) -> Result<(), Response> {
    let registry = registry::load_if_exists(&state.registry_path)
        .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?
        .ok_or_else(|| error(StatusCode::NOT_FOUND, "no registry"))?;
    registry.peer(id).map(|_| ()).ok_or_else(|| {
        error(
            StatusCode::NOT_FOUND,
            &format!("no peer `{id}` on this node"),
        )
    })
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RevokeRequest {
    peer: String,
    organization: String,
    #[serde(default)]
    capabilities: Vec<String>,
}

async fn revoke(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    body: axum::body::Bytes,
) -> Response {
    blocking(move || {
        any_admin(&peer)?;
        let request: RevokeRequest = serde_json::from_slice(&body).map_err(|problem| {
            error(
                StatusCode::BAD_REQUEST,
                &format!("invalid revocation: {problem}"),
            )
        })?;
        covered(&peer, &request.organization)?;
        // Without a list, every capability but admin, which only a person
        // here takes back.
        let capabilities = if request.capabilities.is_empty() {
            Capability::ALL.to_vec()
        } else {
            capabilities(&request.capabilities)?
        };
        known_peer(&state, &request.peer)?;
        node::revoke(
            &state.registry_path,
            &request.peer,
            Some(&request.organization),
            &capabilities,
        )
        .map_err(|message| error(StatusCode::BAD_REQUEST, &message))?;
        let names: Vec<&str> = capabilities
            .iter()
            .map(|capability| capability.name())
            .collect();
        audit_change(
            &state.audit,
            &request.peer,
            &format!(
                "admin revoke {} for {}",
                names.join(","),
                request.organization
            ),
            &format!("peer:{}", peer.id),
            "admin",
        );
        Ok(json!({ "peer": request.peer, "organization": request.organization, "revoked": names }))
    })
    .await
}

async fn executors(State(state): State<PeerState>, Extension(peer): Extension<Peer>) -> Response {
    blocking(move || {
        any_admin(&peer)?;
        let executors: Vec<Value> = state
            .executors
            .iter()
            .map(|executor| {
                json!({
                    "harness": executor.harness,
                    "program": executor.program,
                    "found": program::find(&executor.program).is_some(),
                })
            })
            .collect();
        Ok(json!({ "node": state.node, "executors": executors }))
    })
    .await
}

async fn read_audit(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    blocking(move || {
        any_admin(&peer)?;
        // The log covers every organization of this node.
        if !peer.administers_all(&clock::now()) {
            return Err(error(
                StatusCode::FORBIDDEN,
                "reading the audit log needs admin for every organization (`--organization all`)",
            ));
        }
        let limit = params
            .get("limit")
            .and_then(|limit| limit.parse::<usize>().ok())
            .unwrap_or(50)
            .clamp(1, AUDIT_LIMIT);
        let mut lines = Vec::new();
        for name in ["audit.log.1", "audit.log"] {
            let path = state.audit.with_file_name(name);
            if let Ok(text) = std::fs::read_to_string(path) {
                lines.extend(text.lines().map(str::to_owned));
            }
        }
        let entries: Vec<Value> = lines[lines.len().saturating_sub(limit)..]
            .iter()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        Ok(json!({ "node": state.node, "entries": entries }))
    })
    .await
}

/// The secrets the workspace describes for the organizations the peer
/// administers that this node holds no value for: ids and scopes, never a
/// value. Scopes of every organization or of a context need admin for all.
async fn missing_secrets(
    State(state): State<PeerState>,
    Extension(peer): Extension<Peer>,
) -> Response {
    use igris::domain::space::Scope;
    blocking(move || {
        any_admin(&peer)?;
        let registry = registry::load_if_exists(&state.registry_path)
            .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?
            .ok_or_else(|| error(StatusCode::NOT_FOUND, "no registry"))?;
        let root = registry
            .space_root()
            .filter(|root| root.join(igris::domain::space::MARKER).is_file())
            .ok_or_else(|| error(StatusCode::CONFLICT, "this node has no workspace"))?
            .to_path_buf();
        let listed =
            igris::application::secrets::list(&root, &state.state_dir, state.keystore.as_ref())
                .map_err(|message| error(StatusCode::INTERNAL_SERVER_ERROR, &message))?;
        let now = clock::now();
        let covers = |scope: &str| match Scope::parse(scope) {
            Ok(Scope::Organization(organization)) => peer.administers(&organization, &now),
            Ok(Scope::Project(project)) => registry
                .projects
                .iter()
                .find(|known| known.id == project)
                .is_some_and(|known| peer.administers(&known.organization, &now)),
            Ok(Scope::All | Scope::Context(_)) | Err(_) => peer.administers_all(&now),
        };
        let missing: Vec<Value> = listed
            .into_iter()
            .filter(|secret| secret.state == igris::application::secrets::State::Missing)
            .filter(|secret| covers(&secret.scope))
            .map(|secret| json!({ "id": secret.id, "scope": secret.scope, "env": secret.env }))
            .collect();
        Ok(json!({ "node": state.node, "missing": missing }))
    })
    .await
}
