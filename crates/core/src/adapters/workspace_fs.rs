//! Walking a project checkout: ignore files honored, symbolic links never
//! followed, secret and generated directories skipped, deterministic order.

use ignore::{Walk, WalkBuilder};
use std::fs::File;
use std::io::Read;
use std::path::Path;

/// Directories never entered: secrets, version control, dependencies, and
/// build output.
const SKIPPED_DIRECTORIES: &[&str] = &[
    ".git",
    ".hg",
    ".svn",
    ".aws",
    ".azure",
    ".gnupg",
    ".kube",
    ".ssh",
    "secrets",
    "credentials",
    "node_modules",
    "target",
    "dist",
    "build",
    "vendor",
    "coverage",
    ".venv",
    "venv",
    "__pycache__",
    "bower_components",
    ".next",
    ".nuxt",
];

/// Whether a directory named `name` is never entered.
pub fn is_skipped_directory(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    SKIPPED_DIRECTORIES.contains(&lower.as_str())
}

/// The entries under `root`, sorted by path, without following links.
pub fn walk(root: &Path) -> Walk {
    let mut builder = WalkBuilder::new(root);
    builder
        .follow_links(false)
        // Hidden project configuration such as .github can be relevant.
        .hidden(false)
        .standard_filters(true)
        .require_git(false)
        .sort_by_file_path(|left, right| left.cmp(right))
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            let is_dir = entry.file_type().is_some_and(|kind| kind.is_dir());
            match entry.file_name().to_str() {
                Some(name) => !is_dir || !is_skipped_directory(name),
                None => false,
            }
        });
    builder.build()
}

/// Whether the first 8 KB of a file hold a NUL byte.
pub fn is_binary(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return true;
    };
    let mut sample = [0_u8; 8192];
    let Ok(read) = file.take(sample.len() as u64).read(&mut sample) else {
        return true;
    };
    sample[..read].contains(&0)
}
