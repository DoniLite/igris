//! Memory search.

use super::{Answer, AppState, Failure, blocking, load};
use axum::Json;
use axum::Router;
use axum::extract::{Query, State};
use axum::http::StatusCode;
use axum::routing::get;
use igris::application::memory;
use serde_json::json;
use std::collections::HashMap;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/v1/memory/search", get(search))
}

/// Search over every scope, or one organization's and the shared scope.
async fn search(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Answer {
    let query = params.get("q").cloned().unwrap_or_default();
    if query.trim().is_empty() {
        return Err(Failure(StatusCode::BAD_REQUEST, "q is required".to_owned()));
    }
    let limit = match params.get("limit") {
        Some(limit) => limit
            .parse::<usize>()
            .ok()
            .filter(|limit| *limit > 0)
            .ok_or_else(|| Failure(StatusCode::BAD_REQUEST, format!("invalid limit `{limit}`")))?,
        None => memory::DEFAULT_LIMIT,
    };
    let scopes = params
        .get("organization")
        .map(|org| memory::scopes_for(org));
    blocking(move || {
        let Some(registry) = load(&state)? else {
            return Ok(Json(json!({ "hits": [] })));
        };
        let hits = memory::search(
            &registry,
            &state.config.registry_path,
            &query,
            scopes.as_deref(),
            limit,
        )?;
        Ok(Json(json!({ "hits": hits })))
    })
    .await
}

#[cfg(test)]
mod tests {
    use crate::api::fixture::Fixture;
    use igris::application::session::ActiveSession;
    use igris::domain::session::SessionUpdate;
    use serde_json::Value;
    use std::thread;

    fn wait_for_job(fixture: &Fixture, id: &str) -> Value {
        for _ in 0..500 {
            let (status, body) = fixture.get(&format!("/v1/jobs/{id}"));
            assert_eq!(status, 200, "{body}");
            if !matches!(body["status"].as_str(), Some("queued" | "running")) {
                return body;
            }
            thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("job {id} did not finish");
    }

    #[test]
    fn a_reindex_job_makes_records_and_decisions_searchable() {
        let fixture = Fixture::start("reindex", None);
        let session = ActiveSession::new(
            &fixture.dir.join("memory"),
            &fixture.project(),
            "codex",
            None,
        );
        session
            .save(&SessionUpdate {
                title: Some("Search slice".to_owned()),
                decisions: vec!["Scope hits by organization".to_owned()],
                ..SessionUpdate::default()
            })
            .expect("save");
        let (status, job) = fixture.call("POST", "/v1/jobs", Some(r#"{"kind":"memory-reindex"}"#));
        assert_eq!(status, 202, "{job}");
        let id = job["id"].as_str().expect("id").to_owned();
        let done = wait_for_job(&fixture, &id);
        assert_eq!(done["status"], "succeeded", "{done}");
        assert_eq!(done["result"]["added"], 2, "{done}");
        assert!(done["log"].as_array().is_some_and(|log| !log.is_empty()));
        let (status, jobs) = fixture.get("/v1/jobs");
        assert_eq!(status, 200);
        assert_eq!(jobs["jobs"][0]["id"], id.as_str());

        let (status, found) = fixture.get("/v1/memory/search?q=organization");
        assert_eq!(status, 200, "{found}");
        assert_eq!(found["hits"][0]["kind"], "session");
        assert_eq!(found["hits"][0]["title"], "Search slice");
        let (_, found) = fixture.get("/v1/memory/search?q=rebuilt&organization=Gurren");
        assert_eq!(found["hits"][0]["title"], "Derived index");
        let (_, found) = fixture.get("/v1/memory/search?q=organization&organization=OBAAS");
        assert_eq!(found["hits"].as_array().map(Vec::len), Some(0), "{found}");
    }

    #[test]
    fn job_and_search_requests_are_checked() {
        let fixture = Fixture::start("job-errors", None);
        assert_eq!(
            fixture
                .call("POST", "/v1/jobs", Some(r#"{"kind":"nope"}"#))
                .0,
            400
        );
        assert_eq!(fixture.call("POST", "/v1/jobs", Some("{}")).0, 400);
        assert_eq!(fixture.get("/v1/jobs/job-99").0, 404);
        assert_eq!(fixture.call("DELETE", "/v1/jobs/job-99", None).0, 404);
        assert_eq!(fixture.get("/v1/memory/search").0, 400);
        assert_eq!(fixture.get("/v1/memory/search?q=x&limit=0").0, 400);
    }
}
