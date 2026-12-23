//! Idea tools (spec 0011): capture an idea from the chat without letting
//! it into the current work, and list those waiting for review.

use crate::Server;
use igris::adapters::clock;
use igris::application::{ideas, registry};
use igris::domain::space::{IDEA_STATUSES, IDEAS_WAITING, Scope};
use serde_json::{Value, json};
use std::path::PathBuf;

/// The idea tools, as `tools/list` describes them.
pub(crate) fn tools() -> Vec<Value> {
    vec![
        json!({"name":"igris_idea_add","description":format!("Keep an idea for later, out of the current work: use it when the user mentions a lead that is not today's task (\"note this for later\"), or when you spot one yourself and the user agrees. It is saved in the user's Igris workspace for review, never turned into a task. The scope defaults to the project this session works on. At most {} bytes; never include secrets.", ideas::IDEA_LIMIT),"inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "title":{"type":"string","description":"One line naming the idea."},
            "text":{"type":"string","description":"What the idea is, and what was said about it."},
            "scope":{"type":"string","description":"all, context:ID, organization:ID, or project:ID. Default: this session's project."}
        },"required":["title"]}}),
        json!({"name":"igris_idea_list","description":"List the ideas kept in the user's Igris workspace: id, status, scope, title, and path, never their text (read a file for that). By default those waiting for review.","inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "status":{"type":"string","enum":IDEA_STATUSES},
            "scope":{"type":"string","description":"all, context:ID, organization:ID, or project:ID."}
        }}}),
    ]
}

impl Server {
    pub(crate) fn idea_add(&self, args: &Value) -> Result<String, String> {
        let title = args
            .get("title")
            .and_then(Value::as_str)
            .ok_or("`title` is required")?;
        let text = args.get("text").and_then(Value::as_str).unwrap_or("");
        let root = self.space_root()?;
        let scope = match args.get("scope").and_then(Value::as_str) {
            Some(scope) => Scope::parse(scope)?,
            None => {
                ideas::default_scope(&root, self.context.as_ref().map(|context| &context.project))
            }
        };
        let from = format!("{} via MCP", self.harness.as_deref().unwrap_or("unknown"));
        let today: String = clock::now().chars().take(10).collect();
        let idea = ideas::add(&root, title, text, &scope, &from, &today)?;
        Ok(format!(
            "Kept idea `{}` for review (scope {}, `{}`). It is not a task: go back to the current work.",
            idea.id,
            String::from(idea.scope),
            idea.path
        ))
    }

    pub(crate) fn idea_list(&self, args: &Value) -> Result<String, String> {
        let root = self.space_root()?;
        let status = args.get("status").and_then(Value::as_str);
        let scope = args
            .get("scope")
            .and_then(Value::as_str)
            .map(Scope::parse)
            .transpose()?;
        let shown: Vec<ideas::Idea> = ideas::list(&root)?
            .into_iter()
            .filter(|idea| match status {
                Some(status) => idea.status == status,
                None => IDEAS_WAITING.contains(&idea.status.as_str()),
            })
            .filter(|idea| scope.as_ref().is_none_or(|scope| &idea.scope == scope))
            .collect();
        if shown.is_empty() {
            return Ok("No idea matches.".to_owned());
        }
        let mut lines = vec![format!(
            "Ideas ({}), the owner's leads for later, not tasks:",
            shown.len()
        )];
        for idea in shown {
            lines.push(format!(
                "- `{}` · {} · {} · {} · `{}`",
                idea.id,
                idea.status,
                String::from(idea.scope),
                idea.title,
                idea.path
            ));
        }
        Ok(lines.join("\n"))
    }

    /// The workspace of the session's project, else the registry's.
    pub(crate) fn space_root(&self) -> Result<PathBuf, String> {
        if let Some(root) = self
            .context
            .as_ref()
            .and_then(|context| context.space.clone())
        {
            return Ok(root);
        }
        let from_registry = self
            .home
            .as_ref()
            .and_then(|home| registry::load_if_exists(&home.registry_path).ok().flatten())
            .and_then(|registry| registry.space_root().map(std::path::Path::to_path_buf));
        from_registry.ok_or_else(|| {
            "no Igris workspace on this machine yet: the user creates one with `igris space init --owner NAME`".to_owned()
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::Server;
    use crate::testing::*;
    use igris::application::space;
    use igris::domain::space::WorkspaceKind;
    use serde_json::json;
    use std::fs;

    /// A server focused on `app`, a project the workspace defines.
    fn focused(dir: &TempDir) -> Server {
        let root = dir.0.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        fs::create_dir_all(root.join("contexts/personal/projects")).expect("folder");
        fs::write(
            root.join("contexts/personal/projects/app.toml"),
            "type = \"project\"\nschema = 1\nid = \"app\"\nremote = \"r\"\ncontext = \"personal\"\n",
        )
        .expect("project");
        space::check(&root).expect("check");
        let mut context = context(&dir.0, "app");
        context.space = Some(root);
        Server::new(Some(context), None)
    }

    #[test]
    fn an_idea_from_the_chat_takes_the_focus_s_project_and_lists_without_its_text() {
        let dir = TempDir::new("idea-add");
        let mut server = focused(&dir);
        initialize(&mut server, "claude-code");
        let (error, text) = call(
            &mut server,
            "igris_idea_add",
            json!({"title":"Calendary as a kit","text":"Sync boards, book meetings."}),
        );
        assert!(!error, "{text}");
        assert!(
            text.contains("calendary-as-a-kit") && text.contains("project:app"),
            "{text}"
        );
        let file = dir
            .0
            .join("space/contexts/personal/projects/ideas/calendary-as-a-kit.md");
        let saved = fs::read_to_string(file).expect("idea file");
        assert!(saved.contains("from: claude-code"), "{saved}");
        call(
            &mut server,
            "igris_idea_add",
            json!({"title":"A logo","scope":"all"}),
        );
        let (_, list) = call(&mut server, "igris_idea_list", json!({}));
        assert!(
            list.contains("calendary-as-a-kit") && list.contains("a-logo"),
            "{list}"
        );
        assert!(
            !list.contains("book meetings"),
            "a list never carries the text: {list}"
        );
        let (_, scoped) = call(
            &mut server,
            "igris_idea_list",
            json!({"scope":"project:app"}),
        );
        assert!(
            scoped.contains("calendary") && !scoped.contains("a-logo"),
            "{scoped}"
        );
        let (_, ripe) = call(&mut server, "igris_idea_list", json!({"status":"ripe"}));
        assert!(!ripe.contains("calendary"), "{ripe}");
    }

    #[test]
    fn a_secret_idea_is_refused_and_no_workspace_says_how_to_make_one() {
        let dir = TempDir::new("idea-refuse");
        let mut server = focused(&dir);
        let (error, text) = call(
            &mut server,
            "igris_idea_add",
            json!({"title":"Token","text":"ghp_0123456789abcdefghijklmnopqrstuvwxyz"}),
        );
        assert!(error && text.contains("secret"), "{text}");
        let mut bare = Server::new(Some(context(&dir.0, "app")), None);
        let (error, text) = call(&mut bare, "igris_idea_add", json!({"title":"X"}));
        assert!(error && text.contains("igris space init"), "{text}");
    }
}
