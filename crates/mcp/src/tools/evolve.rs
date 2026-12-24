//! Evolution tools (spec 0015 E3): a harness changes Igris in a source
//! Igris manages, saves the change to the owner's workspace, builds and
//! checks it, and asks to activate it. A person confirms every
//! activation: with claude-code or opencode the harness's own ask rule
//! (written by setup) is that confirmation; any other harness leaves a
//! request a person confirms in a terminal. There is no confirm tool.

use crate::Server;
use serde_json::{Value, json};

/// Runs one evolution action, given by the caller so this crate does not
/// depend on the CLI: `status`, `start`, `save`, `build` or `activate`.
/// The flag says whether the harness's ask rule confirmed an activation.
pub type Evolve = Box<dyn Fn(&str, bool) -> Result<String, String>>;

pub(crate) const NAMES: &[&str] = &[
    "igris_evolve_status",
    "igris_evolve_start",
    "igris_evolve_save",
    "igris_evolve_build",
    "igris_evolve_activate",
];

pub(crate) fn tools() -> Vec<Value> {
    let none = json!({"type":"object","additionalProperties":false,"properties":{}});
    vec![
        json!({"name":"igris_evolve_status","description":"Show how Igris is installed (channel, version, evolution), where its evolution source is, which evolution the workspace holds, and how the last build went.","inputSchema":none}),
        json!({"name":"igris_evolve_start","description":"Set up the source to change Igris in: a Git worktree Igris manages, from the owner's saved evolutions when there are some, else from the running version. Answers its folder: change and commit Igris there with your own tools, then call igris_evolve_save.","inputSchema":none}),
        json!({"name":"igris_evolve_save","description":"Save the source's commits as the owner's evolution in the workspace, and share it with the owner's other machines. A change that adds secret-like text is refused.","inputSchema":none}),
        json!({"name":"igris_evolve_build","description":"Build the workspace's evolution in the background: a release build, the whole test suite, and the version. Follow it with igris_evolve_status; it takes minutes.","inputSchema":none}),
        json!({"name":"igris_evolve_activate","description":"Ask to make the built and checked evolution the Igris this machine runs. A person confirms: with claude-code or opencode the harness asks them before this runs; with any other harness the request waits for a person to run `igris evolve confirm <id>` in a terminal. A failing daemon or doctor puts the previous Igris back by itself; `igris evolve rollback` goes back later.","inputSchema":none}),
    ]
}

impl Server {
    pub(crate) fn evolve(&self, name: &str) -> Result<String, String> {
        let evolve = self
            .evolve
            .as_ref()
            .ok_or("evolution tools are not available here")?;
        let action = name.strip_prefix("igris_evolve_").unwrap_or(name);
        evolve(action, action == "activate" && self.harness_asks())
    }
}

#[cfg(test)]
mod tests {
    use crate::Server;
    use crate::testing::*;
    use serde_json::json;
    use std::sync::{Arc, Mutex};

    type Seen = Arc<Mutex<Vec<(String, bool)>>>;

    fn recording() -> (Server, Seen) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let calls = seen.clone();
        let server = Server::new(None, None).with_evolve(Box::new(move |action, asked| {
            calls
                .lock()
                .expect("calls")
                .push((action.to_owned(), asked));
            Ok(format!("did {action}"))
        }));
        (server, seen)
    }

    #[test]
    fn evolution_tools_come_only_with_an_evolve_handler() {
        let names = tool_names(&mut Server::new(None, None));
        assert!(!names.iter().any(|name| name.starts_with("igris_evolve_")));
        let (mut server, _) = recording();
        let names = tool_names(&mut server);
        for name in super::NAMES {
            assert!(names.iter().any(|listed| listed == name), "{name}");
        }
        let mut bare = Server::new(None, None);
        let response = bare
            .handle(&json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"igris_evolve_start","arguments":{}}}))
            .expect("response");
        assert_eq!(response["error"]["code"], -32602, "{response}");
    }

    #[test]
    fn only_claude_code_and_opencode_confirm_an_activation_through_their_ask_rule() {
        for (harness, asked) in [
            ("claude-code", true),
            ("opencode", true),
            ("codex", false),
            ("hermes", false),
        ] {
            let (mut server, seen) = recording();
            initialize(&mut server, harness);
            let (error, text) = call(&mut server, "igris_evolve_activate", json!({}));
            assert!(!error, "{text}");
            assert_eq!(
                seen.lock().expect("calls").as_slice(),
                [("activate".to_owned(), asked)],
                "{harness}"
            );
        }
        // Other actions never carry a confirmation.
        let (mut server, seen) = recording();
        initialize(&mut server, "claude-code");
        for name in [
            "igris_evolve_status",
            "igris_evolve_start",
            "igris_evolve_save",
            "igris_evolve_build",
        ] {
            call(&mut server, name, json!({}));
        }
        assert!(seen.lock().expect("calls").iter().all(|(_, asked)| !asked));
    }
}
