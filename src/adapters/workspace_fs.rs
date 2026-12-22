use ignore::{DirEntry, Error as WalkError, WalkBuilder, WalkState};
use std::fs::File;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// Lists source candidates in deterministic order while honoring project ignore files.
pub fn text_files(root: &Path, limit: Option<usize>) -> Vec<PathBuf> {
    walk_builder(root)
        .build()
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
        .map(|entry| entry.into_path())
        .filter(|path| !is_probably_binary(path))
        .take(limit.unwrap_or(usize::MAX))
        .collect()
}

/// Visits matching files concurrently. Each worker can keep reusable search state.
pub fn visit_parallel<Factory, Worker>(root: &Path, factory: Factory)
where
    Factory: Fn() -> Worker + Send + Sync + 'static,
    Worker: FnMut(&Path) + Send + 'static,
{
    let factory = Arc::new(factory);
    walk_builder(root).build_parallel().run(move || {
        let mut visit = factory();
        Box::new(move |entry: Result<DirEntry, WalkError>| {
            if let Ok(entry) = entry
                && entry.file_type().is_some_and(|kind| kind.is_file())
            {
                visit(entry.path());
            }
            WalkState::Continue
        })
    });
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

fn walk_builder(root: &Path) -> WalkBuilder {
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
