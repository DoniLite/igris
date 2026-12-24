//! Peer grant tools (spec 0010 G2): ask for a grant from chat, or revoke one.
//! A person confirms every grant; this server never exposes a confirm tool.

use super::tasks::encode;
use crate::Server;
use serde_json::{Value, json};

/// Harnesses whose own approval can confirm a grant at once: their setup
/// writes an ask rule for `igris_node_grant` (harnesses/claude,
/// harnesses/opencode). Every other harness leaves the request for a person
/// to confirm in a terminal.
const HARNESS_ASK: &[&str] = &["claude-code", "opencode"];

pub(crate) fn tools() -> Vec<Value> {
    vec![
        json!({"name":"igris_node_grant","description":"Ask for a grant on a peer node from chat. A person confirms every grant: with claude-code or opencode the harness's own approval applies it at once; with any other harness the request waits for a person to run `igris node confirm <id>` in a terminal and grants nothing until then. A chat grant ends after 12 hours unless `expires` asks for less; `control` and `shares` are CLI-only.","inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "peer":{"type":"string","description":"Peer node id from igris_node_list."},
            "organization":{"type":"string","description":"This project's organization (the default); another one is refused."},
            "capabilities":{"type":"array","items":{"type":"string"},"description":"Capabilities to grant: context, workspace, tasks."},
            "projects":{"type":"array","items":{"type":"string"},"description":"Limit a workspace grant to these project ids."},
            "session":{"type":"string","description":"Limit the grant to one task or observed session id."},
            "expires":{"type":"string","description":"When the grant ends (for example 1h, 12h, or a UTC timestamp); at most 12 hours unless the owner raised `[nodes] chat_grant_hours` in the registry."}
        },"required":["peer","capabilities"]}}),
        json!({"name":"igris_node_revoke","description":"Revoke a grant on a peer node from chat, or end one session's grants. No confirmation is needed: revoking only takes access away.","inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "peer":{"type":"string","description":"Peer node id from igris_node_list."},
            "organization":{"type":"string","description":"This project's organization (the default); another one is refused."},
            "capabilities":{"type":"array","items":{"type":"string"},"description":"Limit revocation to these capabilities."},
            "session":{"type":"string","description":"Revoke the grants for one task or observed session id."}
        },"required":["peer"]}}),
    ]
}

fn field<'a>(args: &'a Value, key: &str) -> Result<&'a str, String> {
    args.get(key)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("`{key}` is required"))
}

fn list_field(args: &Value, key: &str) -> Result<Vec<String>, String> {
    match args.get(key) {
        None => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| {
                item.as_str()
                    .map(str::to_owned)
                    .ok_or_else(|| format!("`{key}` must be a list of strings"))
            })
            .collect(),
        _ => Err(format!("`{key}` must be a list of strings")),
    }
}

impl Server {
    /// The organization a grant change from chat is for: this project's
    /// only, so an agent never changes another organization's grants.
    fn grant_organization(&self, args: &Value) -> Result<String, String> {
        let context = self
            .context
            .as_ref()
            .ok_or("grants from chat need a project of the Igris registry")?;
        let own = &context.project.organization;
        match args.get("organization").and_then(Value::as_str) {
            Some(asked) if asked != own => Err(format!(
                "this session works for organization {own}; grants for {asked} are given in a terminal with `igris node grant`"
            )),
            _ => Ok(own.clone()),
        }
    }

    pub(crate) fn node_grant(&self, args: &Value) -> Result<String, String> {
        let peer = field(args, "peer")?;
        let organization = &self.grant_organization(args)?;
        let capabilities = list_field(args, "capabilities")?;
        if capabilities.is_empty() {
            return Err("`capabilities` must not be empty".to_owned());
        }
        let confirmation = if self
            .harness
            .as_deref()
            .is_some_and(|harness| HARNESS_ASK.contains(&harness))
        {
            "harness-ask"
        } else {
            "pending"
        };
        // The peer is in the path; the daemon refuses unknown fields.
        let mut body = json!({
            "organization": organization,
            "capabilities": capabilities,
            "requested_by": self.actor(),
            "confirmation": confirmation,
        });
        for key in ["projects", "session", "expires"] {
            if let Some(value) = args.get(key) {
                body[key] = value.clone();
            }
        }
        let answer = self.task_call(
            "POST",
            &format!("/v1/peers/{}/grants", encode(peer)),
            Some(&body.to_string()),
        )?;
        let names = capabilities.join(", ");
        if answer["status"] == "pending" {
            return Ok(format!(
                "Requested {names} on {peer} for {organization}. The grant is NOT active: ask a person to run `igris node confirm {}` in a terminal before {}.",
                answer["id"].as_str().unwrap_or("?"),
                answer["expires"].as_str().unwrap_or("?")
            ));
        }
        Ok(format!(
            "Granted {names} on {peer} for {organization}; ends {}.",
            answer["expires"].as_str().unwrap_or("?")
        ))
    }

