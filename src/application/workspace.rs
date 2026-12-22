use crate::adapters::workspace_fs;
use grep_regex::RegexMatcherBuilder;
use grep_searcher::{SearcherBuilder, sinks::UTF8};
use std::collections::BTreeSet;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

const MAX_RESULTS: usize = 100;
const MAX_MATCH_SNIPPET_BYTES: usize = 2048;
const MAX_READ_BYTES: usize = 128 * 1024;
const MAX_READ_LINES: usize = 500;

#[derive(Debug, Eq, Ord, PartialEq, PartialOrd)]
struct SearchHit {
    path: String,
    line_number: u64,
    snippet: String,
}

/// Read-only project access shared by harness protocols and CLI commands.
pub struct Workspace {
    root: PathBuf,
}

impl Workspace {
    pub fn open(root: &Path) -> Result<Self, String> {
        let root = root
            .canonicalize()
            .map_err(|error| format!("cannot resolve workspace {}: {error}", root.display()))?;
        if !root.is_dir() {
            return Err(format!("workspace is not a directory: {}", root.display()));
        }
        Ok(Self { root })
    }

    pub fn files(&self, limit: usize) -> Vec<String> {
        workspace_fs::text_files(&self.root, Some(limit.clamp(1, MAX_RESULTS)))
            .into_iter()
            .filter(|path| !is_sensitive_path(path))
            .filter_map(|path| path.strip_prefix(&self.root).ok().map(display_path))
            .collect()
    }

    /// Reads a bounded line window, so large files remain navigable.
    pub fn read(
        &self,
        input: &str,
        start_line: usize,
        line_count: usize,
    ) -> Result<String, String> {
        let path = self.scoped_path(input)?;
        if is_sensitive_path(&path) {
            return Err("refusing to read a secret-like file".into());
        }

        let file =
            workspace_fs::open(&path).map_err(|error| format!("cannot open file: {error}"))?;
        let mut reader = BufReader::new(file);
        if !discard_lines(&mut reader, start_line.saturating_sub(1))
            .map_err(|error| format!("cannot seek to line {start_line}: {error}"))?
        {
            return Ok(String::new());
        }

        let line_count = line_count.clamp(1, MAX_READ_LINES);
        let mut bounded = reader.take((MAX_READ_BYTES + 1) as u64);
        let mut output = Vec::new();
        let mut line = Vec::new();
        let mut lines_read = 0;
        while lines_read < line_count {
            line.clear();
            if bounded
                .read_until(b'\n', &mut line)
                .map_err(|error| format!("cannot read file: {error}"))?
                == 0
            {
                break;
            }
            if output.len() + line.len() > MAX_READ_BYTES {
                let remaining = MAX_READ_BYTES.saturating_sub(output.len());
                output.extend_from_slice(&line[..remaining.min(line.len())]);
                output.extend_from_slice(b"\n[Output truncated. Request a later line window.]\n");
                break;
            }
            output.extend_from_slice(&line);
            lines_read += 1;
        }
        Ok(String::from_utf8_lossy(&output).into_owned())
    }

    /// Searches files concurrently with ripgrep's walker and line searcher.
    pub fn search(&self, query: &str, limit: usize) -> Result<Vec<String>, String> {
        if query.trim().is_empty() {
            return Err("query is required".into());
        }
        let limit = limit.clamp(1, MAX_RESULTS);
        let mut matcher_builder = RegexMatcherBuilder::new();
        matcher_builder.fixed_strings(true).case_insensitive(true);
        let matcher = matcher_builder
            .build(query)
            .map_err(|error| format!("cannot build search matcher: {error}"))?;
        let matcher = Arc::new(matcher);
        let root = self.root.clone();
        let hits = Arc::new(Mutex::new(BTreeSet::<SearchHit>::new()));
        let worker_factory = {
            let matcher = Arc::clone(&matcher);
            let root = root.clone();
            let hits = Arc::clone(&hits);
            move || {
                let matcher = Arc::clone(&matcher);
                let root = root.clone();
                let hits = Arc::clone(&hits);
                let mut searcher = SearcherBuilder::new().line_number(true).build();
                move |path: &Path| {
                    if is_sensitive_path(path) {
                        return;
                    }
                    let relative = path.strip_prefix(&root).unwrap_or(path);
                    let display = display_path(relative);
                    let hits = Arc::clone(&hits);
                    let sink = UTF8(move |line_number, line: &str| {
                        let line = line.trim_end();
                        let snippet = truncate_utf8(line, MAX_MATCH_SNIPPET_BYTES);
                        let snippet = if snippet.len() < line.len() {
                            format!("{snippet}…")
                        } else {
                            snippet.to_owned()
                        };
                        let hit = SearchHit {
                            path: display.clone(),
                            line_number,
                            snippet,
                        };
                        if let Ok(mut hits) = hits.lock() {
                            hits.insert(hit);
                            if hits.len() > limit {
                                hits.pop_last();
                            }
                        }
                        Ok(true)
                    });
                    // A single unreadable, binary, or changing file does not abort a search.
                    let _ = searcher.search_path(matcher.as_ref(), path, sink);
                }
            }
        };
        workspace_fs::visit_parallel(&self.root, worker_factory);

        let hits = hits
            .lock()
            .map_err(|_| "search result collection was interrupted".to_owned())?;
        Ok(hits
            .iter()
            .map(|hit| format!("{}:{}:{}", hit.path, hit.line_number, hit.snippet))
            .collect())
    }

    fn scoped_path(&self, input: &str) -> Result<PathBuf, String> {
        let candidate = self.root.join(input);
        let canonical = candidate
            .canonicalize()
            .map_err(|error| format!("cannot resolve path: {error}"))?;
        if !canonical.starts_with(&self.root) {
            return Err("path is outside the active project workspace".into());
        }
        if !canonical.is_file() {
            return Err("path is not a file".into());
        }
        Ok(canonical)
    }
}

fn discard_lines(reader: &mut impl BufRead, mut remaining: usize) -> io::Result<bool> {
    while remaining > 0 {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(false);
        }
        let newline_offsets = buffer
            .iter()
            .enumerate()
            .filter_map(|(index, byte)| (*byte == b'\n').then_some(index));
        let mut consumed = 0;
        for offset in newline_offsets {
            consumed = offset + 1;
            remaining -= 1;
            if remaining == 0 {
                break;
            }
        }
        if consumed == 0 {
            let length = buffer.len();
            reader.consume(length);
        } else {
            reader.consume(consumed);
        }
    }
    Ok(true)
}

fn truncate_utf8(value: &str, max_bytes: usize) -> &str {
    if value.len() <= max_bytes {
        return value;
    }
    let mut end = max_bytes;
    while !value.is_char_boundary(end) {
        end -= 1;
    }
    &value[..end]
}

fn is_sensitive_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return true;
    };
    let lower = name.to_ascii_lowercase();
    (lower.starts_with(".env") && lower != ".env.example")
        || [
            ".pem",
            ".key",
            ".p12",
            ".pfx",
            ".keystore",
            ".netrc",
            ".npmrc",
            ".pypirc",
        ]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
        || matches!(
            lower.as_str(),
            "id_rsa"
                | "id_ed25519"
                | "credentials"
                | "credentials.json"
                | "secrets.json"
                | ".git-credentials"
        )
}

fn display_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}
