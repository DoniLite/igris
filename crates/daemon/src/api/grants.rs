//! Chat-initiated peer grants on the loopback API (spec 0010 G2). An agent
//! asks for a grant; a person confirms each one, either through the harness's
//! own approval or with `igris node confirm <id>` in a terminal. Revocation
//! needs no confirmation.

use super::{Answer, AppState, Failure, blocking, load};
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::post;
use igris::adapters::clock;
use igris::application::{node, pending_grants};
use igris::domain::peer::{Capability, expiry_seconds, is_plain_name};
use igris::domain::registry::Registry;
use serde::Deserialize;
use serde_json::json;
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/peers/{peer}/grants", post(create).delete(remove))
        .layer(axum::extract::DefaultBodyLimit::max(16 * 1024))
}

/// A grant request from an agent. `confirmation` says whether the harness's
/// own approval applies it at once or the request waits in `pending-grants/`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct GrantBody {
    organization: String,
    capabilities: Vec<String>,
    #[serde(default)]
    projects: Vec<String>,
    #[serde(default)]
    session: Option<String>,
    #[serde(default)]
    expires: Option<String>,
    requested_by: String,
    confirmation: String,
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RevokeQuery {
    organization: Option<String>,
    capabilities: Option<String>,
    session: Option<String>,
    #[serde(default, alias = "requested_by")]
    by: Option<String>,
}

fn fail(status: StatusCode, message: impl Into<String>) -> Failure {
    Failure(status, message.into())
}

fn audit_path(state: &AppState) -> Result<PathBuf, Failure> {
    Ok(crate::peer::Identity::dir(&state.config.registry_path)
        .map_err(|message| fail(StatusCode::INTERNAL_SERVER_ERROR, message))?
        .join("audit.log"))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

fn check_peer(registry: &Option<Registry>, peer: &str) -> Result<(), Failure> {
    if !is_plain_name(peer) {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            format!("invalid peer id `{peer}`"),
        ));
    }
    if registry
        .as_ref()
        .is_some_and(|registry| registry.peer(peer).is_some())
    {
        Ok(())
    } else {
        Err(fail(
            StatusCode::NOT_FOUND,
            format!("no peer `{peer}`; pair it first"),
        ))
    }
}

/// `control` and `shares` are CLI-only: only a person gives them.
fn chat_capabilities(names: &[String]) -> Result<Vec<Capability>, Failure> {
    if names.is_empty() {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "`capabilities` must not be empty",
        ));
    }
    names
        .iter()
        .map(|name| {
            let capability =
                Capability::parse(name).map_err(|message| fail(StatusCode::BAD_REQUEST, message))?;
            if matches!(capability, Capability::Control | Capability::Shares) {
                return Err(fail(
                    StatusCode::BAD_REQUEST,
                    format!(
                        "capability `{}` is CLI-only: ask a person to run `igris node grant` in a terminal",
                        capability.name()
                    ),
                ));
            }
            Ok(capability)
        })
        .collect()
}

/// When a chat grant ends: the owner's limit by default, or less if asked.
fn grant_end(limit: u64, requested: Option<&str>, now: u64) -> Result<String, Failure> {
    let end = match requested {
        Some(spec) => {
            expiry_seconds(spec, now).map_err(|message| fail(StatusCode::BAD_REQUEST, message))?
        }
        None => now + limit,
    };
    if end > now + limit {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            format!(
                "a chat grant lasts at most {} hours; the owner can set `[nodes] chat_grant_hours` in the registry",
                limit / 3600
            ),
        ));
    }
    if end <= now {
        return Err(fail(
            StatusCode::BAD_REQUEST,
            "the grant expiry is in the past",
        ));
    }
    Ok(clock::format_utc(end))
}

fn describe(organization: &str, capabilities: &[Capability], session: Option<&str>) -> String {
    let names: Vec<_> = capabilities
        .iter()
        .map(|capability| capability.name())
        .collect();
    match session {
        Some(session) => format!(
            "grant {organization}: {} (session {session})",
            names.join(", ")
        ),
        None => format!("grant {organization}: {}", names.join(", ")),
    }
}

