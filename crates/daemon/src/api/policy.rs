//! Policy decisions on the actions of one tool call.

use super::{Answer, AppState, Failure, blocking, load};
use axum::Json;
use axum::Router;
use axum::extract::State;
use axum::http::StatusCode;
use axum::routing::post;
use igris::application::policy;
use igris::domain::policy::{Action, Decision};
use serde::Deserialize;
use serde_json::json;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/v1/decide", post(decide))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecideRequest {
    cwd: String,
    actions: Vec<RequestedAction>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase", deny_unknown_fields)]
enum RequestedAction {
    Read(String),
    Write(String),
    Command(String),
}

/// The policy decision on the actions of one tool call: what hooks get.
async fn decide(State(state): State<AppState>, body: axum::body::Bytes) -> Answer {
    let request: DecideRequest = serde_json::from_slice(&body)
        .map_err(|error| Failure(StatusCode::BAD_REQUEST, format!("invalid request: {error}")))?;
    blocking(move || {
        let Some(registry) = load(&state)? else {
            return Ok(Json(json!({ "decision": "no_objection" })));
        };
        let actions: Vec<Action<'_>> = request
            .actions
            .iter()
            .map(|action| match action {
                RequestedAction::Read(path) => Action::Read(path),
                RequestedAction::Write(path) => Action::Write(path),
                RequestedAction::Command(command) => Action::Command(command),
            })
            .collect();
        let decision = policy::decide_all(
            &registry,
            &state.config.policies_dir,
            &request.cwd,
            None,
            &actions,
        )?;
        Ok(Json(match decision {
            Decision::NoObjection => json!({ "decision": "no_objection" }),
            Decision::Ask(reason) => json!({ "decision": "ask", "reason": reason }),
            Decision::Deny(reason) => json!({ "decision": "deny", "reason": reason }),
        }))
    })
    .await
}

#[cfg(test)]
mod tests {
    use crate::api::fixture::Fixture;
    use serde_json::json;

    #[test]
    fn decide_applies_the_working_context_policy() {
        let fixture = Fixture::start("decide", None);
        let cwd = fixture.project().path;
        let ask = json!({"cwd": cwd, "actions": [{"read": "src/main.rs"}, {"command": "git push origin"}]});
        let (status, body) = fixture.call("POST", "/v1/decide", Some(&ask.to_string()));
        assert_eq!(status, 200, "{body}");
        assert_eq!(body["decision"], "ask");
        let deny = json!({"cwd": cwd, "actions": [{"command": "git push"}, {"write": ".env"}]});
        assert_eq!(
            fixture
                .call("POST", "/v1/decide", Some(&deny.to_string()))
                .1["decision"],
            "deny"
        );
        let fine = json!({"cwd": cwd, "actions": [{"read": "README.md"}]});
        assert_eq!(
            fixture
                .call("POST", "/v1/decide", Some(&fine.to_string()))
                .1["decision"],
            "no_objection"
        );
        assert_eq!(
            fixture.call("POST", "/v1/decide", Some("{\"cwd\": 1}")).0,
            400
        );
    }
}
