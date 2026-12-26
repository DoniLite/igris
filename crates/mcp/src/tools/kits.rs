//! Kit tools (spec 0009): the kits this project may call, and calls,
//! run by this machine's daemon with each kit's own environment.

use super::tasks::encode;
use crate::Server;
use serde_json::{Value, json};

/// The kit tools, as `tools/list` describes them.
pub(crate) fn tools() -> Vec<Value> {
    vec![
        json!({"name":"igris_kit_list","description":"List the kits you can call here: the workspace's and this project's, with their functions. A kit is a tool the owner or the project packaged with its own runtime (scripts, CLIs, deploy or CI helpers). Call one with igris_kit_call.","inputSchema":{"type":"object","additionalProperties":false,"properties":{}}}),
        json!({"name":"igris_kit_call","description":"Call a kit function. It runs on this machine in the kit's own environment, in this project's folder, with only the variables the kit declares, and returns its exit code and output (bounded). A project kit runs only once a person accepted its version in a terminal.","inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "kit":{"type":"string","description":"A kit name from igris_kit_list."},
            "function":{"type":"string","description":"One of the kit's functions."},
            "arguments":{"type":"object","description":"The function's arguments, as its parameters describe."}
        },"required":["kit","function"]}}),
        json!({"name":"igris_kit_publish","description":"Publish a workspace kit as the version its kit.toml names, after you wrote and tried it: Igris checks it, refuses files that look like secrets or exceed 1 MB, records its digest with this machine and session, commits, and pushes. Other machines then list it and fetch it when called. Raise `version` in kit.toml before publishing changed content.","inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "kit":{"type":"string","description":"A workspace kit name from igris_kit_list."}
        },"required":["kit"]}}),
    ]
}

impl Server {
    pub(crate) fn kit_list(&self) -> Result<String, String> {
        let context = self.context.as_ref().ok_or("kits need a project")?;
        let path = format!(
            "/v1/kits?cwd={}",
            encode(&context.root.display().to_string())
        );
        let answer = self.task_call("GET", &path, None)?;
        let kits = answer["kits"].as_array().cloned().unwrap_or_default();
        if kits.is_empty() {
            return Ok("No kits here. A person creates one with `igris kit new NAME`.".to_owned());
        }
        let mut text = String::new();
        for kit in kits {
            let field = |key: &str| kit[key].as_str().unwrap_or("").to_owned();
            let mut state = field("origin");
            if let Some(standing) = kit["standing"].as_str() {
                state.push_str(&format!(", {standing}"));
            }
            if kit["here"].as_bool() == Some(false) {
                state.push_str(", fetched when called");
            }
            text.push_str(&format!(
                "- {} {} ({state}): {}\n",
                field("name"),
                field("version"),
                field("description")
            ));
            for function in kit["functions"].as_array().into_iter().flatten() {
                text.push_str(&format!(
                    "  {}: {}\n",
                    function["name"].as_str().unwrap_or(""),
                    function["description"].as_str().unwrap_or("")
                ));
            }
            for problem in kit["problems"].as_array().into_iter().flatten() {
                text.push_str(&format!("  problem: {}\n", problem.as_str().unwrap_or("")));
            }
        }
        Ok(text)
    }

    pub(crate) fn kit_publish(&self, args: &Value) -> Result<String, String> {
        let kit = args
            .get("kit")
            .and_then(Value::as_str)
            .ok_or("`kit` is required")?;
        if !igris::domain::peer::is_plain_name(kit) {
            return Err(format!("no kit `{kit}`"));
        }
        let mut body = json!({});
        if let Some(session) = self.requester() {
            body["session"] = json!(session);
        }
        let answer = self.task_call(
            "POST",
            &format!("/v1/kits/{kit}/publish"),
            Some(&body.to_string()),
        )?;
        let published = &answer["published"];
        let mut text = if answer["new"].as_bool() == Some(true) {
            format!(
                "Published {kit} {} ({}).",
                published["version"].as_str().unwrap_or("?"),
                published["digest"].as_str().unwrap_or("?")
            )
        } else {
            format!(
                "{kit} {} was already published with this content.",
                published["version"].as_str().unwrap_or("?")
            )
        };
        for note in answer["notes"].as_array().into_iter().flatten() {
            text.push_str(&format!("\nNote: {}", note.as_str().unwrap_or("")));
        }
        Ok(text)
    }

