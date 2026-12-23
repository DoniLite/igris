//! The doctor report the CLI hands the daemon.

use super::{Answer, AppState, Failure, blocking};
use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::get;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/v1/doctor", get(doctor))
}

async fn doctor(State(state): State<AppState>) -> Answer {
    let Some(check) = state.config.doctor.clone() else {
        return Err(Failure(
            StatusCode::NOT_IMPLEMENTED,
            "this daemon has no doctor".to_owned(),
        ));
    };
    blocking(move || Ok(Json(check()?))).await
}

#[cfg(test)]
mod tests {
    use crate::api::fixture::Fixture;
    use crate::server::Doctor;
    use serde_json::json;
    use std::sync::Arc;

    #[test]
    fn doctor_answers_with_the_report_it_was_given() {
        let fixture = Fixture::start("no-doctor", None);
        assert_eq!(fixture.get("/v1/doctor").0, 501);
        drop(fixture);
        let doctor: Doctor = Arc::new(|| Ok(json!({"problems": 0, "findings": []})));
        let fixture = Fixture::start("doctor", Some(doctor));
        let (status, body) = fixture.get("/v1/doctor");
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["problems"], 0);
    }
}
