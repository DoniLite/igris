//! Helpers for the setup tests.

use super::*;
use serde_json::json;
use std::cell::RefCell;
use std::fs;

pub(crate) fn setup(dir: &Path) -> Setup {
    Setup {
        harness: "claude-code",
        gaps: Vec::new(),
        files: vec![SetupFile {
            path: dir.join("home/settings.json"),
            format: Format::Json,
            lists: vec![ManagedList {
                path: vec!["hooks", "SessionStart"],
                entries: vec![json!({"hooks": [{"type": "command", "command": "igris"}]})],
            }],
            keys: vec![ManagedKey {
                path: crate::key_path(&["mcp", "igris"]),
                value: json!({"command": "igris"}),
            }],
        }],
        registrations: Vec::new(),
        manual: Vec::new(),
        notes: Vec::new(),
    }
}

pub(crate) fn document(path: &Path) -> Value {
    serde_json::from_str(&fs::read_to_string(path).expect("file")).expect("json")
}

pub(crate) fn apply(setup: &Setup, state: &Path, remove: bool) -> Vec<PreparedFile> {
    let files = prepare(setup, state, remove).expect("prepare");
    for file in &files {
        write(file).expect("write");
    }
    files
}

pub(crate) struct TempDir(pub(crate) PathBuf);

impl TempDir {
    pub(crate) fn new(name: &str) -> Self {
        let path = std::env::temp_dir().join(format!("igris-setup-{name}-{}", std::process::id()));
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

/// A fake `claude` CLI: `get` succeeds when the server is present.
pub(crate) struct FakeCli {
    pub(crate) present: RefCell<bool>,
    pub(crate) calls: RefCell<Vec<String>>,
}

impl FakeCli {
    pub(crate) fn new(present: bool) -> Self {
        FakeCli {
            present: RefCell::new(present),
            calls: RefCell::new(Vec::new()),
        }
    }

    pub(crate) fn run(&self, program: &str, args: &[String]) -> Result<bool, String> {
        self.calls
            .borrow_mut()
            .push(format!("{program} {}", args.join(" ")));
        Ok(match args[1].as_str() {
            "get" => *self.present.borrow(),
            "add-json" => !self.present.replace(true),
            "remove" => self.present.replace(false),
            _ => false,
        })
    }

    pub(crate) fn calls(&self) -> Vec<String> {
        self.calls
            .borrow()
            .iter()
            .map(|call| call.split(' ').nth(2).unwrap_or("").to_owned())
            .collect()
    }
}
