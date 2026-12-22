use ignore::WalkBuilder;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};

/// Lists source candidates in deterministic order while honoring project ignore files.
pub fn text_files(root: &Path, limit: Option<usize>) -> Vec<PathBuf> {
    let mut builder = WalkBuilder::new(root);
    builder
        .follow_links(false)
        // Hidden project configuration such as .github and .codex can be relevant.
        .hidden(false)
        .standard_filters(true)
        .sort_by_file_path(|left, right| left.cmp(right))
        .filter_entry(|entry| {
            if entry.depth() == 0 {
                return true;
            }
            let Some(name) = entry.file_name().to_str() else {
                return false;
            };
            !entry.file_type().is_some_and(|kind| kind.is_dir()) || !is_excluded_directory(name)
        });

    builder
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(|entry| entry.into_path())
        .filter(|path| !is_probably_binary(path))
        .take(limit.unwrap_or(usize::MAX))
        .collect()
}

/// Opens a file for bounded, streaming reads by the application layer.
pub fn open(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// Returns true when an initial sample contains a NUL byte.
pub fn is_probably_binary(path: &Path) -> bool {
    let Ok(file) = File::open(path) else {
        return true;
    };
    let mut sample = [0_u8; 8192];
    let Ok(read) = file.take(sample.len() as u64).read(&mut sample) else {
        return true;
    };
    sample[..read].contains(&0)
}

fn is_excluded_directory(name: &str) -> bool {
    matches!(
        name.to_ascii_lowercase().as_str(),
        ".git"
            | ".hg"
            | ".svn"
            | ".aws"
            | ".azure"
            | ".kube"
            | ".ssh"
            | "node_modules"
            | "target"
            | "dist"
            | "build"
            | "vendor"
            | "coverage"
            | "secrets"
            | "credentials"
            | ".venv"
            | "venv"
            | "__pycache__"
            | "bower_components"
            | ".next"
            | ".nuxt"
    )
}
