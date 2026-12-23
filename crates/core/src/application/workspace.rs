//! Read-only access to a project checkout, for a peer that cannot reach it
//! with its own tools: list, search, and read files. Paths stay inside the
//! project, symbolic links are never followed, secret-like files and the
//! context policy's denied paths never come back, and every result is
//! bounded. Search streams through files with no whole-file size cutoff.

use crate::adapters::workspace_fs::{self, is_skipped_directory};
use crate::domain::policy::{Action, Decision, Policy};
use grep_regex::RegexMatcherBuilder;
use grep_searcher::sinks::Lossy;
use grep_searcher::{BinaryDetection, SearcherBuilder};
use serde::{Deserialize, Serialize};
use std::fs::File;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Component, Path, PathBuf};

/// Most files or matches one answer holds.
pub const MAX_RESULTS: usize = 200;
/// Most bytes of matched lines one search returns.
const MAX_SEARCH_BYTES: usize = 64 * 1024;
/// Longest matched line returned.
const MAX_LINE_BYTES: usize = 500;
/// Most lines and bytes one read returns.
pub const MAX_READ_LINES: usize = 500;
const MAX_READ_BYTES: usize = 128 * 1024;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Listing {
    pub files: Vec<String>,
    /// More files matched than were returned.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Hit {
    pub path: String,
    pub line: u64,
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Matches {
    pub hits: Vec<Hit>,
    /// The search stopped at a bound before the end of the checkout.
    pub truncated: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Excerpt {
    pub path: String,
    /// The first line returned, counted from 1.
    pub offset: usize,
    pub lines: usize,
    pub text: String,
    /// The file goes on after the excerpt.
    pub more: bool,
}

/// A search request.
pub struct Query<'a> {
    pub text: &'a str,
    pub regex: bool,
    pub glob: Option<&'a str>,
    pub limit: usize,
}

pub struct Workspace {
    root: PathBuf,
    policy: Option<Policy>,
}

impl Workspace {
    /// The checkout at `root`, filtered by the context `policy`.
    pub fn open(root: &Path, policy: Option<Policy>) -> Result<Workspace, String> {
        let metadata = std::fs::symlink_metadata(root)
            .map_err(|error| format!("cannot open the checkout {}: {error}", root.display()))?;
        if !metadata.is_dir() {
            return Err(format!(
                "the checkout {} is not a directory",
                root.display()
            ));
        }
        Ok(Workspace {
            root: root.to_path_buf(),
            policy,
        })
    }

    /// Files under `path` (the whole checkout by default) whose path or
    /// name matches `glob`, in path order.
    pub fn files(
        &self,
        path: Option<&str>,
        glob: Option<&str>,
        limit: usize,
    ) -> Result<Listing, String> {
        let start = match path {
            Some(path) if !path.is_empty() && path != "." => self.scoped(path)?,
            _ => self.root.clone(),
        };
        if !std::fs::symlink_metadata(&start).is_ok_and(|metadata| metadata.is_dir()) {
            return Err(format!("`{}` is not a directory", path.unwrap_or(".")));
        }
        let filter = glob.map(Filter::new).transpose()?;
        let limit = limit.clamp(1, MAX_RESULTS);
        let mut files = Vec::new();
        let mut truncated = false;
        for (_, relative) in self.visible_files(&start) {
            if !filter
                .as_ref()
                .is_none_or(|filter| filter.matches(&relative))
            {
                continue;
            }
            if files.len() == limit {
                truncated = true;
                break;
            }
            files.push(relative);
        }
        Ok(Listing { files, truncated })
    }

    /// Lines matching `query` (a literal by default, smart case), in path
    /// order, until `limit` matches or the byte bound. Binary files are
    /// skipped.
    pub fn search(&self, query: &Query<'_>) -> Result<Matches, String> {
        if query.text.trim().is_empty() {
            return Err("query is required".to_owned());
        }
        let matcher = RegexMatcherBuilder::new()
            .fixed_strings(!query.regex)
            .case_smart(true)
            .build(query.text)
            .map_err(|error| format!("invalid search pattern: {error}"))?;
        let filter = query.glob.map(Filter::new).transpose()?;
        let limit = query.limit.clamp(1, MAX_RESULTS);
        let mut searcher = SearcherBuilder::new()
            .line_number(true)
            .binary_detection(BinaryDetection::quit(0))
            .build();
        let mut hits = Vec::new();
        let mut bytes = 0;
        let mut truncated = false;
        for (path, relative) in self.visible_files(&self.root) {
            if truncated {
                break;
            }
            if !filter
                .as_ref()
                .is_none_or(|filter| filter.matches(&relative))
            {
                continue;
            }
            let sink = Lossy(|line, text: &str| {
                if hits.len() == limit || bytes >= MAX_SEARCH_BYTES {
                    truncated = true;
                    return Ok(false);
                }
                let text = clip(text.trim_end(), MAX_LINE_BYTES);
                bytes += relative.len() + text.len();
                hits.push(Hit {
                    path: relative.clone(),
                    line,
                    text,
                });
                Ok(true)
            });
            // An unreadable or changing file does not stop the search.
            let _ = searcher.search_path(&matcher, &path, sink);
        }
        Ok(Matches { hits, truncated })
    }

    /// Up to `lines` lines of `path` from line `offset` (from 1), streamed:
    /// the lines before are skipped without being kept.
    pub fn read(&self, path: &str, offset: usize, lines: usize) -> Result<Excerpt, String> {
        let full = self.scoped(path)?;
        let relative = display(Path::new(path.trim_start_matches(['/', '\\'])));
        if !std::fs::symlink_metadata(&full).is_ok_and(|metadata| metadata.is_file()) {
            return Err(format!("`{relative}` is not a file"));
        }
        if self.hidden(&full, &relative) {
            return Err(format!("`{relative}` is not readable through Igris"));
        }
        if workspace_fs::is_binary(&full) {
            return Err(format!("`{relative}` is a binary file"));
        }
        let offset = offset.max(1);
        let wanted = lines.clamp(1, MAX_READ_LINES);
        let file =
            File::open(&full).map_err(|error| format!("cannot open `{relative}`: {error}"))?;
        let mut reader = BufReader::new(file);
        let mut excerpt = Excerpt {
            path: relative.clone(),
            offset,
            lines: 0,
            text: String::new(),
            more: false,
        };
        if !skip_lines(&mut reader, offset - 1)
            .map_err(|error| format!("cannot read `{relative}`: {error}"))?
        {
            return Ok(excerpt);
        }
        let mut output = Vec::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = (&mut reader)
                .take((MAX_READ_BYTES + 1) as u64)
                .read_until(b'\n', &mut line)
                .map_err(|error| format!("cannot read `{relative}`: {error}"))?;
            if read == 0 {
                break;
            }
            if excerpt.lines == wanted || output.len() + line.len() > MAX_READ_BYTES {
                excerpt.more = true;
                break;
            }
            output.extend_from_slice(&line);
            excerpt.lines += 1;
        }
        excerpt.text = String::from_utf8_lossy(&output).into_owned();
        Ok(excerpt)
    }

    /// Visible files under `start`: full path and `/`-separated path
    /// relative to the checkout.
    fn visible_files(&self, start: &Path) -> impl Iterator<Item = (PathBuf, String)> + '_ {
        workspace_fs::walk(start)
            .filter_map(Result::ok)
            .filter(|entry| entry.file_type().is_some_and(|kind| kind.is_file()))
            .filter_map(move |entry| {
                let relative = display(entry.path().strip_prefix(&self.root).ok()?);
                let path = entry.into_path();
                (!self.hidden(&path, &relative)).then_some((path, relative))
            })
    }

    /// Whether a file never comes back: secret-like, inside a skipped
    /// directory, or denied by the context policy (matched on the relative
    /// and the full path).
    fn hidden(&self, full: &Path, relative: &str) -> bool {
        let parts: Vec<&str> = relative.split('/').collect();
        let (name, dirs) = parts.split_last().expect("split yields one part");
        if is_secret_like(name) || dirs.iter().any(|dir| is_skipped_directory(dir)) {
            return true;
        }
        self.policy.as_ref().is_some_and(|policy| {
            let full = full.display().to_string();
            [relative, full.as_str()]
                .into_iter()
                .any(|path| matches!(policy.evaluate(Action::Read(path)), Decision::Deny(_)))
        })
    }

    /// `path` joined to the checkout, refused when it leaves it or passes
    /// through a symbolic link.
    fn scoped(&self, path: &str) -> Result<PathBuf, String> {
        let outside = || format!("`{path}` is outside the project");
        let relative = Path::new(path.trim_start_matches(['/', '\\']));
        let mut full = self.root.clone();
        for component in relative.components() {
            match component {
                Component::Normal(part) => full.push(part),
                Component::CurDir => {}
                _ => return Err(outside()),
            }
            if std::fs::symlink_metadata(&full)
                .is_ok_and(|metadata| metadata.file_type().is_symlink())
            {
                return Err(format!("`{path}` goes through a symbolic link"));
            }
        }
        Ok(full)
    }
}

