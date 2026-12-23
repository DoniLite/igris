//! Whole files Igris owns, such as a systemd unit or a LaunchAgent:
//! written when missing, replaced or removed only while they still hold
//! what Igris wrote.

use super::*;
use crate::merge::{Owned, Plan};
use serde_json::Value;
use std::path::Path;

pub(super) fn plan_whole(
    path: &Path,
    content: &str,
    previous: &Owned,
    current: Option<&str>,
    remove: bool,
) -> Plan {
    let name = Value::String(
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    );
    let mine = previous.keys.get(WHOLE_KEY).and_then(Value::as_str);
    let owning = |text: &str| Owned {
        keys: [(WHOLE_KEY.to_owned(), Value::String(text.to_owned()))].into(),
        ..Owned::default()
    };
    let mut plan = Plan {
        document: None,
        owned: Owned::default(),
        added: Vec::new(),
        removed: Vec::new(),
        kept: Vec::new(),
    };
    match (current, remove) {
        (None, false) => {
            plan.document = Some(content.to_owned());
            plan.owned = owning(content);
            plan.added.push(name);
        }
        (None, true) => {}
        (Some(text), false) if text == content => plan.owned = owning(content),
        (Some(text), _) if mine == Some(text) => {
            plan.removed.push(name.clone());
            if !remove {
                plan.document = Some(content.to_owned());
                plan.owned = owning(content);
                plan.added.push(name);
            }
        }
        (Some(_), true) => {}
        (Some(_), false) => plan.kept.push(name.as_str().unwrap_or_default().to_owned()),
    }
    plan
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::setup::testing::*;
    use std::fs;

    fn whole(dir: &Path, content: &str) -> Setup {
        Setup {
            harness: "daemon",
            gaps: Vec::new(),
            files: vec![SetupFile {
                path: dir.join("igris.service"),
                format: Format::Whole(content.to_owned()),
                lists: Vec::new(),
                keys: Vec::new(),
            }],
            registrations: Vec::new(),
            manual: Vec::new(),
            notes: Vec::new(),
        }
    }

    #[test]
    fn a_whole_file_is_written_replaced_and_removed_while_igris_owns_it() {
        let dir = TempDir::new("whole");
        let state = dir.0.join("state");
        let path = dir.0.join("igris.service");
        apply(&whole(&dir.0, "v1\n"), &state, false);
        assert_eq!(fs::read_to_string(&path).expect("written"), "v1\n");
        assert!(
            apply(&whole(&dir.0, "v1\n"), &state, false)[0]
                .plan
                .changes_nothing()
        );
        apply(&whole(&dir.0, "v2\n"), &state, false);
        assert_eq!(fs::read_to_string(&path).expect("replaced"), "v2\n");
        apply(&whole(&dir.0, "v2\n"), &state, true);
        assert!(!path.exists());
    }

    #[test]
    fn a_whole_file_someone_wrote_or_edited_is_left_alone() {
        let dir = TempDir::new("whole-kept");
        let state = dir.0.join("state");
        let path = dir.0.join("igris.service");
        fs::write(&path, "mine\n").expect("person's file");
        let prepared = apply(&whole(&dir.0, "v1\n"), &state, false);
        assert_eq!(prepared[0].plan.kept, vec!["igris.service".to_owned()]);
        assert_eq!(fs::read_to_string(&path).expect("kept"), "mine\n");
        apply(&whole(&dir.0, "v1\n"), &state, true);
        assert_eq!(fs::read_to_string(&path).expect("kept"), "mine\n");

        fs::remove_file(&path).expect("reset");
        apply(&whole(&dir.0, "v1\n"), &state, false);
        fs::write(&path, "v1 edited\n").expect("edit");
        apply(&whole(&dir.0, "v2\n"), &state, false);
        apply(&whole(&dir.0, "v2\n"), &state, true);
        assert_eq!(fs::read_to_string(&path).expect("edited"), "v1 edited\n");
    }
}
