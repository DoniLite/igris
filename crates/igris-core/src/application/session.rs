//! Session operations: keep a living session record current and read the
//! records of a project. Everything is scoped to one organization and one
//! project.

use crate::adapters::session_store;
use crate::domain::registry::Registry;
use crate::domain::session::{SessionFacts, SessionRecord, SessionUpdate};
use std::path::{Path, PathBuf};

/// The memory root: the registry's `[memory] path`, else `memory/` next to
/// the registry.
pub fn memory_root(registry: &Registry, registry_path: &Path) -> PathBuf {
    match &registry.memory {
        Some(memory) => PathBuf::from(&memory.path),
        None => registry_path
            .parent()
            .map(|config| config.join("memory"))
            .unwrap_or_else(|| PathBuf::from("memory")),
    }
}

/// Applies a partial update to session `id`, creating the record on first
/// use. Validates before writing anything.
pub fn update(
    root: &Path,
    id: &str,
    update: &SessionUpdate,
    facts: SessionFacts,
    now: &str,
) -> Result<SessionRecord, String> {
    update.validate()?;
    let mut record = session_store::read(root, &facts.organization, &facts.project, id)?
        .unwrap_or_else(|| SessionRecord::new(id, facts.clone(), now));
    record.apply(update, facts, now);
    session_store::write(root, &record)?;
    Ok(record)
}

pub fn read(
    root: &Path,
    organization: &str,
    project: &str,
    id: &str,
) -> Result<Option<SessionRecord>, String> {
    session_store::read(root, organization, project, id)
}

/// Records of one project, newest first.
pub fn list(root: &Path, organization: &str, project: &str) -> Result<Vec<SessionRecord>, String> {
    session_store::list(root, organization, project)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::session::Status;
    use std::fs;

    struct TempDir(PathBuf);

    impl TempDir {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("igris-session-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("temp dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn facts(project: &str, organization: &str) -> SessionFacts {
        SessionFacts {
            harness: "codex".into(),
            project: project.into(),
            organization: organization.into(),
            branch: Some("main".into()),
            ..SessionFacts::default()
        }
    }

    fn update_with_goal(goal: &str) -> SessionUpdate {
        SessionUpdate {
            goal: Some(goal.into()),
            done: vec!["step one".into()],
            ..SessionUpdate::default()
        }
    }

    fn registry(memory: Option<&str>) -> Registry {
        let mut text = String::from(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n\
             [control_plane]\nremote = \"r\"\nrevision = \"main\"\n",
        );
        if let Some(path) = memory {
            text.push_str(&format!("[memory]\npath = '{path}'\n"));
        }
        toml::from_str(&text).expect("registry parses")
    }

    #[test]
    fn the_memory_root_comes_from_the_registry_or_defaults_next_to_it() {
        let registry_path = Path::new("/cfg/igris/registry.toml");
        assert_eq!(
            memory_root(&registry(None), registry_path),
            Path::new("/cfg/igris").join("memory")
        );
        assert_eq!(
            memory_root(&registry(Some("/work/memory")), registry_path),
            PathBuf::from("/work/memory")
        );
    }

    #[test]
    fn a_first_update_creates_the_three_convention_files() {
        let dir = TempDir::new("create");
        update(
            &dir.0,
            "s1",
            &update_with_goal("ship"),
            facts("app", "Gurren"),
            "t1",
        )
        .expect("update");
        let folder = session_store::folder(&dir.0, "Gurren", "app", "s1");
        for file in ["README.md", "CONTENT.md", "INDEX.md"] {
            assert!(folder.join(file).is_file(), "{file} missing");
        }
        let content = fs::read_to_string(folder.join("CONTENT.md")).expect("content");
        assert!(
            content.contains("ship") && content.contains("step one"),
            "{content}"
        );
    }

    #[test]
    fn later_updates_change_the_same_record() {
        let dir = TempDir::new("evolve");
        update(
            &dir.0,
            "s1",
            &update_with_goal("ship"),
            facts("app", "Gurren"),
            "t1",
        )
        .expect("first");
        let second = SessionUpdate {
            status: Some(Status::Done),
            done: vec!["step two".into()],
            ..SessionUpdate::default()
        };
        let record = update(&dir.0, "s1", &second, facts("app", "Gurren"), "t2").expect("second");
        assert_eq!(
            record.done,
            vec!["step one".to_owned(), "step two".to_owned()]
        );
        let read_back = read(&dir.0, "Gurren", "app", "s1")
            .expect("read")
            .expect("exists");
        assert_eq!(read_back, record);
        assert_eq!(read_back.status, Status::Done);
        assert_eq!(read_back.created, "t1");
        assert_eq!(read_back.updated, "t2");
    }

    #[test]
    fn text_resembling_the_header_delimiter_round_trips() {
        let dir = TempDir::new("delimiter");
        let tricky = SessionUpdate {
            notes: Some("before\n+++\nafter".into()),
            goal: Some("+++".into()),
            ..SessionUpdate::default()
        };
        let record = update(&dir.0, "s1", &tricky, facts("app", "Gurren"), "t1").expect("save");
        let read_back = read(&dir.0, "Gurren", "app", "s1")
            .expect("read")
            .expect("exists");
        assert_eq!(read_back, record);
    }

    #[test]
    fn an_invalid_update_writes_nothing() {
        let dir = TempDir::new("invalid");
        let bad = SessionUpdate {
            title: Some("x".repeat(200)),
            ..SessionUpdate::default()
        };
        assert!(update(&dir.0, "s1", &bad, facts("app", "Gurren"), "t1").is_err());
        assert!(!session_store::folder(&dir.0, "Gurren", "app", "s1").exists());
    }

    #[test]
    fn records_are_listed_newest_first_and_scoped_to_one_project() {
        let dir = TempDir::new("list");
        for id in ["20261220-090000-codex-0001", "20261222-090000-codex-0002"] {
            update(
                &dir.0,
                id,
                &update_with_goal(id),
                facts("app", "Gurren"),
                "t",
            )
            .expect("save");
        }
        update(
            &dir.0,
            "20261223-090000-codex-0003",
            &update_with_goal("other"),
            facts("api", "OBAAS"),
            "t",
        )
        .expect("save");
        let ids: Vec<_> = list(&dir.0, "Gurren", "app")
            .expect("list")
            .into_iter()
            .map(|record| record.id)
            .collect();
        assert_eq!(
            ids,
            vec!["20261222-090000-codex-0002", "20261220-090000-codex-0001"]
        );
        assert!(list(&dir.0, "Gurren", "missing").expect("list").is_empty());
    }

    #[test]
    fn unsafe_names_cannot_leave_the_memory_root() {
        let dir = TempDir::new("unsafe");
        assert!(
            update(
                &dir.0,
                "../x",
                &update_with_goal("g"),
                facts("app", "Gurren"),
                "t"
            )
            .is_err()
        );
        assert!(
            update(
                &dir.0,
                "s1",
                &update_with_goal("g"),
                facts("../app", "Gurren"),
                "t"
            )
            .is_err()
        );
        assert!(read(&dir.0, "Gurren", "app", "../../etc").is_err());
    }
}