/// A glob on the relative path, or on the file name when it has no `/`.
struct Filter {
    matcher: globset::GlobMatcher,
    on_name: bool,
}

impl Filter {
    fn new(glob: &str) -> Result<Filter, String> {
        let matcher = globset::GlobBuilder::new(glob)
            .literal_separator(true)
            .build()
            .map_err(|error| format!("invalid glob `{glob}`: {error}"))?
            .compile_matcher();
        Ok(Filter {
            matcher,
            on_name: !glob.contains('/'),
        })
    }

    fn matches(&self, relative: &str) -> bool {
        let candidate = if self.on_name {
            relative.rsplit('/').next().unwrap_or(relative)
        } else {
            relative
        };
        self.matcher.is_match(candidate)
    }
}

/// Files that hold secrets by name: environment files, keys and
/// certificates, credential stores.
pub fn is_secret_like(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    (lower.starts_with(".env") && lower != ".env.example")
        || [
            ".pem",
            ".key",
            ".p12",
            ".pfx",
            ".keystore",
            ".jks",
            ".crt",
            ".cer",
            ".der",
            ".kdbx",
        ]
        .iter()
        .any(|suffix| lower.ends_with(suffix))
        || matches!(
            lower.as_str(),
            "id_rsa"
                | "id_dsa"
                | "id_ecdsa"
                | "id_ed25519"
                | ".netrc"
                | ".npmrc"
                | ".pypirc"
                | ".git-credentials"
                | "credentials"
                | "credentials.json"
                | "secrets.json"
                | "secrets.yaml"
                | "secrets.yml"
        )
}

