//! A group's note board on this node (spec 0014 M2): read and written by
//! the group's tasks, whose MCP servers name themselves with `by`, and by
//! the owner. An agent's request (scoped to an organization) is refused
//! unless `by` is one of the group's tasks here in that organization.

use super::{AppState, error};
use axum::extract::{Path, Query, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use axum::{Json, Router};
use igris::adapters::{board, clock};
use igris::application::registry;
use igris::domain::board::{Entry, Kind};
use igris::domain::task::is_group_name;
use serde::Deserialize;
use serde_json::json;
use std::collections::HashMap;

pub(super) fn routes() -> Router<AppState> {
    Router::new().route("/v1/groups/{group}/notes", get(read).post(write))
}

/// Who may use the board: the owner (no scope), or one of the group's
/// tasks here in the scope's organization. Answers the author name.
fn author(
    state: &AppState,
    group: &str,
    params: &HashMap<String, String>,
) -> Result<String, Response> {
    if !is_group_name(group) {
        return Err(error(StatusCode::BAD_REQUEST, "not a group name"));
    }
    let Some(organization) = params.get("organization") else {
        return Ok(params
            .get("by")
            .map(|by| by.chars().take(120).collect())
            .unwrap_or_else(|| "person".to_owned()));
    };
    let by = params.get("by").ok_or_else(|| {
        error(
            StatusCode::FORBIDDEN,
            "only the group's tasks use its board",
        )
    })?;
    let member = state
        .tasks
        .get(by, Some(organization))
        .is_some_and(|entry| entry.task().group.as_deref() == Some(group));
    if !member {
        return Err(error(
            StatusCode::FORBIDDEN,
            "only the group's tasks use its board",
        ));
    }
    Ok(by.clone())
}

async fn read(
    State(state): State<AppState>,
    Path(group): Path<String>,
    Query(params): Query<HashMap<String, String>>,
) -> Response {
    if let Err(response) = author(&state, &group, &params) {
        return response;
    }
    let entries = board::load(&board::dir(&state.config.registry_path), &group);
    Json(json!({ "group": group, "entries": entries })).into_response()
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Written {
    #[serde(default)]
    kind: Option<Kind>,
    #[serde(default)]
    text: String,
    #[serde(default)]
    areas: Vec<String>,
}

async fn write(
    State(state): State<AppState>,
    Path(group): Path<String>,
    Query(params): Query<HashMap<String, String>>,
    body: axum::body::Bytes,
) -> Response {
    let author = match author(&state, &group, &params) {
        Ok(author) => author,
        Err(response) => return response,
    };
    let written: Written = match serde_json::from_slice(&body) {
        Ok(written) => written,
        Err(problem) => {
            return error(StatusCode::BAD_REQUEST, &format!("invalid note: {problem}"));
        }
    };
    let registry_path = state.config.registry_path.clone();
    let answer = tokio::task::spawn_blocking(move || {
        let node = registry::load_if_exists(&registry_path)
            .ok()
            .flatten()
            .map(|registry| super::fleet::node_id(&registry))
            .unwrap_or_else(|| "here".to_owned());
        let now = clock::now();
        let id = format!(
            "{node}-{}-{:04x}",
            now.replace([':', '-'], ""),
            clock::random_u16()
        );
        let kind = written.kind.unwrap_or(if written.areas.is_empty() {
            Kind::Note
        } else {
            Kind::Claim
        });
        let author = author.replace(
            |character: char| {
                !character.is_ascii_alphanumeric() && !matches!(character, '-' | '_' | '.' | ':')
            },
            "_",
        );
        let entry = Entry::new(
            &id,
            &node,
            &author,
            &now,
            kind,
            &written.text,
            &written.areas,
        )
        .map_err(|message| error(StatusCode::BAD_REQUEST, &message))?;
        board::add(&board::dir(&registry_path), &group, entry.clone())
            .map_err(|message| error(StatusCode::CONFLICT, &message))?;
        // Shared with the group's other nodes now, not at the next round.
        crate::groups::wake(&group);
        let _ = crate::groups::exchange(&registry_path, &group);
        Ok::<_, Response>(entry)
    })
    .await;
    match answer {
        Ok(Ok(entry)) => (StatusCode::CREATED, Json(entry)).into_response(),
        Ok(Err(response)) => response,
        Err(problem) => error(StatusCode::INTERNAL_SERVER_ERROR, &problem.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixture::Fixture;
    use crate::peer::testing::serve_state;
    use crate::peer::{Identity, PeerState};
    use crate::tasks::testing::{fake, scratch};
    use igris::adapters::board;
    use igris::domain::board::{Entry, Kind};
    use std::fs::OpenOptions;
    use std::io::Write as _;
    use std::sync::Arc;

    #[test]
    fn a_board_reaches_the_node_a_task_of_the_group_was_launched_on_and_back() {
        let fixture = Fixture::start("groups", None);
        let local = Identity::create(&fixture.dir.join("node"), "m").expect("identity");
        let peers = format!(
            "[[peers]]\nid = \"m\"\naddress = \"127.0.0.1:1\"\nfingerprint = \"{}\"\n[[peers.grants]]\norganization = \"acme\"\ncapabilities = [\"tasks\"]\n",
            local.fingerprint()
        );
        let (cloud, _) = scratch("groups-cloud", &peers);
        let cloud_identity = Identity::create(&cloud.dir.join("node"), "cloud").expect("identity");
        let mut executor = fake(
            &cloud.dir,
            "echo done",
            "echo done",
            igris::domain::task::Output::Text,
        );
        executor.harness = "fake".to_owned();
        let tasks = crate::tasks::Tasks::open(cloud.dir.join("tasks"), cloud.dir.join("signals"))
            .expect("tasks");
        let cloud_registry = cloud.dir.join("registry.toml");
        let state = PeerState::new(
            cloud_registry.clone(),
            "cloud".to_owned(),
            cloud.dir.join("node/audit.log"),
            Some(Arc::new(tasks)),
            vec![executor],
        );
        let (address, shutdown, handle) = serve_state(&cloud_identity, &cloud_registry, state);
        let mut registry = OpenOptions::new()
            .append(true)
            .open(fixture.dir.join("registry.toml"))
            .expect("registry");
        write!(
            registry,
            "[[peers]]\nid = \"cloud\"\naddress = \"{address}\"\nfingerprint = \"{}\"\n",
            cloud_identity.fingerprint(),
        )
        .expect("peers");
        drop(registry);
        let home_registry = fixture.dir.join("registry.toml");
        let home_board = board::dir(&home_registry);
        let cloud_board = board::dir(&cloud_registry);

        // Before any task of the group runs there, the peer shares nothing.
        assert!(!crate::groups::exchange(&home_registry, "g1"));
        let body =
            r#"{"harness":"fake","project":"app","title":"Build","instruction":"go","group":"g1"}"#;
        let (status, task) = fixture.call("POST", "/v1/tasks?node=cloud", Some(body));
        assert_eq!(status, 201, "{task}");
        assert_eq!(board::members(&home_board, "g1"), ["cloud"]);
        assert_eq!(board::kept_in_step(&home_board), ["g1"]);

        // The owner writes here; the note is on the peer's board at once.
        let (status, note) = fixture.call(
            "POST",
            "/v1/groups/g1/notes",
            Some(r#"{"text":"use the v2 schema"}"#),
        );
        assert_eq!(status, 201, "{note}");
        assert_eq!(note["kind"], "note");
        assert_eq!(note["node"], "m");
        let on_cloud = board::load(&cloud_board, "g1");
        assert_eq!(on_cloud.len(), 1, "{on_cloud:?}");
        assert_eq!(on_cloud[0].text, "use the v2 schema");

        // A claim written by the peer's task comes back at the next exchange.
        let claim = Entry::new(
            "cloud-1",
            "cloud",
            "t-cloud",
            "2026-12-24T00:00:00Z",
            Kind::Claim,
            "",
            &["src/schema.rs".to_owned()],
        )
        .expect("claim");
        board::add(&cloud_board, "g1", claim).expect("add");
        crate::groups::exchange(&home_registry, "g1");
        let (status, read) = fixture.get("/v1/groups/g1/notes");
        assert_eq!(status, 200, "{read}");
        let entries = read["entries"].as_array().expect("entries");
        assert_eq!(entries.len(), 2, "{read}");
        assert!(
            entries
                .iter()
                .any(|entry| entry["areas"][0] == "src/schema.rs")
        );

        // Another group: nothing launched there, the peer shares nothing.
        board::add_member(&home_board, "g2", "cloud").expect("member");
        board::add(
            &cloud_board,
            "g2",
            Entry::new(
                "cloud-2",
                "cloud",
                "t",
                "2026-12-24T00:00:01Z",
                Kind::Note,
                "secret plan",
                &[],
            )
            .expect("note"),
        )
        .expect("add");
        crate::groups::exchange(&home_registry, "g2");
        assert!(board::load(&home_board, "g2").is_empty());

        // An agent uses the board only as one of the group's tasks.
        let (status, _) = fixture.get("/v1/groups/g1/notes?organization=Gurren&by=t-nope");
        assert_eq!(status, 403);
        let (status, _) = fixture.get("/v1/groups/g1/notes?organization=Gurren");
        assert_eq!(status, 403);
        assert_eq!(fixture.get("/v1/groups/bad%20name/notes").0, 400);
        let (status, _) = fixture.call("POST", "/v1/groups/g1/notes", Some(r#"{"text":""}"#));
        assert_eq!(status, 400, "a note needs text");

        shutdown.notify_one();
        handle.join().expect("join");
    }
}
