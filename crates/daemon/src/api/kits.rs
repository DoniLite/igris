//! Kits on this machine (spec 0009): the inventory for a caller's folder,
//! and calls, run here with the kit's environment.

use super::{Answer, AppState, Failure, blocking, load};
use axum::Json;
use axum::Router;
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::routing::{get, post};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::path::PathBuf;

pub(super) fn routes() -> Router<AppState> {
    Router::new()
        .route("/v1/kits", get(list))
        .route("/v1/kits/{name}/call", post(call))
}

/// The workspace's kits, and those of the registered project holding
/// `cwd`, when given.
async fn list(
    State(state): State<AppState>,
    Query(params): Query<HashMap<String, String>>,
) -> Answer {
    blocking(move || {
        let registry = load(&state)?;
        let workspace = registry
            .as_ref()
            .and_then(|registry| registry.space_root().map(PathBuf::from));
        let checkout = params.get("cwd").and_then(|cwd| {
            registry
                .as_ref()?
                .project_containing(cwd)
                .map(|project| PathBuf::from(&project.path))
        });
        let kits = igris::application::kits::list(workspace.as_deref(), checkout.as_deref());
        Ok(Json(json!({ "kits": kits })))
    })
    .await
}

#[derive(Deserialize)]
struct CallRequest {
    function: String,
    #[serde(default = "empty")]
    arguments: Value,
    /// The caller's working folder: inside a registered project, or the
    /// workspace's kits only.
    cwd: String,
    #[serde(default)]
    chain: String,
}

fn empty() -> Value {
    json!({})
}

async fn call(
    State(state): State<AppState>,
    Path(name): Path<String>,
    body: axum::body::Bytes,
) -> Answer {
    if !igris::domain::peer::is_plain_name(&name) {
        return Err(Failure(StatusCode::NOT_FOUND, format!("no kit `{name}`")));
    }
    let request: CallRequest = serde_json::from_slice(&body)
        .map_err(|problem| Failure(StatusCode::BAD_REQUEST, format!("invalid call: {problem}")))?;
    blocking(move || {
        let answer = daemon_kits::invoke(
            &state.config.registry_path,
            &name,
            &request.function,
            &request.arguments,
            std::path::Path::new(&request.cwd),
            &request.chain,
        )
        .map_err(|message| Failure(StatusCode::UNPROCESSABLE_ENTITY, message))?;
        Ok(Json(
            serde_json::to_value(answer).map_err(|error| error.to_string())?,
        ))
    })
    .await
}

use crate::kits as daemon_kits;

#[cfg(test)]
mod tests {
    use crate::api::fixture::Fixture;
    use serde_json::json;
    use std::fs;

    /// A project kit `echo` in the fixture's checkout whose function prints
    /// a greeting with its argument.
    fn project_kit(fixture: &Fixture) -> std::path::PathBuf {
        project_kit_with(fixture, "echo", "")
    }

    fn project_kit_with(fixture: &Fixture, name: &str, extra: &str) -> std::path::PathBuf {
        let dir = fixture.dir.join(format!("app/.igris/kits/{name}"));
        fs::create_dir_all(&dir).expect("kit");
        let run = if cfg!(windows) {
            fs::write(
                dir.join("main.ps1"),
                "$i = [Console]::In.ReadToEnd(); \"hello $i\"",
            )
            .expect("script");
            r#"["powershell", "-NoProfile", "-ExecutionPolicy", "Bypass", "-File", "{kit}/main.ps1"]"#
        } else {
            fs::write(dir.join("main.sh"), "printf 'hello '; cat").expect("script");
            r#"["sh", "{kit}/main.sh"]"#
        };
        fs::write(
            dir.join("kit.toml"),
            format!("type = \"kit\"\nschema = 1\nname = \"{name}\"\nversion = \"0.1.0\"\n{extra}[runtime]\nkind = \"none\"\n[[functions]]\nname = \"say\"\nrun = {run}\nparameters = {{ type = \"object\", properties = {{ text = {{ type = \"string\" }} }} }}\n"),
        )
        .expect("manifest");
        dir
    }

