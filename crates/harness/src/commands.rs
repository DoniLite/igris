//! Command files Igris writes in a harness's own commands folder (spec 0025
//! R5): one per workspace skill, for harnesses that do not offer skills as
//! `/` commands themselves. Igris owns a file while it still holds what
//! Igris wrote; a file someone else made is never touched (a name clash),
//! and a file the person edited is left to them.

use crate::apply::write_atomically;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};

/// One command file Igris should hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wanted {
    pub path: PathBuf,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Step {
    Write,
    Remove,
    Keep,
    /// A file Igris did not write holds the name.
    Clash,
    /// Igris's file was changed in place: the person's now.
    Edited,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Planned {
    pub path: PathBuf,
    /// What a write puts there.
    pub text: Option<String>,
    pub step: Step,
}

/// What Igris wrote, in `<state>/setup/commands.json`.
#[derive(Debug, Default, Serialize, Deserialize)]
struct State {
    #[serde(default)]
    written: Vec<Written>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Written {
    path: PathBuf,
    text: String,
}

fn state_path(state_dir: &Path) -> PathBuf {
    state_dir.join("setup").join("commands.json")
}

fn load(state_dir: &Path) -> Result<State, String> {
    match fs::read_to_string(state_path(state_dir)) {
        Ok(text) => serde_json::from_str(&text)
            .map_err(|error| format!("{}: {error}", state_path(state_dir).display())),
        Err(_) => Ok(State::default()),
    }
}

/// What to do so that exactly `wanted` is held, among the files Igris
/// wrote before.
pub fn plan(wanted: &[Wanted], state_dir: &Path) -> Result<Vec<Planned>, String> {
    let state = load(state_dir)?;
    let recorded = |path: &Path| state.written.iter().find(|written| written.path == path);
    let mut planned = Vec::new();
    for item in wanted {
        let present = fs::read_to_string(&item.path).ok();
        let step = match (recorded(&item.path), present.as_deref()) {
            (_, None) => Step::Write,
            (Some(written), Some(text)) if text == written.text => {
                if text == item.text {
                    Step::Keep
                } else {
                    Step::Write
                }
            }
            (Some(_), Some(_)) => Step::Edited,
            (None, Some(text)) if text == item.text => Step::Keep,
            (None, Some(_)) => Step::Clash,
        };
        planned.push(Planned {
            path: item.path.clone(),
            text: Some(item.text.clone()),
            step,
        });
    }
    for written in &state.written {
        if wanted.iter().any(|item| item.path == written.path) {
            continue;
        }
        let step = match fs::read_to_string(&written.path) {
            Ok(text) if text == written.text => Step::Remove,
            Ok(_) => Step::Edited,
            Err(_) => continue,
        };
        planned.push(Planned {
            path: written.path.clone(),
            text: None,
            step,
        });
    }
    Ok(planned)
}

/// Carries out `planned` and records what Igris holds now.
pub fn apply(planned: &[Planned], state_dir: &Path) -> Result<(), String> {
    let mut written = Vec::new();
    for item in planned {
        match (&item.step, &item.text) {
            (Step::Write, Some(text)) => {
                if let Some(parent) = item.path.parent() {
                    fs::create_dir_all(parent)
                        .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
                }
                write_atomically(&item.path, text)?;
                written.push(Written {
                    path: item.path.clone(),
                    text: text.clone(),
                });
            }
            (Step::Keep, Some(text)) => written.push(Written {
                path: item.path.clone(),
                text: text.clone(),
            }),
            (Step::Remove, _) => fs::remove_file(&item.path)
                .map_err(|error| format!("cannot remove {}: {error}", item.path.display()))?,
            _ => {}
        }
    }
    let file = state_path(state_dir);
    if let Some(parent) = file.parent() {
        fs::create_dir_all(parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
    }
    let text =
        serde_json::to_string_pretty(&State { written }).map_err(|error| error.to_string())?;
    write_atomically(&file, &text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("igris-commands-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("dir");
        dir
    }

    fn steps(planned: &[Planned]) -> Vec<(String, Step)> {
        planned
            .iter()
            .map(|item| {
                let name = item
                    .path
                    .file_name()
                    .expect("name")
                    .to_string_lossy()
                    .into_owned();
                (name, item.step.clone())
            })
            .collect()
    }

    #[test]
    fn igris_writes_updates_and_removes_only_its_own_files() {
        let dir = scratch("own");
        let (state, folder) = (dir.join("state"), dir.join("commands"));
        let want = |name: &str, text: &str| Wanted {
            path: folder.join(format!("{name}.md")),
            text: text.to_owned(),
        };
        fs::create_dir_all(&folder).expect("folder");
        fs::write(folder.join("review.md"), "the person's own").expect("theirs");
        let first = plan(&[want("pdf", "v1"), want("review", "igris")], &state).expect("plan");
        assert_eq!(
            steps(&first),
            [
                ("pdf.md".to_owned(), Step::Write),
                ("review.md".to_owned(), Step::Clash)
            ]
        );
        apply(&first, &state).expect("apply");
        assert_eq!(
            fs::read_to_string(folder.join("pdf.md")).expect("pdf"),
            "v1"
        );
        assert_eq!(
            fs::read_to_string(folder.join("review.md")).expect("kept"),
            "the person's own"
        );
        let changed = plan(&[want("pdf", "v2")], &state).expect("changed");
        assert_eq!(steps(&changed), [("pdf.md".to_owned(), Step::Write)]);
        apply(&changed, &state).expect("apply");
        assert_eq!(
            steps(&plan(&[want("pdf", "v2")], &state).expect("same")),
            [("pdf.md".to_owned(), Step::Keep)]
        );
        let gone = plan(&[], &state).expect("gone");
        assert_eq!(steps(&gone), [("pdf.md".to_owned(), Step::Remove)]);
        apply(&gone, &state).expect("apply");
        assert!(!folder.join("pdf.md").exists());
        assert!(folder.join("review.md").exists(), "never Igris's");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_the_person_edited_is_theirs() {
        let dir = scratch("edited");
        let (state, path) = (dir.join("state"), dir.join("commands/pdf.md"));
        let wanted = [Wanted {
            path: path.clone(),
            text: "v1".to_owned(),
        }];
        apply(&plan(&wanted, &state).expect("plan"), &state).expect("apply");
        fs::write(&path, "v1 with my notes").expect("edit");
        let later = [Wanted {
            path: path.clone(),
            text: "v2".to_owned(),
        }];
        assert_eq!(
            steps(&plan(&later, &state).expect("plan")),
            [("pdf.md".to_owned(), Step::Edited)]
        );
        assert_eq!(
            steps(&plan(&[], &state).expect("plan")),
            [("pdf.md".to_owned(), Step::Edited)]
        );
        apply(&plan(&[], &state).expect("plan"), &state).expect("apply");
        assert_eq!(fs::read_to_string(&path).expect("kept"), "v1 with my notes");
        let _ = fs::remove_dir_all(&dir);
    }
}