    pub(crate) fn kit_call(&self, args: &Value) -> Result<String, String> {
        let field = |key: &str| {
            args.get(key)
                .and_then(Value::as_str)
                .ok_or_else(|| format!("`{key}` is required"))
        };
        let (kit, function) = (field("kit")?, field("function")?);
        if !igris::domain::peer::is_plain_name(kit) {
            return Err(format!("no kit `{kit}`"));
        }
        let context = self.context.as_ref().ok_or("kits need a project")?;
        let mut body = json!({
            "function": function,
            "arguments": args.get("arguments").cloned().unwrap_or_else(|| json!({})),
            "cwd": context.root.display().to_string(),
        });
        // The secrets a kit lists follow this session's place (spec 0028 A2).
        if igris::application::context::is_context_place(&context.project) {
            body["context"] = json!(context.project.organization);
        } else {
            body["project"] = json!(context.project.id);
        }
        let answer = self.task_call(
            "POST",
            &format!("/v1/kits/{kit}/call"),
            Some(&body.to_string()),
        )?;
        let mut text = match (answer["timed_out"].as_bool(), answer["exit_code"].as_i64()) {
            (Some(true), _) => format!("{kit} {function} ran past its time limit.\n"),
            (_, Some(code)) => format!("{kit} {function} exited with {code}.\n"),
            _ => format!("{kit} {function} ended without an exit code.\n"),
        };
        text.push_str(answer["output"].as_str().unwrap_or(""));
        if answer["truncated"].as_bool() == Some(true) {
            text.push_str("\n(output cut at its limit)");
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use crate::Server;
    use crate::testing::*;
    use serde_json::json;

    #[test]
    fn a_kit_call_goes_to_the_daemon_from_the_project_folder() {
        let dir = TempDir::new("kit-call");
        let answer = json!({"exit_code": 0, "output": "formatted 3 files", "truncated": false, "timed_out": false});
        let (daemon, calls) = recording(200, answer);
        let server = Server::new(Some(context(&dir.0, "app")), None).with_daemon(daemon, None);
        let text = server
            .kit_call(&json!({"kit": "fmt", "function": "run", "arguments": {"check": true}}))
            .expect("call");
        assert!(
            text.contains("exited with 0") && text.contains("formatted 3 files"),
            "{text}"
        );
        let calls = calls.borrow();
        assert_eq!(calls[0].0, "POST");
        assert_eq!(calls[0].1, "/v1/kits/fmt/call");
        let body = calls[0].2.as_ref().expect("body");
        assert_eq!(body["arguments"]["check"], true);
        assert_eq!(body["cwd"], dir.0.join("checkout").display().to_string());
        assert_eq!(body["project"], "app", "the place its secrets follow");
        assert!(body.get("context").is_none(), "{body}");
        assert!(
            server
                .kit_call(&json!({"kit": "../x", "function": "run"}))
                .is_err()
        );
        let (daemon, calls) = recording(200, json!({"exit_code": 0}));
        let place = Server::new(
            Some(context(&dir.0, igris::domain::context::CONTEXT_PLACE)),
            None,
        )
        .with_daemon(daemon, None);
        place
            .kit_call(&json!({"kit": "fmt", "function": "run"}))
            .expect("call");
        let body = calls.borrow()[0].2.clone().expect("body");
        assert_eq!(body["context"], "Gurren", "{body}");
        assert!(body.get("project").is_none(), "{body}");
    }

    #[test]
    fn publishing_names_the_session_and_reports_the_version() {
        let dir = TempDir::new("kit-publish");
        let answer = json!({"new": true, "published": {"version": "0.2.0", "digest": "sha256:ab"}, "notes": ["no remote yet"]});
        let (daemon, calls) = recording(200, answer);
        let server = Server::new(Some(context(&dir.0, "app")), None)
            .with_daemon(daemon, Some("t-20261224-100000-codex-3f2a".into()));
        let text = server.kit_publish(&json!({"kit": "fmt"})).expect("publish");
        assert!(
            text.contains("Published fmt 0.2.0") && text.contains("no remote yet"),
            "{text}"
        );
        let calls = calls.borrow();
        assert_eq!(calls[0].1, "/v1/kits/fmt/publish");
        assert_eq!(
            calls[0].2.as_ref().expect("body")["session"],
            "t-20261224-100000-codex-3f2a"
        );
        assert!(server.kit_publish(&json!({"kit": "../x"})).is_err());
    }
}
