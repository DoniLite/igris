//! Local secrets (spec 0012 S3): create, list, and remove this node's
//! secrets from the loopback API. Write-only: no answer ever carries a
//! value. Never served on the peer listener.

use super::{Answer, AppState, Failure, blocking, load};
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use igris::application::secrets;
use igris::domain::registry::Registry;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;
use std::path::PathBuf;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/secrets", get(list))
        .route("/v1/secrets/{id}", post(set).delete(remove))
        // A value is at most 1 KB: a body is never much more.
        .layer(axum::extract::DefaultBodyLimit::max(16 * 1024))
}

/// A value to keep; `scope`, `env`, and `description` describe a new
/// secret. Nothing else is accepted.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SetBody {
    value: String,
    #[serde(default)]
    scope: Option<String>,
    #[serde(default)]
    env: Option<String>,
    #[serde(default)]
    description: Option<String>,
}

/// The workspace and this machine's state, or a plain refusal without a
/// workspace.
fn places(registry: &Option<Registry>, state: &AppState) -> Result<(PathBuf, PathBuf), Failure> {
    let root = registry
        .as_ref()
        .and_then(Registry::space_root)
        .filter(|root| root.join(igris::domain::space::MARKER).is_file())
        .ok_or_else(|| {
            Failure(
                StatusCode::CONFLICT,
                "this node has no workspace (or it is gone): run `igris space start` first"
                    .to_owned(),
            )
        })?;
    Ok((root.to_path_buf(), state.config.state_dir.clone()))
}

async fn set(
    State(state): State<AppState>,
    Path(id): Path<String>,
    body: axum::body::Bytes,
) -> Response {
    // The body holds a value: a parse error names the problem, never the
    // text it read.
    let Ok(request) = serde_json::from_slice::<SetBody>(&body) else {
        return Failure(
            StatusCode::BAD_REQUEST,
            "invalid request: give `value`, and for a new secret `env`, `scope`, `description`; nothing else".to_owned(),
        )
        .into_response();
    };
    let answer = blocking(move || {
        let registry = load(&state)?;
        let (root, machine_state) = places(&registry, &state)?;
        let machine = registry
            .as_ref()
            .map(|registry| registry.machine.id.clone())
            .unwrap_or_default();
        let wanted = secrets::Description {
            id: id.clone(),
            scope: request.scope,
            env: request.env,
            description: request.description,
        };
        let kept = secrets::set(
            &root,
            &machine_state,
            state.config.keystore.as_ref(),
            &wanted,
            &request.value,
            &machine,
        )
        .map_err(|message| {
            // Whatever a refusal says, it never carries the value.
            let hide = igris::domain::redact::Redactor::new(&[(
                "value".to_owned(),
                request.value.clone(),
            )]);
            Failure(StatusCode::BAD_REQUEST, hide.redact(&message))
        })?;
        Ok(Json(json!({
            "id": id,
            "store": kept.store,
            "described": kept.described,
            "commit": kept.commit,
        })))
    })
    .await;
    match answer {
        Ok(body) => (StatusCode::CREATED, body).into_response(),
        Err(failure) => failure.into_response(),
    }
}

/// The secrets the workspace describes and whether this node holds each
/// value; never a value.
async fn list(State(state): State<AppState>) -> Answer {
    blocking(move || {
        let registry = load(&state)?;
        let (root, machine_state) = places(&registry, &state)?;
        let listed = secrets::list(&root, &machine_state, state.config.keystore.as_ref())?;
        Ok(Json(json!({ "secrets": listed })))
    })
    .await
}

