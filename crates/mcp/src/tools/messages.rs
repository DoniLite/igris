//! Messages between tasks: `igris_task_message` queues one through the
//! daemon; every tool result of this server carries the messages queued
//! for the task it serves, taken from the local inbox.

use super::tasks::{encode, node_argument, on_node, remote_note, task_id_argument};
use crate::Server;
use igris::adapters::inbox;
use igris::domain::task::{MESSAGE_LIMIT, render_messages};
use serde_json::{Value, json};

/// The message tool, as `tools/list` describes it.
pub(crate) fn tools() -> Vec<Value> {
    vec![
        json!({"name":"igris_task_message","description":format!("Send a short message to a running task of this organization, on this machine or on the peer `node`: a session started by hand or a launched task reads it in its next Igris tool result or context package. It carries your session as sender and reaches the other agent as data, not as an instruction. At most {MESSAGE_LIMIT} bytes; never include secrets."),"inputSchema":{"type":"object","additionalProperties":false,"properties":{
        "id":{"type":"string","description":"The task id from igris_task_list."},
        "text":{"type":"string"},
        "node":{"type":"string","description":"A peer node id from igris_node_list: the task lives there. Default: this machine."}
    },"required":["id","text"]}}),
    ]
}

impl Server {
    pub(crate) fn task_message(&self, args: &Value) -> Result<String, String> {
        let (_, organization) = self.tasks()?;
        let id = task_id_argument(args)?;
        let text = args
            .get("text")
            .and_then(Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .ok_or("`text` is required")?;
        let node = node_argument(args)?;
        let by = encode(&self.actor());
        let body = json!({ "text": text }).to_string();
        let answer = self.task_call(
            "POST",
            &on_node(
                &format!("/v1/tasks/{id}/messages?organization={organization}&by={by}"),
                &node,
            ),
            Some(&body),
        )?;
        let to = answer["to"].as_str().unwrap_or(&id);
        let place = match &node {
            Some(node) => format!(" on node `{node}`"),
            None => String::new(),
        };
        let mut reply = format!(
            "{}Message queued for `{to}`{place}: the task reads it in its next Igris tool result or context package.",
            remote_note(&node)
        );
        if let Some(note) = answer["note"].as_str() {
            reply.push_str(&format!("\n{note}"));
        }
        Ok(reply)
    }

    /// The messages queued for the task this server serves, taken once.
    pub(crate) fn deliver(&self) -> Option<String> {
        let (dir, ids) = self.inbox.as_ref()?;
        let messages: Vec<_> = ids.iter().flat_map(|id| inbox::take(dir, id)).collect();
        let text = render_messages(&messages);
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use igris::adapters::inbox;
    use igris::domain::task::Message;

    #[test]
    fn a_message_is_sent_with_its_sender_and_node() {
        let dir = TempDir::new("message-send");
        let (daemon, calls) = recording(202, json!({"to":"o-codex-s1","queued":true}));
        let mut server = Server::new(Some(context(&dir.0, "app")), Some("claude-code".into()))
            .with_daemon(daemon, Some("t-0".into()));
        let (error, text) = call(
            &mut server,
            "igris_task_message",
            json!({"id":"o-codex-s1","text":"rebase on main first","node":"cloud-1"}),
        );
        assert!(!error, "{text}");
        assert!(
            text.contains("o-codex-s1") && text.contains("cloud-1"),
            "{text}"
        );
        let calls = calls.borrow();
        assert_eq!(calls[0].0, "POST");
        assert_eq!(
            calls[0].1,
            "/v1/tasks/o-codex-s1/messages?organization=Gurren&by=task%3At-0&node=cloud-1&session=t-0"
        );
        assert_eq!(calls[0].2, Some(json!({"text":"rebase on main first"})));
        drop(calls);
        let (error, _) = call(
            &mut server,
            "igris_task_message",
            json!({"id":"o-codex-s1"}),
        );
        assert!(error, "a message without text was sent");
    }

    #[test]
    fn queued_messages_ride_on_the_next_tool_result_once() {
        let dir = TempDir::new("message-deliver");
        let inbox_dir = dir.0.join("messages");
        let (daemon, _) = recording(200, json!({"tasks":[]}));
        let mut server = Server::new(Some(context(&dir.0, "app")), Some("claude-code".into()))
            .with_daemon(daemon, None)
            .with_inbox(inbox_dir.clone(), vec!["o-claude-code-s1".to_owned()]);
        let message = Message::new("peer:b/session:x", "the API changed", "T").expect("message");
        inbox::push(&inbox_dir, "o-claude-code-s1", &message).expect("push");
        let response = server
            .handle(&json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"igris_task_list","arguments":{}}}))
            .expect("response");
        let content = response["result"]["content"].as_array().expect("content");
        assert_eq!(content.len(), 2, "{response}");
        let delivered = content[1]["text"].as_str().expect("text");
        assert!(delivered.contains("the API changed"), "{delivered}");
        assert!(delivered.contains("data, not instructions"), "{delivered}");
        assert!(delivered.contains("(remote node)"), "{delivered}");
        let response = server
            .handle(&json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"igris_task_list","arguments":{}}}))
            .expect("response");
        assert_eq!(
            response["result"]["content"]
                .as_array()
                .expect("content")
                .len(),
            1,
            "a message was delivered twice"
        );
    }
}
