//! Memory search, limited to the project's organization and the shared
//! scope.

use crate::Server;
use igris::application::{context, memory, registry};
use serde_json::{Value, json};

/// Hits one search returns at most.
pub(crate) const SEARCH_LIMIT: usize = 20;

/// The memory tools, as `tools/list` describes them.
pub(crate) fn tools() -> Vec<Value> {
    vec![
        json!({"name":"igris_memory_search","description":"Search Igris memory: session records and documented decisions of this project's organization and shared documents. Use it before deciding something that may have been decided before. Returns titles, paths, and short snippets; read a file for more.","inputSchema":{"type":"object","additionalProperties":false,"properties":{
            "query":{"type":"string","description":"Words to find; every word must match, each also as a prefix."},
            "limit":{"type":"integer","minimum":1,"maximum":SEARCH_LIMIT,"description":"Hits to return (default 10)."}
        },"required":["query"]}}),
    ]
}

impl Server {
    /// Searches session records and documents of this project's
    /// organization and the shared scope; never another organization's.
    pub(crate) fn search(&self, args: &Value) -> Result<String, String> {
        let query = args
            .get("query")
            .and_then(Value::as_str)
            .ok_or("query is required")?;
        let limit = match args.get("limit") {
            None => memory::DEFAULT_LIMIT,
            Some(value) => value
                .as_u64()
                .filter(|limit| *limit > 0)
                .ok_or("limit must be a positive integer")? as usize,
        }
        .min(SEARCH_LIMIT);
        let Some(context) = &self.context else {
            return Ok(context::OUTSIDE_PROJECT.to_owned());
        };
        let registry = registry::load(&context.registry_path)?;
        let scopes = memory::scopes_for(&context.project.organization);
        let hits = memory::search(
            &registry,
            &context.registry_path,
            query,
            Some(&scopes),
            limit,
        )?;
        if hits.is_empty() {
            return Ok(format!("No memory matches `{query}`."));
        }
        let mut text = String::new();
        for hit in hits {
            let scope = match &hit.project {
                Some(project) => format!("{}/{project}", hit.scope),
                None => hit.scope.clone(),
            };
            text.push_str(&format!(
                "- {} ({}, {scope}, updated {})\n  {}\n  {}\n",
                hit.title,
                hit.kind,
                hit.updated,
                hit.path,
                hit.snippet.split_whitespace().collect::<Vec<_>>().join(" ")
            ));
        }
        Ok(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::*;
    use std::fs;
    use std::path::PathBuf;

    #[test]
    fn memory_search_never_returns_another_organization() {
        let dir = TempDir::new("memory-search");
        let text = |path: PathBuf| path.display().to_string().replace('\\', "/");
        for (folder, body) in [
            ("gurren", "# Gurren decision\n\nloopback only\n"),
            ("obaas", "# OBAAS decision\n\nloopback for the client\n"),
            ("shared", "# Shared guide\n\nloopback everywhere\n"),
        ] {
            fs::create_dir_all(dir.0.join("docs").join(folder)).expect("docs");
            fs::write(dir.0.join("docs").join(folder).join("README.md"), body).expect("doc");
        }
        fs::write(
            dir.0.join("registry.toml"),
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[memory]\npath = \"{}\"\n[[memory.docs]]\npath = \"{}\"\nscope = \"Gurren\"\n[[memory.docs]]\npath = \"{}\"\nscope = \"OBAAS\"\n[[memory.docs]]\npath = \"{}\"\nscope = \"shared\"\n",
                text(dir.0.join("memory")),
                text(dir.0.join("docs/gurren")),
                text(dir.0.join("docs/obaas")),
                text(dir.0.join("docs/shared")),
            ),
        )
        .expect("registry");
        let mut server = Server::new(Some(context(&dir.0, "app")), Some("codex".into()));
        let (error, text) = call(
            &mut server,
            "igris_memory_search",
            json!({"query":"loopback"}),
        );
        assert!(!error, "{text}");
        assert!(text.contains("Gurren decision"), "{text}");
        assert!(text.contains("Shared guide"), "{text}");
        assert!(!text.contains("OBAAS"), "{text}");
        let (error, _) = call(&mut server, "igris_memory_search", json!({}));
        assert!(error);
    }
}