    pub(crate) fn node_revoke(&self, args: &Value) -> Result<String, String> {
        let peer = field(args, "peer")?;
        let mut query = vec![format!("by={}", encode(&self.actor()))];
        if let Some(session) = args.get("session").and_then(Value::as_str) {
            query.push(format!("session={}", encode(session)));
        } else {
            query.push(format!(
                "organization={}",
                encode(&self.grant_organization(args)?)
            ));
            let capabilities = list_field(args, "capabilities")?;
            if !capabilities.is_empty() {
                query.push(format!("capabilities={}", encode(&capabilities.join(","))));
            }
        }
        let answer = self.task_call(
            "DELETE",
            &format!("/v1/peers/{}/grants?{}", encode(peer), query.join("&")),
            None,
        )?;
        Ok(format!(
            "Revoked on {peer} ({}).",
            answer["status"].as_str().unwrap_or("done")
        ))
    }
}

#[cfg(test)]
mod tests {
    use crate::testing::*;
    use crate::{Server, TOOLS};
    use serde_json::{Value, json};

    #[test]
    fn grant_tool_uses_harness_ask_for_claude_code_and_opencode() {
        let dir = TempDir::new("grant-ask");
        for harness in ["claude-code", "opencode"] {
            let (daemon, calls) = recording(
                200,
                json!({"status": "granted", "expires": "2026-12-24T22:00:00Z"}),
            );
            let mut server = Server::new(Some(context(&dir.0, "app")), None)
                .with_daemon(daemon, Some("t-20261224-100000-codex-3f2a".into()));
            initialize(&mut server, harness);
            let (error, text) = call(
                &mut server,
                "igris_node_grant",
                json!({"peer":"cloud-1","organization":"Gurren","capabilities":["context","tasks"],"expires":"1h"}),
            );
            assert!(!error, "{harness}: {text}");
            let (method, path, body) = &calls.borrow()[0];
            assert_eq!(
                (method.as_str(), path.as_str()),
                ("POST", "/v1/peers/cloud-1/grants")
            );
            let body = body.as_ref().expect("body");
            assert_eq!(body["confirmation"], "harness-ask", "{harness}");
            let keys: Vec<_> = body.as_object().expect("object").keys().cloned().collect();
            for key in &keys {
                assert!(
                    [
                        "organization",
                        "capabilities",
                        "projects",
                        "session",
                        "expires",
                        "requested_by",
                        "confirmation"
                    ]
                    .contains(&key.as_str()),
                    "the daemon refuses `{key}`"
                );
            }
            assert_eq!(body["requested_by"], "task:t-20261224-100000-codex-3f2a");
            assert_eq!(body["organization"], "Gurren");
            assert_eq!(body["capabilities"], json!(["context", "tasks"]));
            assert_eq!(body["expires"], "1h");
        }
    }

    #[test]
    fn grant_tool_uses_pending_and_says_it_grants_nothing_for_other_harnesses() {
        let dir = TempDir::new("grant-pending");
        for harness in ["codex", "hermes"] {
            let (daemon, calls) = recording(
                202,
                json!({"status":"pending","id":"a1b2c3d4","expires":"2026-12-24T10:10:00Z"}),
            );
            let mut server =
                Server::new(Some(context(&dir.0, "app")), None).with_daemon(daemon, None);
            initialize(&mut server, harness);
            let (error, text) = call(
                &mut server,
                "igris_node_grant",
                json!({"peer":"cloud-1","organization":"Gurren","capabilities":["context"]}),
            );
            assert!(!error, "{harness}: {text}");
            assert!(
                text.to_lowercase().contains("not active"),
                "{harness}: {text}"
            );
            assert!(text.contains("igris node confirm a1b2c3d4"), "{text}");
            let body = calls.borrow()[0].2.as_ref().expect("body").clone();
            assert_eq!(body["confirmation"], "pending", "{harness}");
            assert_eq!(body["requested_by"], format!("mcp:{harness}"));
        }
    }