async fn create(
    State(state): State<AppState>,
    Path(peer): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    let Ok(request) = serde_json::from_slice::<GrantBody>(&body) else {
        return Failure(
            StatusCode::BAD_REQUEST,
            "invalid grant request: give `organization`, `capabilities`, `requested_by`, and `confirmation`".to_owned(),
        )
        .into_response();
    };
    tokio::task::spawn_blocking(move || -> Result<Response, Failure> {
        let registry = load(&state)?;
        check_peer(&registry, &peer)?;
        if !is_plain_name(&request.organization) {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                format!("invalid organization `{}`", request.organization),
            ));
        }
        let capabilities = chat_capabilities(&request.capabilities)?;
        for project in &request.projects {
            if !is_plain_name(project) {
                return Err(fail(
                    StatusCode::BAD_REQUEST,
                    format!("invalid project `{project}`"),
                ));
            }
        }
        if let Some(session) = &request.session
            && !igris::domain::task::is_task_id(session)
        {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "`session` must be a task or session id",
            ));
        }
        if request.requested_by.trim().is_empty() || request.requested_by.len() > 120 {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "`requested_by` must name the requester (at most 120 characters)",
            ));
        }
        let limit = registry
            .as_ref()
            .map_or(igris::domain::registry::CHAT_GRANT_HOURS * 3600, Registry::chat_grant_seconds);
        let end = grant_end(limit, request.expires.as_deref(), unix_now())?;
        let audit = audit_path(&state)?;
        let names: Vec<_> = capabilities.iter().map(|capability| capability.name()).collect();
        match request.confirmation.as_str() {
            "harness-ask" => {
                let ends = node::grant(
                    &state.config.registry_path,
                    &peer,
                    &node::GrantChange {
                        organization: &request.organization,
                        capabilities: &capabilities,
                        expires: Some(&end),
                        projects: &request.projects,
                        shares: &[],
                        session: request.session.as_deref(),
                    },
                    &clock::now(),
                )
                .map_err(|message| fail(StatusCode::NOT_FOUND, message))?;
                crate::peer::audit_change(
                    &audit,
                    &peer,
                    &describe(&request.organization, &capabilities, request.session.as_deref()),
                    &request.requested_by,
                    "harness-ask",
                );
                Ok(Json(json!({
                    "status": "granted",
                    "peer": peer,
                    "organization": request.organization,
                    "capabilities": names,
                    "projects": request.projects,
                    "session": request.session,
                    "expires": ends.unwrap_or(end),
                    "requested_by": request.requested_by,
                    "confirmed": "harness-ask",
                }))
                .into_response())
            }
            "pending" => {
                let pending = pending_grants::create(
                    &state.config.registry_path,
                    pending_grants::Request {
                        peer: &peer,
                        organization: &request.organization,
                        capabilities: &capabilities,
                        projects: &request.projects,
                        session: request.session.as_deref(),
                        grant_expires: &end,
                        requested_by: &request.requested_by,
                    },
                )
                .map_err(|message| fail(StatusCode::INTERNAL_SERVER_ERROR, message))?;
                Ok((
                    StatusCode::ACCEPTED,
                    Json(json!({
                        "status": "pending",
                        "id": pending.id,
                        "expires": pending.expires,
                        "grant_expires": pending.grant_expires,
                        "note": "No grant is active. Ask a person to run `igris node confirm <id>` in a terminal.",
                    })),
                )
                    .into_response())
            }
            other => Err(fail(
                StatusCode::BAD_REQUEST,
                format!("invalid confirmation `{other}`; use `harness-ask` or `pending`"),
            )),
        }
    })
    .await
    .map_err(|error| Failure::from(format!("request failed: {error}")))
    .into_response()
}

