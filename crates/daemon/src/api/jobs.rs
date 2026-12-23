//! Background jobs.

use super::{Answer, AppState, Failure, error};
use crate::jobs::{Started, Work};
use axum::Json;
use axum::Router;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use igris::application::{memory, registry};
use serde::Deserialize;
use serde_json::{Value, json};

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/jobs", get(list_jobs).post(create_job))
        .route("/v1/jobs/{id}", get(one_job).delete(cancel_job))
}

/// The job kind that brings the memory index up to date.
pub(crate) const MEMORY_REINDEX: &str = "memory-reindex";
const JOB_KINDS: &[&str] = &[MEMORY_REINDEX];

/// Starts a job of `kind`; the existing one when that kind already runs.
pub(crate) fn start_job(state: &AppState, kind: &str) -> Result<Started, String> {
    let work: Work = match kind {
        MEMORY_REINDEX => {
            let registry_path = state.config.registry_path.clone();
            Box::new(move |job| {
                let registry = registry::load(&registry_path)?;
                let summary = memory::reindex(
                    &registry,
                    &registry_path,
                    &|| job.cancelled(),
                    &mut |line| job.log(line),
                )?;
                Ok(json!(summary))
            })
        }
        _ => return Err(format!("unknown job kind `{kind}`")),
    };
    state.jobs.start(kind, work)
}

async fn list_jobs(State(state): State<AppState>) -> Answer {
    let jobs: Vec<Value> = state
        .jobs
        .list()
        .iter()
        .map(|job| job.describe(false))
        .collect();
    Ok(Json(json!({ "jobs": jobs })))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct JobRequest {
    kind: String,
}

async fn create_job(State(state): State<AppState>, body: axum::body::Bytes) -> Response {
    let request: JobRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(problem) => {
            return error(
                StatusCode::BAD_REQUEST,
                &format!("invalid request: {problem}"),
            );
        }
    };
    if !JOB_KINDS.contains(&request.kind.as_str()) {
        return error(
            StatusCode::BAD_REQUEST,
            &format!(
                "unknown job kind `{}`; known: {}",
                request.kind,
                JOB_KINDS.join(", ")
            ),
        );
    }
    match start_job(&state, &request.kind) {
        Ok(Started::New(job)) => (StatusCode::ACCEPTED, Json(job.describe(false))).into_response(),
        Ok(Started::Existing(job)) => {
            (StatusCode::CONFLICT, Json(job.describe(false))).into_response()
        }
        Err(message) => error(StatusCode::INTERNAL_SERVER_ERROR, &message),
    }
}

async fn one_job(State(state): State<AppState>, Path(id): Path<String>) -> Answer {
    state
        .jobs
        .get(&id)
        .map(|job| Json(job.describe(true)))
        .ok_or_else(|| Failure(StatusCode::NOT_FOUND, format!("no job `{id}`")))
}

async fn cancel_job(State(state): State<AppState>, Path(id): Path<String>) -> Answer {
    state
        .jobs
        .cancel(&id)
        .map(|job| Json(job.describe(false)))
        .ok_or_else(|| Failure(StatusCode::NOT_FOUND, format!("no job `{id}`")))
}
