//! Shared machinery for harness configuration adapters.
//!
//! An adapter renders a context policy into entries of JSON lists in one
//! harness configuration file. Igris records the entries it added and later
//! replaces only those, so entries a person wrote are never changed.

pub mod apply;
pub mod merge;

use igris_core::domain::policy::PolicyRules;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// One harness configuration adapter.
#[derive(Debug, Clone, Copy)]
pub struct Adapter {
    /// Harness id, also the name of its Igris state directory.
    pub name: &'static str,
    /// The project-local configuration file Igris writes into.
    pub config_file: fn(project_root: &Path) -> PathBuf,
    pub render: fn(rules: &PolicyRules) -> Result<Rendered, String>,
}

/// The entries one policy produces for a harness.
#[derive(Debug, Default, PartialEq)]
pub struct Rendered {
    pub lists: Vec<ManagedList>,
    /// Policy rules the harness cannot enforce, reported to the user.
    pub gaps: Vec<String>,
}

/// Entries Igris wants in the JSON list at `path` (object keys from the
/// document root, for example `["permissions", "deny"]`).
#[derive(Debug, Clone, PartialEq)]
pub struct ManagedList {
    pub path: Vec<&'static str>,
    pub entries: Vec<Value>,
}