    #[test]
    fn grant_changes_from_chat_stay_in_the_project_organization() {
        let dir = TempDir::new("grant-org");
        let (daemon, calls) = recording(200, json!({"status": "granted", "expires": "x"}));
        let mut server = Server::new(Some(context(&dir.0, "app")), None).with_daemon(daemon, None);
        initialize(&mut server, "claude-code");
        for (tool, args) in [
            (
                "igris_node_grant",
                json!({"peer":"cloud-1","organization":"Other","capabilities":["context"]}),
            ),
            (
                "igris_node_revoke",
                json!({"peer":"cloud-1","organization":"Other"}),
            ),
        ] {
            let (error, text) = call(&mut server, tool, args);
            assert!(error && text.contains("igris node grant"), "{tool}: {text}");
        }
        assert!(
            calls.borrow().is_empty(),
            "another organization reached the daemon"
        );
        let (error, text) = call(
            &mut server,
            "igris_node_grant",
            json!({"peer":"cloud-1","capabilities":["context"]}),
        );
        assert!(!error, "{text}");
        assert_eq!(
            calls.borrow()[0].2.as_ref().expect("body")["organization"],
            "Gurren"
        );
        let (error, text) = call(&mut server, "igris_node_revoke", json!({"peer":"cloud-1"}));
        assert!(!error, "{text}");
        assert!(
            calls.borrow()[1].1.contains("organization=Gurren"),
            "revoke all from chat"
        );
    }

    #[test]
    fn revoke_tool_calls_delete_without_confirmation() {
        let dir = TempDir::new("grant-revoke");
        let (daemon, calls) = recording(200, json!({"status": "revoked"}));
        let mut server = Server::new(Some(context(&dir.0, "app")), Some("codex".into()))
            .with_daemon(daemon, None);
        let (error, text) = call(
            &mut server,
            "igris_node_revoke",
            json!({"peer":"cloud-1","organization":"Gurren","capabilities":["tasks"]}),
        );
        assert!(!error, "{text}");
        let (method, path, body) = calls.borrow()[0].clone();
        assert_eq!(method, "DELETE");
        assert!(path.starts_with("/v1/peers/cloud-1/grants?"), "{path}");
        assert!(path.contains("organization=Gurren"), "{path}");
        assert!(path.contains("capabilities=tasks"), "{path}");
        assert!(path.contains("by=mcp%3Acodex"), "{path}");
        assert!(body.is_none(), "a revocation carries no body");
        assert!(!path.contains("confirm"), "{path}");

        let (error, text) = call(
            &mut server,
            "igris_node_revoke",
            json!({"peer":"cloud-1","session":"t-20261224-100000-codex-3f2a"}),
        );
        assert!(!error, "{text}");
        let session_path = &calls.borrow()[1].1;
        assert!(
            session_path.contains("session=t-20261224-100000-codex-3f2a"),
            "{session_path}"
        );
        assert!(!session_path.contains("organization="), "{session_path}");
    }

    #[test]
    fn grant_tools_are_daemon_only_and_never_expose_confirm() {
        let mut without = Server::new(None, None);
        assert!(!tool_names(&mut without).contains(&"igris_node_grant".to_owned()));
        let mut with =
            Server::new(None, None).with_daemon(Box::new(|_, _, _| Err("x".into())), None);
        let names = tool_names(&mut with);
        assert!(names.contains(&"igris_node_grant".to_owned()));
        assert!(names.contains(&"igris_node_revoke".to_owned()));
        assert!(!TOOLS.iter().any(|name| name.contains("confirm")));
        let tools = crate::all_tools();
        let grant = tools["tools"]
            .as_array()
            .expect("tools")
            .iter()
            .find(|tool| tool["name"] == "igris_node_grant")
            .expect("grant tool");
        let description = grant["description"].as_str().expect("description");
        assert!(
            description.to_lowercase().contains("person"),
            "{description}"
        );
        let properties: &Value = &grant["inputSchema"]["properties"];
        assert!(properties.get("confirm").is_none());
        assert!(properties.get("confirmation").is_none());
    }
}
