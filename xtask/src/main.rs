//! Repository tasks: `cargo xtask release` and `changes check` (see
//! `release.rs`), `cargo xtask site` (see `site.rs`), and the documentation. `cargo xtask docs` writes the generated documentation
//! (`docs/reference/mcp.md`, `llms.txt`, `llms-full.txt`) and the brand
//! assets (`assets/brand/*.svg`); `--check` fails
//! when it is stale, when a page has no front matter, when a page is
//! missing from `docs/SUMMARY.md`, or when the summary links a missing page.

mod brand;
mod changes;
mod notes;
mod release;
mod site;

use serde_json::Value;
use std::path::Path;

/// Where `llms.txt` links point until a site exists.
const BASE_URL: &str = "https://github.com/DoniLite/igris/blob/main/";

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("repository root");
    let done = match words.as_slice() {
        ["docs", ..] => None,
        ["site"] => Some(site_run(false, root)),
        ["site", "--check"] => Some(site_run(true, root)),
        ["release", "preview"] => Some(release::preview()),
        ["release", "prepare"] => Some(release::prepare(false)),
        ["release", "prepare", "--local"] => Some(release::prepare(true)),
        ["release", "notes", version, rest @ ..] => Some(release_notes(version, rest)),
        ["changes", "check", rest @ ..] => Some(changes_check(rest)),
        _ => {
            eprintln!("{USAGE}");
            std::process::exit(2);
        }
    };
    if let Some(done) = done {
        if let Err(error) = done {
            eprintln!("xtask: {error}");
            std::process::exit(1);
        }
        return;
    }
    let check = args.iter().any(|arg| arg == "--check");
    match run(check, root) {
        Ok(problems) if problems.is_empty() => {}
        Ok(problems) => {
            for problem in &problems {
                eprintln!("{problem}");
            }
            if check {
                eprintln!("run `cargo xtask docs` to regenerate, then fix what remains");
            }
            std::process::exit(1);
        }
        Err(error) => {
            eprintln!("xtask: {error}");
            std::process::exit(1);
        }
    }
}

const USAGE: &str = "usage: cargo xtask docs [--check] | site [--check] | release preview | release prepare [--local] | release notes VERSION [--repo OWNER/NAME] [--previous TAG] [--contributors LOGINS] | changes check [--base REF --head-ref NAME --body-file FILE]";

fn site_run(check: bool, root: &Path) -> Result<(), String> {
    let problems = site::run(check, root)?;
    if problems.is_empty() {
        return Ok(());
    }
    Err(problems.join("\n"))
}

/// `release notes` with its optional arguments.
fn release_notes(version: &str, rest: &[&str]) -> Result<(), String> {
    let (mut repo, mut previous, mut logins) = (None, None, None);
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        let value = words
            .next()
            .ok_or_else(|| format!("{word} needs a value\n{USAGE}"))?;
        match *word {
            "--repo" => repo = Some(*value),
            "--previous" => previous = Some(*value),
            "--contributors" => logins = Some(*value),
            _ => return Err(USAGE.to_owned()),
        }
    }
    release::notes(version, repo, previous, logins)
}

/// `changes check` with its optional pull request arguments.
fn changes_check(rest: &[&str]) -> Result<(), String> {
    let mut base = None;
    let mut head_ref = String::new();
    let mut body = String::new();
    let mut words = rest.iter();
    while let Some(word) = words.next() {
        let value = words
            .next()
            .ok_or_else(|| format!("{word} needs a value\n{USAGE}"))?;
        match *word {
            "--base" => base = Some(value.to_string()),
            "--head-ref" => head_ref = value.to_string(),
            "--body-file" => {
                body = std::fs::read_to_string(value)
                    .map_err(|error| format!("cannot read {value}: {error}"))?
            }
            _ => return Err(USAGE.to_owned()),
        }
    }
    release::check(base.as_deref(), &head_ref, &body)
}