/// Revocation needs no confirmation: an agent may always take back what it
/// has, or a session it asked for.
async fn remove(
    State(state): State<AppState>,
    Path(peer): Path<String>,
    Query(query): Query<RevokeQuery>,
) -> Answer {
    blocking(move || {
        let registry = load(&state)?;
        check_peer(&registry, &peer)?;
        let audit = audit_path(&state)?;
        let by = query.by.unwrap_or_else(|| "person".to_owned());
        if by.trim().is_empty() || by.len() > 120 {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                "`by` must name the requester (at most 120 characters)",
            ));
        }
        if let Some(session) = &query.session {
            if !igris::domain::task::is_task_id(session) {
                return Err(fail(
                    StatusCode::BAD_REQUEST,
                    "`session` must be a task or session id",
                ));
            }
            node::end_session(&state.config.registry_path, &peer, session)
                .map_err(|message| fail(StatusCode::INTERNAL_SERVER_ERROR, message))?;
            let request = format!("revoke session {session}");
            crate::peer::audit_change(&audit, &peer, &request, &by, "none");
            return Ok(Json(json!({
                "status": "revoked",
                "peer": peer,
                "session": session,
                "requested_by": by,
            })));
        }
        if let Some(organization) = &query.organization
            && !is_plain_name(organization)
        {
            return Err(fail(
                StatusCode::BAD_REQUEST,
                format!("invalid organization `{organization}`"),
            ));
        }
        let capabilities = match &query.capabilities {
            Some(list) => list
                .split(',')
                .map(|name| {
                    Capability::parse(name.trim())
                        .map_err(|message| fail(StatusCode::BAD_REQUEST, message))
                })
                .collect::<Result<Vec<_>, _>>()?,
            None => Vec::new(),
        };
        node::revoke(
            &state.config.registry_path,
            &peer,
            query.organization.as_deref(),
            &capabilities,
        )
        .map_err(|message| fail(StatusCode::INTERNAL_SERVER_ERROR, message))?;
        let request = match (&query.organization, capabilities.is_empty()) {
            (Some(organization), false) => format!(
                "revoke {organization}: {}",
                capabilities
                    .iter()
                    .map(|capability| capability.name())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            (Some(organization), true) => format!("revoke {organization}"),
            (None, _) => "revoke all".to_owned(),
        };
        crate::peer::audit_change(&audit, &peer, &request, &by, "none");
        Ok(Json(json!({
            "status": "revoked",
            "peer": peer,
            "organization": query.organization,
            "capabilities": capabilities.iter().map(|capability| capability.name()).collect::<Vec<_>>(),
            "requested_by": by,
        })))
    })
    .await
}

#[cfg(test)]
mod tests {
    use crate::api::fixture::Fixture;
    use igris::application::registry;
    use igris::domain::peer::{Capability, expiry_seconds};
    use serde_json::{Value, json};
    use std::fs;
    use std::fs::OpenOptions;
    use std::io::Write;

    fn fixture_with_peer(name: &str) -> Fixture {
        let fixture = Fixture::start(name, None);
        let mut file = OpenOptions::new()
            .append(true)
            .open(fixture.dir.join("registry.toml"))
            .expect("registry");
        write!(
            file,
            "\n[[peers]]\nid = \"cloud-1\"\naddress = \"127.0.0.1:7843\"\nfingerprint = \"sha256:{}\"\n",
            "ab".repeat(32)
        )
        .expect("pair peer");
        fixture
    }

    fn body(confirmation: &str, capabilities: Value, extra: Value) -> String {
        let mut value = json!({
            "organization": "Gurren",
            "capabilities": capabilities,
            "requested_by": "mcp:claude-code",
            "confirmation": confirmation,
        });
        if let Some(object) = value.as_object_mut() {
            for (key, field) in extra.as_object().expect("extra object") {
                object.insert(key.clone(), field.clone());
            }
        }
        value.to_string()
    }

