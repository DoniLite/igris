//! The workspace's model profiles for launched tasks (spec 0023), and which
//! of them this node offers: a profile is offered for a harness when it
//! names that harness and the harness is installed here.

use crate::application::space;
use crate::domain::space::FileType;
use crate::domain::task_model::{self, TaskModel};
use std::fs;
use std::path::Path;

/// The valid profiles of the workspace, sorted by id. A file that does not
/// pass the check is left out; `igris space check` reports it.
pub fn list(root: &Path) -> Result<Vec<TaskModel>, String> {
    let mut found: Vec<TaskModel> = space::scan(root)?
        .entries
        .iter()
        .filter(|entry| entry.file_type == FileType::Model)
        .filter_map(|entry| fs::read_to_string(root.join(&entry.path)).ok())
        .filter_map(|text| task_model::parse(&text).ok())
        .collect();
    found.sort_by(|a, b| a.id.cmp(&b.id));
    found.dedup_by(|a, b| a.id == b.id);
    Ok(found)
}

/// The profiles offered for `harness` on a node where `installed` says
/// which harnesses are installed, by id.
pub fn offered<'a>(
    models: &'a [TaskModel],
    harness: &str,
    installed: &dyn Fn(&str) -> bool,
) -> Vec<&'a str> {
    if !installed(harness) {
        return Vec::new();
    }
    models
        .iter()
        .filter(|model| model.harnesses.contains_key(harness))
        .map(|model| model.id.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::space::WorkspaceKind;

    #[test]
    fn profiles_come_from_the_workspace_and_are_offered_only_for_installed_harnesses() {
        let dir = std::env::temp_dir().join(format!("igris-task-models-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let root = dir.join("space");
        space::init(&root, WorkspaceKind::Personal, "Doni").expect("init");
        fs::create_dir_all(root.join("models")).expect("models");
        fs::write(
            root.join("models/kimi.toml"),
            "type = \"model\"\nschema = 1\nid = \"kimi\"\n[harnesses]\nopencode = \"moonshotai/kimi-k2\"\n",
        )
        .expect("kimi");
        fs::write(
            root.join("models/sonnet.toml"),
            "type = \"model\"\nschema = 1\nid = \"sonnet\"\n[harnesses]\nclaude-code = \"sonnet\"\nopencode = \"anthropic/claude-sonnet\"\n",
        )
        .expect("sonnet");
        fs::write(
            root.join("models/bad.toml"),
            "type = \"model\"\nschema = 1\nid = \"bad\"\n[harnesses]\ncodex = \"--yolo\"\n",
        )
        .expect("bad");
        let models = list(&root).expect("list");
        let ids: Vec<&str> = models.iter().map(|model| model.id.as_str()).collect();
        assert_eq!(ids, ["kimi", "sonnet"]);
        let installed = |harness: &str| harness == "opencode";
        assert_eq!(offered(&models, "opencode", &installed), ["kimi", "sonnet"]);
        assert!(
            offered(&models, "claude-code", &installed).is_empty(),
            "not installed"
        );
        assert!(
            offered(&models, "codex", &|_| true).is_empty(),
            "named by no valid profile"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
