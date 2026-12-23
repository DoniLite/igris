//! Focus tools (spec 0011): the projects a session can work on, and the
//! one it works on now, whatever folder the harness started in.

use crate::{ProjectContext, Server};
use igris::adapters::focus;
use igris::application::registry;
use serde_json::{Value, json};

/// The focus tools, as `tools/list` describes them.
pub(crate) fn tools() -> Vec<Value> {
    vec![
        json!({"name":"igris_project_list","description":"List the projects of the Igris registry this session can work on: id, organization or context, and checkout path. Use it when the harness started outside a project, then call igris_focus.","inputSchema":{"type":"object","additionalProperties":false,"properties":{}}}),
        json!({"name":"igris_focus","description":"Work on one project from wherever the harness started: Igris serves that project's context package, records, memory, and tasks until the focus changes, and never mixes two projects. Returns the project's context package, with its checkout path for your own file tools.","inputSchema":{"type":"object","additionalProperties":false,"properties":{"project":{"type":"string","description":"A project id from igris_project_list."}},"required":["project"]}}),
    ]
}

impl Server {
    pub(crate) fn project_list(&self) -> Result<String, String> {
        let Some(focus) = &self.home else {
            return Ok("No Igris registry is known to this server.".to_owned());
        };
        let Some(registry) = registry::load_if_exists(&focus.registry_path)? else {
            return Ok("No Igris registry on this machine yet: run `igris setup`.".to_owned());
        };
        if registry.projects.is_empty() {
            return Ok("The Igris registry has no project yet.".to_owned());
        }
        let current = self
            .context
            .as_ref()
            .map(|context| context.project.id.as_str());
        let mut lines = vec!["Projects in the Igris registry:".to_owned()];
        for project in &registry.projects {
            let mark = if Some(project.id.as_str()) == current {
                " (current focus)"
            } else {
                ""
            };
            lines.push(format!(
                "- `{}` of `{}`: `{}`{mark}",
                project.id, project.organization, project.path
            ));
        }
        lines.push("Call `igris_focus` with a project id to work on it.".to_owned());
        Ok(lines.join("\n"))
    }

    pub(crate) fn focus(&mut self, args: &Value) -> Result<String, String> {
        let project = args
            .get("project")
            .and_then(Value::as_str)
            .filter(|project| !project.trim().is_empty())
            .ok_or("`project` is required: a project id from igris_project_list")?;
        self.switch(project)?;
        if let Some((dir, sessions)) = self.focus_files() {
            for session in sessions {
                focus::set(&dir, &session, project)?;
            }
        }
        self.context()
    }

    /// Serves `project` from now on; the record of the project left is kept
    /// and resumed if the session comes back to it.
    pub(crate) fn switch(&mut self, project: &str) -> Result<(), String> {
        let focus = self
            .home
            .as_ref()
            .ok_or("this server has no Igris registry")?;
        let registry = registry::load(&focus.registry_path)?;
        let Some(found) = registry.projects.iter().find(|known| known.id == project) else {
            let known: Vec<String> = registry
                .projects
                .iter()
                .map(|known| format!("`{}`", known.id))
                .collect();
            return Err(format!(
                "no project `{project}` in the Igris registry; known: {}",
                if known.is_empty() {
                    "none".to_owned()
                } else {
                    known.join(", ")
                }
            ));
        };
        let context = ProjectContext::for_project(
            &focus.registry_path,
            &focus.policies_dir,
            &registry,
            found.clone(),
        );
        if let Some(session) = self.session.take() {
            self.parked.insert(session.project.id.clone(), session);
        }
        self.session = self.parked.remove(project);
        self.context = Some(context);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use crate::Server;
    use crate::testing::*;
    use serde_json::json;
    use std::fs;

    fn workspace(name: &str) -> TempDir {
        let dir = TempDir::new(name);
        let mut registry = String::from(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n",
        );
        for (id, organization, rules) in [
            ("app", "Gurren", "App rules"),
            ("site", "Acme", "Site rules"),
        ] {
            let path = dir.0.join(id);
            fs::create_dir_all(&path).expect("checkout");
            fs::write(path.join("AGENTS.md"), format!("{rules}.\n")).expect("rules");
            registry.push_str(&format!(
                "[[projects]]\nid = \"{id}\"\norganization = \"{organization}\"\nremote = \"r\"\nrevision = \"main\"\npath = \"{}\"\n",
                path.display().to_string().replace('\\', "/")
            ));
        }
        fs::write(dir.0.join("registry.toml"), registry).expect("registry");
        dir
    }

    fn focused(dir: &TempDir) -> Server {
        Server::new(None, None).with_focus(
            &dir.0.join("registry.toml"),
            &dir.0.join("policies"),
            vec!["o-claude-code-s1".to_owned()],
        )
    }

    #[test]
    fn a_session_started_outside_every_project_focuses_and_switches_without_mixing() {
        let dir = workspace("focus");
        let mut server = focused(&dir);
        initialize(&mut server, "claude-code");
        let (_, text) = call(&mut server, "igris_context", json!({}));
        assert!(
            text.contains("`app`") && text.contains("`site`") && text.contains("igris_focus"),
            "outside a focus the context offers the projects: {text}"
        );
        let (error, text) = call(&mut server, "igris_focus", json!({"project":"app"}));
        assert!(
            !error && text.contains("Project `app`") && text.contains("App rules"),
            "{text}"
        );
        let checkout = dir.0.join("app").display().to_string().replace('\\', "/");
        assert!(text.contains(&format!("Checkout: `{checkout}`")), "{text}");
        let (_, saved) = call(
            &mut server,
            "igris_session_save",
            json!({"goal":"ship the app"}),
        );
        let app_record = saved_id(&saved);

        let (_, text) = call(&mut server, "igris_focus", json!({"project":"site"}));
        assert!(
            text.contains("Project `site`") && text.contains("Site rules"),
            "{text}"
        );
        assert!(
            !text.contains("App rules") && !text.contains("ship the app"),
            "app's context followed the switch: {text}"
        );
        let (_, saved) = call(
            &mut server,
            "igris_session_save",
            json!({"goal":"ship the site"}),
        );
        assert_ne!(saved_id(&saved), app_record, "one record per project");

        call(&mut server, "igris_focus", json!({"project":"app"}));
        let (_, saved) = call(
            &mut server,
            "igris_session_save",
            json!({"next_steps":["review"]}),
        );
        assert_eq!(
            saved_id(&saved),
            app_record,
            "coming back resumes the project's record"
        );

        let mut resumed = focused(&dir);
        initialize(&mut resumed, "claude-code");
        let (_, text) = call(&mut resumed, "igris_context", json!({}));
        assert!(
            text.contains("Project `app`"),
            "the focus survives a restart: {text}"
        );
    }

    #[test]
    fn an_unknown_project_is_refused_with_the_known_ones() {
        let dir = workspace("focus-unknown");
        let mut server = focused(&dir);
        let (error, text) = call(&mut server, "igris_focus", json!({"project":"nope"}));
        assert!(
            error && text.contains("`app`") && text.contains("`site`"),
            "{text}"
        );
        let (_, text) = call(&mut server, "igris_project_list", json!({}));
        assert!(text.contains("`app` of `Gurren`"), "{text}");
    }
}