/// A page's `title` and `description` from its leading `---` block.
fn front_matter(text: &str) -> Option<(String, String)> {
    let text = text.replace("\r\n", "\n");
    let rest = text.strip_prefix("---\n")?;
    let block = &rest[..rest.find("\n---\n")?];
    let mut title = None;
    let mut description = None;
    for line in block.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let value = value.trim().trim_matches('"').to_owned();
        match key.trim() {
            "title" if !value.is_empty() => title = Some(value),
            "description" if !value.is_empty() => description = Some(value),
            _ => {}
        }
    }
    Some((title?, description?))
}

/// A page without its front matter.
fn body(text: &str) -> String {
    let text = text.replace("\r\n", "\n");
    match text
        .strip_prefix("---\n")
        .and_then(|rest| rest.find("\n---\n").map(|end| &rest[end + 5..]))
    {
        Some(rest) => rest.trim_start_matches('\n').to_owned(),
        None => text,
    }
}

/// The pages `docs/SUMMARY.md` links, in reading order.
fn summary_pages(summary: &str) -> Vec<String> {
    summary
        .lines()
        .map(str::trim_start)
        .filter(|line| line.starts_with("- [") || line.starts_with("* ["))
        .filter_map(|line| {
            let start = line.find("](")? + 2;
            let end = start + line[start..].find(')')?;
            Some(line[start..end].to_owned())
        })
        .collect()
}