/// Skips `count` lines; false when the file ends first.
fn skip_lines(reader: &mut impl BufRead, mut count: usize) -> io::Result<bool> {
    while count > 0 {
        let buffer = reader.fill_buf()?;
        if buffer.is_empty() {
            return Ok(false);
        }
        let mut consumed = buffer.len();
        for (index, byte) in buffer.iter().enumerate() {
            if *byte == b'\n' {
                count -= 1;
                if count == 0 {
                    consumed = index + 1;
                    break;
                }
            }
        }
        reader.consume(consumed);
    }
    Ok(true)
}

fn clip(text: &str, limit: usize) -> String {
    if text.len() <= limit {
        return text.to_owned();
    }
    let mut end = limit;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}…", &text[..end])
}

fn display(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::domain::policy::PolicyRules;
    use std::fs;

    struct Checkout(PathBuf);

    impl Checkout {
        fn new(name: &str) -> Checkout {
            let root =
                std::env::temp_dir().join(format!("igris-workspace-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(root.join("src")).expect("src");
            fs::create_dir_all(root.join("config")).expect("config");
            fs::create_dir_all(root.join(".ssh")).expect("ssh");
            fs::write(
                root.join("src/main.rs"),
                "fn main() {\n    let token = 1;\n}\n",
            )
            .expect("main");
            fs::write(root.join("src/lib.rs"), "pub fn token() {}\n").expect("lib");
            fs::write(root.join("README.md"), "A token of thanks\n").expect("readme");
            fs::write(root.join(".env"), "TOKEN=secret\n").expect("env");
            fs::write(root.join("config/server.pem"), "token pem\n").expect("pem");
            fs::write(root.join(".ssh/config"), "token ssh\n").expect("ssh config");
            fs::write(root.join("config/private.toml"), "token private\n").expect("private");
            fs::write(root.join("image.bin"), b"token\0binary").expect("binary");
            Checkout(root)
        }

        fn open(&self) -> Workspace {
            let rules: PolicyRules =
                toml::from_str("schema_version = 1\n[paths]\ndeny = [\"config/private.*\"]\n")
                    .expect("rules");
            Workspace::open(&self.0, Some(Policy::compile(&rules).expect("policy"))).expect("open")
        }
    }

    impl Drop for Checkout {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn search(workspace: &Workspace, text: &str, regex: bool, limit: usize) -> Matches {
        workspace
            .search(&Query {
                text,
                regex,
                glob: None,
                limit,
            })
            .expect("search")
    }

    #[test]
    fn secret_like_and_denied_files_never_come_back() {
        let checkout = Checkout::new("hidden");
        let workspace = checkout.open();
        let listed = workspace.files(None, None, 100).expect("files").files;
        assert_eq!(
            listed,
            ["README.md", "image.bin", "src/lib.rs", "src/main.rs"]
        );
        let found: Vec<String> = search(&workspace, "token", false, 100)
            .hits
            .into_iter()
            .map(|hit| hit.path)
            .collect();
        assert_eq!(
            found,
            ["README.md", "src/lib.rs", "src/main.rs"],
            "binary skipped too"
        );
        for path in [
            ".env",
            "config/server.pem",
            ".ssh/config",
            "config/private.toml",
        ] {
            assert!(workspace.read(path, 1, 10).is_err(), "{path} was readable");
        }
    }

    #[test]
    fn paths_stay_inside_the_project() {
        let checkout = Checkout::new("scope");
        let workspace = checkout.open();
        for path in [
            "../outside.txt",
            "src/../../x",
            "C:/Windows/win.ini",
            "\\\\server\\share",
        ] {
            assert!(workspace.read(path, 1, 10).is_err(), "{path}");
        }
        assert!(workspace.files(Some(".."), None, 10).is_err());
        assert_eq!(
            workspace.read("/src/lib.rs", 1, 10).expect("rooted").lines,
            1
        );
    }

    #[test]
    fn symbolic_links_are_not_followed() {
        let checkout = Checkout::new("links");
        let outside = checkout.0.with_extension("outside");
        fs::create_dir_all(&outside).expect("outside");
        fs::write(outside.join("leak.txt"), "token outside\n").expect("leak");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&outside, checkout.0.join("linked")).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_dir(&outside, checkout.0.join("linked")).is_ok();
        if linked {
            let workspace = checkout.open();
            assert!(workspace.read("linked/leak.txt", 1, 10).is_err());
            assert!(workspace.files(Some("linked"), None, 10).is_err());
            let listed = workspace.files(None, None, 100).expect("files").files;
            assert!(
                !listed.iter().any(|path| path.contains("leak")),
                "{listed:?}"
            );
            assert!(search(&workspace, "outside", false, 10).hits.is_empty());
        } else {
            eprintln!("symbolic links cannot be created here; link checks skipped");
        }
        let _ = fs::remove_dir_all(&outside);
    }

    #[test]
    fn listings_take_a_folder_and_a_glob_and_stop_at_their_limit() {
        let checkout = Checkout::new("listing");
        let workspace = checkout.open();
        let rust = workspace.files(None, Some("*.rs"), 100).expect("glob");
        assert_eq!(rust.files, ["src/lib.rs", "src/main.rs"]);
        let folder = workspace.files(Some("src"), None, 1).expect("folder");
        assert_eq!(
            (folder.files.as_slice(), folder.truncated),
            (&["src/lib.rs".to_owned()][..], true)
        );
        assert!(workspace.files(None, Some("["), 10).is_err());
    }

    #[test]
    fn search_takes_regexes_and_stops_at_its_limit() {
        let checkout = Checkout::new("search");
        let workspace = checkout.open();
        let regex = search(&workspace, r"let \w+ = \d", true, 10);
        assert_eq!(
            regex.hits,
            [Hit {
                path: "src/main.rs".into(),
                line: 2,
                text: "    let token = 1;".into()
            }]
        );
        let literal = search(&workspace, "(", false, 10);
        assert_eq!(
            literal.hits.len(),
            2,
            "a literal is not a regex: {literal:?}"
        );
        let bounded = search(&workspace, "token", false, 2);
        assert_eq!((bounded.hits.len(), bounded.truncated), (2, true));
        assert!(
            workspace
                .search(&Query {
                    text: " ",
                    regex: false,
                    glob: None,
                    limit: 5
                })
                .is_err()
        );
    }

    #[test]
    fn a_large_file_is_searched_to_its_end_and_read_by_window() {
        let checkout = Checkout::new("large");
        let mut text = "filler line\n".repeat(400_000);
        text.push_str("needle at the end\n");
        fs::write(checkout.0.join("big.log"), &text).expect("big");
        let workspace = checkout.open();
        let found = search(&workspace, "needle", false, 5);
        assert_eq!(found.hits[0].line, 400_001, "{found:?}");
        let window = workspace.read("big.log", 400_000, 5).expect("read");
        assert_eq!((window.lines, window.more), (2, false));
        assert_eq!(window.text, "filler line\nneedle at the end\n");
        let head = workspace.read("big.log", 1, 3).expect("head");
        assert_eq!((head.lines, head.more), (3, true));
        let past = workspace.read("big.log", 900_000, 5).expect("past the end");
        assert_eq!(past.lines, 0);
        assert!(workspace.read("image.bin", 1, 5).is_err(), "binary read");
    }
}