    fn now() -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|duration| duration.as_secs())
            .unwrap_or_default()
    }

    fn last_audit(fixture: &Fixture) -> Value {
        let text = fs::read_to_string(fixture.dir.join("node/audit.log")).expect("audit log");
        serde_json::from_str(text.lines().last().expect("audit line")).expect("audit json")
    }

    #[test]
    fn harness_ask_applies_at_once_and_audits_who_requested_it() {
        let fixture = fixture_with_peer("harness-ask");
        let request = body(
            "harness-ask",
            json!(["context", "tasks"]),
            json!({"expires": "1h"}),
        );
        let (status, answer) = fixture.call("POST", "/v1/peers/cloud-1/grants", Some(&request));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["confirmed"], "harness-ask");

        let registry = registry::load(&fixture.dir.join("registry.toml")).expect("registry");
        let peer = registry.peer("cloud-1").expect("peer");
        assert_eq!(peer.grants.len(), 1, "{:?}", peer.grants);
        assert_eq!(peer.grants[0].organization, "Gurren");
        assert_eq!(
            peer.grants[0].capabilities,
            vec![Capability::Context, Capability::Tasks]
        );
        let ends = peer.grants[0]
            .expires
            .as_deref()
            .and_then(|expires| expiry_seconds(expires, now()).ok())
            .expect("expiry");
        assert!((ends - now()) <= 12 * 3600 + 2, "longer than 12 hours");
        assert!((ends - now()) >= 3600 - 2, "shorter than asked");

        let entry = last_audit(&fixture);
        assert_eq!(entry["requested_by"], "mcp:claude-code");
        assert_eq!(entry["confirmed"], "harness-ask");
        assert!(entry["time"].is_string(), "{entry}");
        assert_eq!(entry["peer"], "cloud-1");
    }

    #[test]
    fn pending_grants_nothing_and_stores_one_user_only_file() {
        let fixture = fixture_with_peer("pending");
        let request = body("pending", json!(["context", "workspace"]), json!({}));
        let (status, answer) = fixture.call("POST", "/v1/peers/cloud-1/grants", Some(&request));
        assert_eq!(status, 202, "{answer}");
        let id = answer["id"].as_str().expect("id");
        assert_eq!(id.len(), 8, "{id}");
        assert!(
            id.chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit()),
            "{id}"
        );
        let expires = answer["expires"].as_str().expect("expiry");
        let left = expiry_seconds(expires, now())
            .expect("valid expiry")
            .saturating_sub(now());
        assert!((590..=610).contains(&left), "pending expiry {left}s");

        let registry = registry::load(&fixture.dir.join("registry.toml")).expect("registry");
        assert!(registry.peer("cloud-1").expect("peer").grants.is_empty());

        let dir = fixture.dir.join("pending-grants");
        let files: Vec<_> = fs::read_dir(&dir).expect("pending folder").collect();
        assert_eq!(files.len(), 1);
        let path = files[0].as_ref().expect("entry").path();
        assert_eq!(
            path.file_name().expect("name").to_string_lossy(),
            format!("{id}.json")
        );
        let stored: Value = serde_json::from_str(&fs::read_to_string(&path).expect("pending file"))
            .expect("pending json");
        assert_eq!(stored["peer"], "cloud-1");
        assert_eq!(stored["requested_by"], "mcp:claude-code");
        assert_eq!(stored["expires"], expires);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert!(
            !fixture.dir.join("node/audit.log").exists(),
            "a pending request is not a grant"
        );
    }

    #[test]
    fn revocation_always_works_and_audits_the_requester() {
        let fixture = fixture_with_peer("revoke");
        let request = body(
            "harness-ask",
            json!(["context", "tasks"]),
            json!({"expires": "1h"}),
        );
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/cloud-1/grants", Some(&request))
                .0,
            200
        );
        let (status, answer) = fixture.call(
            "DELETE",
            "/v1/peers/cloud-1/grants?organization=Gurren&capabilities=tasks&by=mcp%3Aclaude-code",
            None,
        );
        assert_eq!(status, 200, "{answer}");
        let registry = registry::load(&fixture.dir.join("registry.toml")).expect("registry");
        let peer = registry.peer("cloud-1").expect("peer");
        assert_eq!(peer.grants.len(), 1);
        assert_eq!(peer.grants[0].capabilities, vec![Capability::Context]);
        let entry = last_audit(&fixture);
        assert_eq!(entry["requested_by"], "mcp:claude-code");
    }

    #[test]
    fn a_session_revocation_removes_only_that_session_grant() {
        let fixture = fixture_with_peer("revoke-session");
        let session = "t-20261224-100000-codex-3f2a";
        let request = body(
            "harness-ask",
            json!(["workspace"]),
            json!({"session": session, "expires": "1h"}),
        );
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/cloud-1/grants", Some(&request))
                .0,
            200
        );
        let path = format!("/v1/peers/cloud-1/grants?session={session}");
        let (status, answer) = fixture.call("DELETE", &path, None);
        assert_eq!(status, 200, "{answer}");
        let registry = registry::load(&fixture.dir.join("registry.toml")).expect("registry");
        assert!(registry.peer("cloud-1").expect("peer").grants.is_empty());
    }

    #[test]
    fn durations_over_the_default_are_refused_unless_the_owner_raises_it() {
        let fixture = fixture_with_peer("duration");
        let too_long = body("harness-ask", json!(["context"]), json!({"expires": "13h"}));
        let (status, _) = fixture.call("POST", "/v1/peers/cloud-1/grants", Some(&too_long));
        assert_eq!(status, 400, "13h is longer than the 12-hour default");
        let allowed = body("harness-ask", json!(["context"]), json!({"expires": "12h"}));
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/cloud-1/grants", Some(&allowed))
                .0,
            200
        );

        let mut file = OpenOptions::new()
            .append(true)
            .open(fixture.dir.join("registry.toml"))
            .expect("registry");
        write!(file, "\n[nodes]\nchat_grant_hours = 24\n").expect("nodes config");
        drop(file);
        let raised = body("harness-ask", json!(["context"]), json!({"expires": "25h"}));
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/cloud-1/grants", Some(&raised))
                .0,
            400
        );
        let raised_ok = body("harness-ask", json!(["context"]), json!({"expires": "24h"}));
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/cloud-1/grants", Some(&raised_ok))
                .0,
            200
        );
    }

    #[test]
    fn control_and_shares_are_cli_only() {
        let fixture = fixture_with_peer("cli-only");
        for capability in ["control", "shares"] {
            let request = body("harness-ask", json!([capability]), json!({}));
            let (status, _) = fixture.call("POST", "/v1/peers/cloud-1/grants", Some(&request));
            assert_eq!(status, 400, "{capability} was granted from chat");
        }
        let registry = registry::load(&fixture.dir.join("registry.toml")).expect("registry");
        assert!(registry.peer("cloud-1").expect("peer").grants.is_empty());
    }

    #[test]
    fn malformed_requests_are_refused() {
        let fixture = fixture_with_peer("bad-requests");
        let bad_confirmation = body("yes", json!(["context"]), json!({}));
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/cloud-1/grants", Some(&bad_confirmation))
                .0,
            400
        );
        let bad_capability = body("harness-ask", json!(["shell"]), json!({}));
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/cloud-1/grants", Some(&bad_capability))
                .0,
            400
        );
        let bad_session = body(
            "harness-ask",
            json!(["context"]),
            json!({"session": "../x"}),
        );
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/cloud-1/grants", Some(&bad_session))
                .0,
            400
        );
        let unknown_peer = body("harness-ask", json!(["context"]), json!({}));
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/nobody/grants", Some(&unknown_peer))
                .0,
            404
        );
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/cloud-1/grants", Some("{\"unknown\":1}"))
                .0,
            400
        );
    }

    #[test]
    fn there_is_no_http_route_to_confirm_a_pending_grant() {
        let fixture = fixture_with_peer("no-confirm-route");
        assert_eq!(
            fixture
                .call("POST", "/v1/peers/cloud-1/grants/a1b2c3d4/confirm", None)
                .0,
            404
        );
    }
}
