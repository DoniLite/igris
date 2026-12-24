//! Registered projects, their context package, and their session records.

use super::{Answer, AppState, Failure, blocking, find, load, peers};
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use igris::application::{context, session};
use serde_json::json;
use std::collections::HashMap;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/projects", get(projects))
        .route("/v1/projects/{id}/context", get(project_context))
        .route("/v1/projects/{id}/sessions", get(sessions))
        .route("/v1/projects/{id}/sessions/{session}", get(one_session))
}

async fn projects(State(state): State<AppState>) -> Answer {
    blocking(move || {
        let projects = load(&state)?
            .map(|registry| registry.projects)
            .unwrap_or_default();
        Ok(Json(json!({ "projects": projects })))
    })
    .await
}

/// The package `igris context resolve --json` prints from the project root,
/// with the sessions peers share.
async fn project_context(State(state): State<AppState>, Path(id): Path<String>) -> Answer {
    blocking(move || {
        let (registry, project) = find(&state, &id)?;
        let mut package = context::resolve(&context::Inputs {
            memory_root: &session::memory_root(&registry, &state.config.registry_path),
            policies_dir: &state.config.policies_dir,
            project: &project,
            cwd: std::path::Path::new(&project.path),
            current_session: None,
            space: registry.space_root(),
            limit: registry.package_limit(),
            registry_path: Some(&state.config.registry_path),
        })?;
        if let Some(shares) = peers::organization_of(&state, &project.id) {
            package.add_organization(&shares);
        }
        let (shared, silent) = peers::shared_sessions(&state, &project.id);
        package.add_peers(&shared, &silent);
        Ok(Json(json!({
            "project": project.id,
            "organization": project.organization,
            "sections": package.sections,
        })))
    })
    .await
}

/// With `node`, the records the peer `node` shares instead.
async fn sessions(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if let Some(node) = params.get("node") {
        if !plain_name(&id) {
            return Failure(StatusCode::NOT_FOUND, format!("no project `{id}`")).into_response();
        }
        let path = format!(
            "/peer/v1/projects/{id}/sessions{}",
            super::relayed_query(&params, &["organization"])
        );
        return peers::forward(
            state,
            node.clone(),
            params.get("session").cloned(),
            "GET",
            path,
            None,
        )
        .await;
    }
    local_sessions(state, id).await.into_response()
}

async fn local_sessions(state: AppState, id: String) -> Answer {
    blocking(move || {
        let (registry, project) = find(&state, &id)?;
        let root = session::memory_root(&registry, &state.config.registry_path);
        let records = session::list(&root, &project.organization, &project.id)?;
        Ok(Json(json!({ "sessions": records })))
    })
    .await
}

async fn one_session(
    State(state): State<AppState>,
    Path((id, session_id)): Path<(String, String)>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if let Some(node) = params.get("node") {
        if !plain_name(&id) || !plain_name(&session_id) {
            return Failure(StatusCode::NOT_FOUND, format!("no session `{session_id}`"))
                .into_response();
        }
        let path = format!(
            "/peer/v1/projects/{id}/sessions/{session_id}{}",
            super::relayed_query(&params, &["organization"])
        );
        return peers::forward(
            state,
            node.clone(),
            params.get("session").cloned(),
            "GET",
            path,
            None,
        )
        .await;
    }
    local_session(state, id, session_id).await.into_response()
}

async fn local_session(state: AppState, id: String, session_id: String) -> Answer {
    blocking(move || {
        let (registry, project) = find(&state, &id)?;
        let missing = || Failure(StatusCode::NOT_FOUND, format!("no session `{session_id}`"));
        if !plain_name(&session_id) {
            return Err(missing());
        }
        let root = session::memory_root(&registry, &state.config.registry_path);
        match session::read(&root, &project.organization, &project.id, &session_id)? {
            Some(record) => Ok(Json(json!(record))),
            None => Err(missing()),
        }
    })
    .await
}

/// A name that cannot leave its folder, nor a peer request's path.
pub(super) fn plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use crate::api::fixture::Fixture;
    use igris::application::session::ActiveSession;
    use igris::domain::session::SessionUpdate;

    #[test]
    fn projects_lists_the_registry() {
        let fixture = Fixture::start("projects", None);
        let (status, body) = fixture.get("/v1/projects");
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["projects"][0]["id"], "app");
        assert_eq!(body["projects"][0]["organization"], "Gurren");
    }

    #[test]
    fn context_is_the_package_of_the_project_root() {
        let fixture = Fixture::start("context", None);
        let (status, body) = fixture.get("/v1/projects/app/context");
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["project"], "app");
        assert_eq!(body["organization"], "Gurren");
        assert!(body["sections"].as_array().is_some_and(|s| !s.is_empty()));
        assert_eq!(fixture.get("/v1/projects/nope/context").0, 404);
    }

    #[test]
    fn sessions_are_listed_and_read() {
        let fixture = Fixture::start("sessions", None);
        let session = ActiveSession::new(
            &fixture.dir.join("memory"),
            &fixture.project(),
            "codex",
            None,
        );
        let record = session
            .save(&SessionUpdate {
                title: Some("Daemon API".to_owned()),
                ..SessionUpdate::default()
            })
            .expect("save");
        let (status, body) = fixture.get("/v1/projects/app/sessions");
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["sessions"][0]["id"], record.id.as_str());
        let (status, body) = fixture.get(&format!("/v1/projects/app/sessions/{}", record.id));
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["title"], "Daemon API");
        assert_eq!(fixture.get("/v1/projects/app/sessions/none").0, 404);
        assert_eq!(fixture.get("/v1/projects/app/sessions/..").0, 404);
    }
}