/// Deletes this node's value; `?description=true` also removes and commits
/// its workspace file.
async fn remove(
    State(state): State<AppState>,
    Path(id): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Answer {
    let description = params
        .get("description")
        .is_some_and(|value| value == "true");
    blocking(move || {
        let registry = load(&state)?;
        let (root, machine_state) = places(&registry, &state)?;
        let machine = registry
            .as_ref()
            .map(|registry| registry.machine.id.clone())
            .unwrap_or_default();
        let commit = secrets::remove(
            &root,
            &machine_state,
            state.config.keystore.as_ref(),
            &id,
            description,
            &machine,
        )
        .map_err(|message| Failure(StatusCode::BAD_REQUEST, message))?;
        Ok(Json(json!({ "id": id, "removed": true, "commit": commit })))
    })
    .await
}

#[cfg(test)]
mod tests {
    use crate::api::fixture::Fixture;
    use serde_json::json;
    use std::fs;

    const VALUE: &str = "c00l1fy-api-v4lue-n0t-real";

    /// The fixture's registry with a workspace that describes `app` as a
    /// project of the organization Gurren.
    fn with_workspace(fixture: &Fixture) -> std::path::PathBuf {
        let space = fixture.dir.join("space");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        fs::create_dir_all(space.join("organizations")).expect("orgs");
        fs::write(
            space.join("organizations/Gurren.toml"),
            "type = \"organization\"\nschema = 1\nid = \"Gurren\"\n",
        )
        .expect("org");
        fs::write(
            space.join("organizations/app.toml"),
            "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"r\"\norganization = \"Gurren\"\n",
        )
        .expect("project");
        igris::application::space::check(&space).expect("check");
        igris::application::space_sync::init_repo(&space).expect("git");
        let registry = fixture.dir.join("registry.toml");
        let mut text = fs::read_to_string(&registry).expect("registry");
        text.push_str(&format!(
            "[workspace]\npath = \"{}\"\n",
            space.display().to_string().replace('\\', "/")
        ));
        fs::write(&registry, text).expect("registry");
        space
    }

    #[test]
    fn a_secret_set_through_the_api_is_listed_and_given_but_never_returned() {
        let fixture = Fixture::start("secrets", None);
        let space = with_workspace(&fixture);
        let body = json!({"value": VALUE, "scope": "organization:Gurren", "env": "COOLIFY_TOKEN", "description": "Coolify"});
        let mut answers = Vec::new();
        let (status, created) = fixture.call(
            "POST",
            "/v1/secrets/gurren.coolify",
            Some(&body.to_string()),
        );
        assert_eq!(status, 201, "{created}");
        assert_eq!(created["id"], "gurren.coolify");
        assert_eq!(created["store"], "os");
        answers.push(created);
        let (status, listed) = fixture.get("/v1/secrets");
        assert_eq!(status, 200, "{listed}");
        assert_eq!(listed["secrets"][0]["id"], "gurren.coolify");
        assert_eq!(listed["secrets"][0]["state"], "present");
        answers.push(listed);
        // Replacing keeps the description and agrees to it again.
        let (status, replaced) = fixture.call(
            "POST",
            "/v1/secrets/gurren.coolify",
            Some(&json!({"value": VALUE}).to_string()),
        );
        assert_eq!(status, 201, "{replaced}");
        answers.push(replaced);
        // Refusals never echo the value.
        let (status, refused) = fixture.call(
            "POST",
            "/v1/secrets/other.key",
            Some(&json!({"value": VALUE, "env": "OTHER", "description": VALUE}).to_string()),
        );
        assert_eq!(status, 400, "{refused}");
        answers.push(refused);
        let (status, unknown) = fixture.call(
            "POST",
            "/v1/secrets/x.y",
            Some(&json!({"value": VALUE, "env": "X", "extra": 1}).to_string()),
        );
        assert_eq!(status, 400, "{unknown}");
        answers.push(unknown);
        for answer in &answers {
            assert!(!answer.to_string().contains(VALUE), "{answer}");
        }

        let registry =
            igris::application::registry::load(&fixture.dir.join("registry.toml")).expect("load");
        let project = registry.projects[0].clone();
        let gift = igris::application::secrets::for_project(
            &space,
            &fixture.dir.join("state"),
            fixture.keystore.as_ref(),
            &project,
        )
        .expect("gift");
        assert_eq!(gift.given.len(), 1);
        assert_eq!(gift.given[0].value, VALUE);

        let (status, removed) = fixture.call(
            "DELETE",
            "/v1/secrets/gurren.coolify?description=true",
            None,
        );
        assert_eq!(status, 200, "{removed}");
        assert_eq!(fixture.get("/v1/secrets").1["secrets"], json!([]));
        assert!(fixture.keystore_is_empty());
    }

    #[test]
    fn a_value_sent_as_the_id_is_refused_without_coming_back() {
        let fixture = Fixture::start("secrets-id", None);
        with_workspace(&fixture);
        let path = format!("/v1/secrets/{VALUE}");
        let body = json!({"value": VALUE, "env": "X"}).to_string();
        let (status, answer) = fixture.call("POST", &path, Some(&body));
        assert_eq!(status, 400, "{answer}");
        assert!(!answer.to_string().contains(VALUE), "{answer}");
        assert!(fixture.keystore_is_empty());
        let big = json!({"value": "x".repeat(64 * 1024), "env": "X"}).to_string();
        // The server answers 413 without reading the whole body; some
        // systems (macOS) then reset the connection before the client reads
        // the answer. Either way the body is refused.
        match crate::client::request(
            fixture.port(),
            "POST",
            "/v1/secrets/a.b",
            Some(crate::api::fixture::TOKEN),
            Some(&big),
        ) {
            Ok((status, _)) => assert_eq!(status, 413),
            Err(error) => assert!(
                ["reset", "broken pipe", "aborted"]
                    .iter()
                    .any(|cut| error.to_lowercase().contains(cut)),
                "{error}"
            ),
        }
        assert!(fixture.keystore_is_empty());
    }

    #[test]
    fn a_custom_state_folder_is_used_by_the_secrets_endpoints() {
        let fixture = Fixture::start_in("secrets-state", "custom-state", None);
        let space = with_workspace(&fixture);
        let body = json!({"value": VALUE, "scope": "organization:Gurren", "env": "COOLIFY_TOKEN"});
        let (status, created) = fixture.call(
            "POST",
            "/v1/secrets/gurren.coolify",
            Some(&body.to_string()),
        );
        assert_eq!(status, 201, "{created}");
        assert!(
            fixture
                .dir
                .join("custom-state/secrets/index.toml")
                .is_file()
        );
        assert!(!fixture.dir.join("state/secrets/index.toml").exists());
        let (status, listed) = fixture.get("/v1/secrets");
        assert_eq!(status, 200, "{listed}");
        assert_eq!(listed["secrets"][0]["state"], "present");
        let registry =
            igris::application::registry::load(&fixture.dir.join("registry.toml")).expect("load");
        let gift = igris::application::secrets::for_project(
            &space,
            &fixture.dir.join("custom-state"),
            fixture.keystore.as_ref(),
            &registry.projects[0],
        )
        .expect("gift");
        assert_eq!(gift.given.len(), 1, "the CLI state sees the value");
        assert_eq!(gift.given[0].value, VALUE);
        assert!(
            igris::application::secrets::for_project(
                &space,
                &fixture.dir.join("state"),
                fixture.keystore.as_ref(),
                &registry.projects[0],
            )
            .expect("gift")
            .given
            .is_empty(),
            "the default state sees nothing"
        );
    }

    #[test]
    fn a_workspace_that_is_gone_is_refused_plainly() {
        let fixture = Fixture::start("secrets-gone", None);
        let space = with_workspace(&fixture);
        fs::remove_dir_all(&space).expect("remove");
        let (status, body) = fixture.get("/v1/secrets");
        assert_eq!(status, 409, "{body}");
        let deleted = fixture.call("DELETE", "/v1/secrets/a.b?description=true", None);
        assert_eq!(deleted.0, 409, "{}", deleted.1);
    }

    #[test]
    fn without_a_workspace_secrets_are_refused_plainly() {
        let fixture = Fixture::start("secrets-none", None);
        let (status, body) = fixture.call(
            "POST",
            "/v1/secrets/a.b",
            Some(&json!({"value": VALUE, "env": "A"}).to_string()),
        );
        assert_eq!(status, 409, "{body}");
        assert_eq!(fixture.get("/v1/secrets").0, 409);
    }
}