    #[test]
    fn a_project_kit_runs_through_the_api_only_once_accepted() {
        let fixture = Fixture::start("kits", None);
        let dir = project_kit(&fixture);
        let cwd = fixture.dir.join("app").display().to_string();
        let (status, listed) = fixture.get(&format!("/v1/kits?cwd={}", cwd.replace('\\', "/")));
        assert_eq!(status, 200, "{listed}");
        assert_eq!(listed["kits"][0]["name"], "echo", "{listed}");
        let body = json!({"function": "say", "arguments": {"text": "kit"}, "cwd": cwd}).to_string();
        let (status, refused) = fixture.call("POST", "/v1/kits/echo/call", Some(&body));
        assert_eq!(status, 422, "{refused}");
        assert!(
            refused.to_string().contains("igris kit accept echo"),
            "{refused}"
        );

        let registry_path = fixture.dir.join("registry.toml");
        let registry = igris::application::registry::load(&registry_path).expect("registry");
        let digest = igris::application::kits::digest(&dir).expect("digest");
        igris::application::kits::accept(
            &igris::application::kits::accepted_path(&registry_path),
            std::path::Path::new(&registry.projects[0].path),
            "echo",
            &digest,
        )
        .expect("accept");
        let (status, answer) = fixture.call("POST", "/v1/kits/echo/call", Some(&body));
        assert_eq!(status, 200, "{answer}");
        assert_eq!(answer["exit_code"], 0, "{answer}");
        assert!(
            answer["output"].as_str().unwrap_or("").contains("hello"),
            "{answer}"
        );

        // A changed kit is a new version, refused until accepted again.
        fs::write(dir.join("extra.txt"), "x").expect("change");
        let (status, _) = fixture.call("POST", "/v1/kits/echo/call", Some(&body));
        assert_eq!(status, 422);
    }

    #[test]
    fn a_kit_is_refused_to_other_organizations_and_to_undeclared_callers() {
        let fixture = Fixture::start("kits-limits", None);
        let registry_path = fixture.dir.join("registry.toml");
        let registry = igris::application::registry::load(&registry_path).expect("registry");
        let checkout = std::path::Path::new(&registry.projects[0].path).to_path_buf();
        let accepted = igris::application::kits::accepted_path(&registry_path);
        for (name, extra) in [("other", "organizations = [\"Other\"]\n"), ("echo", "")] {
            let dir = project_kit_with(&fixture, name, extra);
            let digest = igris::application::kits::digest(&dir).expect("digest");
            igris::application::kits::accept(&accepted, &checkout, name, &digest).expect("accept");
        }
        let cwd = fixture.dir.join("app").display().to_string();
        let body = json!({"function": "say", "cwd": cwd}).to_string();
        let (status, refused) = fixture.call("POST", "/v1/kits/other/call", Some(&body));
        assert_eq!(status, 422, "{refused}");
        assert!(
            refused.to_string().contains("organization Gurren"),
            "{refused}"
        );

        // `echo` called from `other`, which does not declare it.
        let chained = json!({"function": "say", "cwd": cwd, "chain": "other"}).to_string();
        let (status, refused) = fixture.call("POST", "/v1/kits/echo/call", Some(&chained));
        assert_eq!(status, 422, "{refused}");
        assert!(refused.to_string().contains("uses.kits"), "{refused}");
        let looped = json!({"function": "say", "cwd": cwd, "chain": "echo"}).to_string();
        let (status, refused) = fixture.call("POST", "/v1/kits/echo/call", Some(&looped));
        assert_eq!(status, 422, "{refused}");
        assert!(
            refused.to_string().contains("already in this call chain"),
            "{refused}"
        );
    }
}
