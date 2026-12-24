//! API v1: thin translations of HTTP to core operations, one module per
//! resource. The registry is read again on every request, so edits show up
//! at once.

mod admin;
mod doctor;
mod fleet;
mod grants;
mod groups;
pub(crate) use grants::end_trust;
mod jobs;
mod kits;
mod memory;
mod peers;
mod policy;
mod projects;
mod secrets;
mod tasks;
pub(crate) use tasks::{MessageBody, message_answer};
mod workspace;

#[cfg(test)]
pub(crate) mod fixture;

pub(crate) use jobs::{MEMORY_REINDEX, start_job};

pub(crate) use crate::server::{AppState, error};
use axum::Json;
use axum::Router;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use igris::application::registry;
use igris::domain::registry::{Project, Registry};
use serde_json::Value;

pub(crate) fn routes() -> Router<AppState> {
    Router::new()
        .merge(projects::routes())
        .merge(secrets::routes())
        .merge(policy::routes())
        .merge(doctor::routes())
        .merge(jobs::routes())
        .merge(memory::routes())
        .merge(tasks::routes())
        .merge(fleet::routes())
        .merge(peers::routes())
        .merge(admin::routes())
        .merge(grants::routes())
        .merge(groups::routes())
        .merge(workspace::routes())
        .merge(kits::routes())
}

/// The query string a relayed request carries: the values of `keys` the
/// caller sent, encoded again.
pub(crate) fn relayed_query(
    params: &std::collections::HashMap<String, String>,
    keys: &[&str],
) -> String {
    let query: Vec<String> = keys
        .iter()
        .filter_map(|key| {
            params
                .get(*key)
                .map(|value| format!("{key}={}", encode(value)))
        })
        .collect();
    if query.is_empty() {
        String::new()
    } else {
        format!("?{}", query.join("&"))
    }
}

/// Percent-encodes a query value.
pub(crate) fn encode(value: &str) -> String {
    value
        .bytes()
        .map(|byte| {
            if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
                (byte as char).to_string()
            } else {
                format!("%{byte:02X}")
            }
        })
        .collect()
}

/// A failure an endpoint answers with.
pub(crate) struct Failure(pub(crate) StatusCode, pub(crate) String);

impl IntoResponse for Failure {
    fn into_response(self) -> Response {
        error(self.0, &self.1)
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

pub(crate) type Answer = Result<Json<Value>, Failure>;

/// Runs file-bound work off the async workers.
pub(crate) async fn blocking(work: impl FnOnce() -> Answer + Send + 'static) -> Answer {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| Failure::from(format!("request failed: {error}")))?
}

pub(crate) fn load(state: &AppState) -> Result<Option<Registry>, Failure> {
    Ok(registry::load_if_exists(&state.config.registry_path)?)
}

pub(crate) fn find(state: &AppState, id: &str) -> Result<(Registry, Project), Failure> {
    let registry = load(state)?;
    let project = registry
        .as_ref()
        .and_then(|registry| registry.projects.iter().find(|project| project.id == id))
        .cloned();
    match (registry, project) {
        (Some(registry), Some(project)) => Ok((registry, project)),
        _ => Err(Failure(
            StatusCode::NOT_FOUND,
            format!("no registered project `{id}`"),
        )),
    }
}