/// The area a tool belongs to: the word after `igris_`.
fn area(name: &str) -> String {
    let word = name
        .trim_start_matches("igris_")
        .split('_')
        .next()
        .unwrap_or("");
    let mut chars = word.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// The MCP tools reference, from the server's own definitions.
fn mcp_reference(tools: &[Value], needs_daemon: &dyn Fn(&str) -> bool) -> String {
    let mut text = String::from(
        "---\ntitle: MCP tools reference\ndescription: Every tool the Igris MCP server offers to a harness, with its parameters.\n---\n\n# MCP tools reference\n\nGenerated by `cargo xtask docs` from the MCP server's tool definitions; do not edit by hand. A harness sees these tools after `igris setup`; tools marked as needing the daemon are offered only while it runs.\n",
    );
    let mut areas: Vec<String> = Vec::new();
    for tool in tools {
        let name = tool["name"].as_str().unwrap_or("");
        let group = area(name);
        if !areas.contains(&group) {
            areas.push(group);
        }
    }
    for group in &areas {
        text.push_str(&format!("\n## {group}\n"));
        for tool in tools {
            let name = tool["name"].as_str().unwrap_or("");
            if &area(name) != group {
                continue;
            }
            text.push_str(&format!(
                "\n### {name}\n\n{}\n",
                tool["description"].as_str().unwrap_or("").trim()
            ));
            if needs_daemon(name) {
                text.push_str("\nThis tool needs the daemon.\n");
            }
            let schema = &tool["inputSchema"];
            let required: Vec<&str> = schema["required"]
                .as_array()
                .map(|list| list.iter().filter_map(Value::as_str).collect())
                .unwrap_or_default();
            if let Some(properties) = schema["properties"].as_object().filter(|p| !p.is_empty()) {
                text.push_str(
                    "\n| Parameter | Type | Required | Description |\n|---|---|---|---|\n",
                );
                for (parameter, definition) in properties {
                    let kind = match &definition["type"] {
                        Value::String(kind) => kind.clone(),
                        Value::Array(kinds) => kinds
                            .iter()
                            .filter_map(Value::as_str)
                            .collect::<Vec<_>>()
                            .join(" or "),
                        _ => "any".to_owned(),
                    };
                    let description = definition["description"]
                        .as_str()
                        .unwrap_or("")
                        .replace('|', "\\|")
                        .replace('\n', " ");
                    text.push_str(&format!(
                        "| `{parameter}` | {kind} | {} | {description} |\n",
                        if required.contains(&parameter.as_str()) {
                            "yes"
                        } else {
                            "no"
                        }
                    ));
                }
            }
        }
    }
    text
}

/// `llms.txt`: what Igris is, then one line per page.
fn llms_index(pages: &[(String, String, String)]) -> String {
    let mut text = String::from(
        "# Igris\n\n> Igris adds memory, shared context, parallel tasks across machines, kits, and safety rules to the coding harnesses you already use (Claude Code, Codex, OpenCode, Hermes Agent, Antigravity CLI), through their own MCP and hook configuration, without overriding their rules.\n\nThe whole documentation in one file: llms-full.txt.\n\n## Docs\n\n",
    );
    for (path, title, description) in pages {
        text.push_str(&format!(
            "- [{title}]({BASE_URL}docs/{path}): {description}\n"
        ));
    }
    text
}

/// `llms-full.txt`: every page in reading order, without front matter.
fn llms_full(pages: &[(String, String)]) -> String {
    let mut text = String::from(
        "# Igris documentation\n\nEvery page of docs/, in the order of docs/SUMMARY.md. Generated by `cargo xtask docs`.\n",
    );
    for (path, page) in pages {
        text.push_str(&format!(
            "\n---\n\nSource: docs/{path}\n\n{}\n",
            body(page).trim_end()
        ));
    }
    text
}

/// Every Markdown page under `docs/`, as paths relative to it.
fn markdown_pages(docs: &Path) -> Result<Vec<String>, String> {
    let mut found = Vec::new();
    let mut folders = vec![docs.to_path_buf()];
    while let Some(folder) = folders.pop() {
        let entries = std::fs::read_dir(&folder)
            .map_err(|error| format!("cannot read {}: {error}", folder.display()))?;
        for entry in entries.flatten() {
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = entry.path();
            if kind.is_dir() {
                folders.push(path);
            } else if kind.is_file()
                && path.extension().is_some_and(|e| e == "md")
                && let Ok(relative) = path.strip_prefix(docs)
            {
                found.push(relative.to_string_lossy().replace('\\', "/"));
            }
        }
    }
    found.sort();
    Ok(found)
}

/// `path` with `.` and `..` resolved by name, without reading the disk.
fn normalize(path: &Path) -> std::path::PathBuf {
    let mut out = std::path::PathBuf::new();
    for part in path.components() {
        match part {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

/// The relative link targets of a Markdown text, outside code blocks:
/// web, mail, and same-page links left out.
fn page_links(text: &str) -> Vec<String> {
    let mut links = Vec::new();
    let mut fenced = false;
    for line in text.lines() {
        let trimmed = line.trim_start();
        if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        // Inline code spans hold examples, not links.
        let line: String = line
            .split('`')
            .enumerate()
            .filter(|(i, _)| i % 2 == 0)
            .map(|(_, part)| part)
            .collect();
        // A reference definition: `[label]: target`.
        if let Some(definition) = line.trim_start().strip_prefix('[')
            && let Some((_, target)) = definition.split_once("]:")
            && let Some(target) = target.split_whitespace().next()
        {
            let target = target.trim_matches(|c| c == '<' || c == '>');
            if !target.starts_with('#') && !target.contains("://") && !target.starts_with("mailto:")
            {
                links.push(target.to_owned());
            }
            continue;
        }
        let mut rest = line.as_str();
        while let Some(start) = rest.find("](") {
            rest = &rest[start + 2..];
            let end = rest.find(')').unwrap_or(rest.len());
            let target = rest[..end]
                .split_whitespace()
                .next()
                .unwrap_or_default()
                .trim_matches(|c| c == '<' || c == '>');
            if !target.is_empty()
                && !target.starts_with('#')
                && !target.contains("://")
                && !target.starts_with("mailto:")
            {
                links.push(target.to_owned());
            }
            rest = &rest[end..];
        }
    }
    links
}

/// The Markdown files whose links are checked, by path from the root:
/// the docs, the root's own files, the fragments, and `.igris/`.
fn linked_files(root: &Path, docs: &Path) -> Result<Vec<(String, String)>, String> {
    let mut files: Vec<String> = markdown_pages(docs)?
        .into_iter()
        .map(|page| format!("docs/{page}"))
        .collect();
    let mut folders = vec![String::new(), "changes".to_owned(), ".igris".to_owned()];
    let mut index = 0;
    while index < folders.len() {
        let folder = folders[index].clone();
        index += 1;
        // `.igris/` is read to any depth, without following links.
        if folder.starts_with(".igris")
            && let Ok(entries) = std::fs::read_dir(root.join(&folder))
        {
            for entry in entries.flatten() {
                if entry.file_type().is_ok_and(|kind| kind.is_dir())
                    && let Some(name) = entry.file_name().to_str()
                {
                    folders.push(format!("{folder}/{name}"));
                }
            }
        }
        let Ok(entries) = std::fs::read_dir(root.join(&folder)) else {
            continue;
        };
        let mut found: Vec<String> = entries
            .flatten()
            .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_file()))
            .filter_map(|entry| entry.file_name().to_str().map(str::to_owned))
            .filter(|name| name.ends_with(".md"))
            .map(|name| {
                if folder.is_empty() {
                    name
                } else {
                    format!("{folder}/{name}")
                }
            })
            .collect();
        found.sort();
        files.extend(found);
    }
    files
        .into_iter()
        .map(|file| {
            std::fs::read_to_string(root.join(&file))
                .map(|text| (file.clone(), text))
                .map_err(|error| format!("cannot read {file}: {error}"))
        })
        .collect()
}

/// Writes (or, with `check`, compares) the generated files and reports
/// every problem found in the pages.
fn run(check: bool, root: &Path) -> Result<Vec<String>, String> {
    let docs = root.join("docs");
    let read = |path: &Path| {
        std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))
    };
    let mut problems = Vec::new();
    let mut generated: Vec<(std::path::PathBuf, String)> = Vec::new();
    let mcp = mcp_reference(
        &igris_mcp::tool_definitions(),
        &igris_mcp::tool_needs_daemon,
    );
    generated.push((docs.join("reference/mcp.md"), mcp.clone()));

    let summary = summary_pages(&read(&docs.join("SUMMARY.md"))?);
    let mut index = Vec::new();
    let mut full = Vec::new();
    for page in &summary {
        let text = if page == "reference/mcp.md" {
            mcp.clone()
        } else {
            match std::fs::read_to_string(docs.join(page)) {
                Ok(text) => text,
                Err(_) => {
                    problems.push(format!(
                        "docs/SUMMARY.md links docs/{page}, which does not exist"
                    ));
                    continue;
                }
            }
        };
        match front_matter(&text) {
            Some((title, description)) => index.push((page.clone(), title, description)),
            None => problems.push(format!(
                "docs/{page} has no front matter with title and description"
            )),
        }
        full.push((page.clone(), text));
    }
    for page in markdown_pages(&docs)? {
        if page == "SUMMARY.md" || page == "landing.md" || summary.contains(&page) {
            continue;
        }
        problems.push(format!("docs/{page} is not in docs/SUMMARY.md"));
    }
    if let Ok(landing) = std::fs::read_to_string(docs.join("landing.md"))
        && front_matter(&landing).is_none()
    {
        problems.push("docs/landing.md has no front matter with title and description".to_owned());
    }
    let will_exist: Vec<std::path::PathBuf> =
        generated.iter().map(|(path, _)| normalize(path)).collect();
    for (file, text) in linked_files(root, &docs)? {
        let folder = Path::new(&file).parent().unwrap_or(Path::new(""));
        for target in page_links(&text) {
            let path = target.split('#').next().unwrap_or_default();
            let linked = normalize(&root.join(folder).join(path));
            if !path.is_empty() && !linked.exists() && !will_exist.contains(&linked) {
                problems.push(format!("{file} links {target}, which does not exist"));
            }
        }
    }
    for (path, text) in brand::files() {
        generated.push((root.join(path), text));
    }
    generated.push((root.join("llms.txt"), llms_index(&index)));
    generated.push((root.join("llms-full.txt"), llms_full(&full)));

    for (path, text) in generated {
        let current = std::fs::read_to_string(&path).unwrap_or_default();
        if current.replace("\r\n", "\n") == text {
            continue;
        }
        let shown = path
            .strip_prefix(root)
            .unwrap_or(&path)
            .display()
            .to_string()
            .replace('\\', "/");
        if check {
            problems.push(format!("{shown} is stale"));
        } else {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|error| error.to_string())?;
            }
            std::fs::write(&path, text)
                .map_err(|error| format!("cannot write {shown}: {error}"))?;
        }
    }
    Ok(problems)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::fs;
    use std::path::PathBuf;

    struct Root(PathBuf);

    impl Root {
        fn new(name: &str) -> Root {
            let dir =
                std::env::temp_dir().join(format!("igris-xtask-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("docs/reference")).expect("dir");
            Root(dir)
        }

        fn write(&self, path: &str, text: &str) {
            let file = self.0.join(path);
            fs::create_dir_all(file.parent().expect("parent")).expect("dir");
            fs::write(file, text).expect("write");
        }
    }

    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    const PAGE: &str =
        "---\ntitle: Kits\ndescription: Scripts that follow you.\n---\n\n# Kits\n\nText.\n";

    #[test]
    fn front_matter_reads_title_and_description() {
        let expected = Some(("Kits".to_owned(), "Scripts that follow you.".to_owned()));
        assert_eq!(front_matter(PAGE), expected);
        assert_eq!(front_matter(&PAGE.replace('\n', "\r\n")), expected);
        assert_eq!(front_matter("---\ntitle: Kits\n---\n# Kits\n"), None);
        assert_eq!(front_matter("# Kits\n"), None);
    }

    #[test]
    fn summary_lists_pages_in_order() {
        let summary = "# Summary\n\n- [A](a.md)\n  - [B](guides/b.md)\n- [C](c.md)\n";
        assert_eq!(summary_pages(summary), ["a.md", "guides/b.md", "c.md"]);
    }

    #[test]
    fn mcp_reference_lists_every_tool_with_its_parameters() {
        let tools = vec![
            json!({"name": "igris_context", "description": "The package.", "inputSchema": {"type": "object", "properties": {}}}),
            json!({"name": "igris_task_show", "description": "One task.", "inputSchema": {"type": "object", "properties": {"id": {"type": "string", "description": "The task id."}}, "required": ["id"]}}),
        ];
        let text = mcp_reference(&tools, &|name| name.starts_with("igris_task_"));
        assert!(
            text.starts_with("---\ntitle: MCP tools reference\n"),
            "{text}"
        );
        assert!(text.contains("cargo xtask docs"), "{text}");
        assert!(
            text.contains("### igris_context") && text.contains("The package."),
            "{text}"
        );
        assert!(
            text.contains("| `id` | string | yes | The task id. |"),
            "{text}"
        );
        let task = &text[text.find("### igris_task_show").expect("task")..];
        assert!(task.contains("needs the daemon"), "{text}");
        let context = &text[text.find("### igris_context").expect("context")
            ..text.find("### igris_task_show").expect("task")];
        assert!(!context.contains("needs the daemon"), "{text}");
    }

    #[test]
    fn llms_index_links_each_page() {
        let text = llms_index(&[(
            "guides/kits.md".to_owned(),
            "Kits".to_owned(),
            "Scripts that follow you.".to_owned(),
        )]);
        assert!(text.starts_with("# Igris\n"), "{text}");
        assert!(
            text.contains("- [Kits](https://github.com/DoniLite/igris/blob/main/docs/guides/kits.md): Scripts that follow you."),
            "{text}"
        );
    }

    #[test]
    fn llms_full_holds_every_page_without_front_matter() {
        let text = llms_full(&[("guides/kits.md".to_owned(), "# Kits\n\nText.\n".to_owned())]);
        assert!(text.contains("Source: docs/guides/kits.md"), "{text}");
        assert!(text.contains("# Kits\n\nText."), "{text}");
        assert!(!text.contains("title:"), "{text}");
    }

    fn summary_root(name: &str) -> Root {
        let root = Root::new(name);
        root.write(
            "docs/SUMMARY.md",
            "# Summary\n\n- [Kits](kits.md)\n- [MCP tools](reference/mcp.md)\n",
        );
        root.write("docs/kits.md", PAGE);
        root
    }

    #[test]
    fn stale_files_are_reported() {
        let root = summary_root("stale");
        root.write("llms.txt", "outdated\n");
        let problems = run(true, &root.0).expect("check");
        assert!(
            problems.iter().any(|p| p.contains("llms.txt")),
            "{problems:?}"
        );
        assert!(run(false, &root.0).expect("write").is_empty());
        assert_eq!(run(true, &root.0).expect("check"), Vec::<String>::new());
        // Line endings changed by Git on checkout are not staleness.
        let llms = fs::read_to_string(root.0.join("llms.txt")).expect("llms");
        fs::write(root.0.join("llms.txt"), llms.replace('\n', "\r\n")).expect("crlf");
        assert_eq!(run(true, &root.0).expect("check"), Vec::<String>::new());
    }

    #[test]
    fn brand_files_are_generated_with_the_docs() {
        let root = summary_root("brand");
        let problems = run(true, &root.0).expect("check");
        assert!(
            problems
                .iter()
                .any(|p| p == "assets/brand/igris-wordmark.svg is stale"),
            "{problems:?}"
        );
        run(false, &root.0).expect("write");
        assert!(root.0.join("assets/brand/igris-icon.svg").is_file());
    }

    #[test]
    fn a_page_outside_the_summary_or_without_front_matter_is_reported() {
        let root = summary_root("outside");
        root.write("docs/extra.md", PAGE);
        root.write("docs/kits.md", "# Kits\n");
        root.write("docs/landing.md", PAGE);
        let problems = run(false, &root.0).expect("run");
        assert!(
            problems
                .iter()
                .any(|p| p.contains("extra.md") && p.contains("SUMMARY")),
            "{problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("kits.md") && p.contains("front matter")),
            "{problems:?}"
        );
        assert!(
            !problems.iter().any(|p| p.contains("landing.md")),
            "{problems:?}"
        );
    }

    #[test]
    fn a_broken_page_link_is_reported() {
        let root = summary_root("links");
        root.write(
            "docs/kits.md",
            &format!(
                "{PAGE}\nSee [MCP](reference/mcp.md#tools), [web](https://example.com), [top](#kits), and [gone](guides/gone.md#x).\n\n```md\n[not a link](nowhere.md)\n```\n"
            ),
        );
        root.write(
            "README.md",
            "Read [kits](docs/kits.md) and [old](docs/old.md).\n",
        );
        let problems = run(false, &root.0).expect("run");
        assert!(
            problems
                .iter()
                .any(|p| p.contains("docs/kits.md") && p.contains("guides/gone.md")),
            "{problems:?}"
        );
        assert!(
            problems
                .iter()
                .any(|p| p.contains("README.md") && p.contains("docs/old.md")),
            "{problems:?}"
        );
        assert_eq!(problems.len(), 2, "{problems:?}");
    }

    #[test]
    fn links_in_code_are_ignored_and_reference_links_are_checked() {
        let text = "Empty [a]() link.\nInline `[x](nowhere.md)` code.\n~~~\n[y](nowhere.md)\n~~~\n[ref]: missing.md\n[ok]: https://example.com\n";
        assert_eq!(page_links(text), vec!["missing.md".to_owned()]);
    }

    #[test]
    fn nested_project_files_are_checked() {
        let root = summary_root("nested");
        root.write(".igris/kits/release/README.md", "See [gone](gone.md).\n");
        let problems = run(false, &root.0).expect("run");
        assert!(
            problems
                .iter()
                .any(|p| p.contains(".igris/kits/release/README.md")),
            "{problems:?}"
        );
    }

    #[test]
    fn a_broken_summary_link_is_reported() {
        let root = summary_root("broken");
        root.write("docs/SUMMARY.md", "- [Kits](kits.md)\n- [Gone](gone.md)\n");
        let problems = run(false, &root.0).expect("run");
        assert!(
            problems.iter().any(|p| p.contains("gone.md")),
            "{problems:?}"
        );
    }
}
