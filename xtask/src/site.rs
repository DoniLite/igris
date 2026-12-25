//! Static website builder: `cargo xtask site` writes the landing page,
//! documentation, SEO assets, and `og.png` into `target/site/`; `--check`
//! builds into a temporary directory and fails on any missing page, invalid
//! metadata, broken internal link or anchor, or duplicate canonical URL.

use crate::{body, brand, front_matter, markdown_pages, normalize};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, HeadingLevel, Options, Parser, Tag, TagEnd};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

pub(crate) const SITE_URL: &str = "https://igris.donilite.me";
const SITE_HOST: &str = "igris.donilite.me";
const REPO_URL: &str = "https://github.com/DoniLite/igris";
const REPO_BLOB_URL: &str = "https://github.com/DoniLite/igris/blob/main/";
const RELEASES_LATEST_URL: &str = "https://github.com/DoniLite/igris/releases/latest";
const POWERSHELL_INSTALL: &str =
    "irm https://github.com/DoniLite/igris/releases/latest/download/install.ps1 | iex";
const SHELL_INSTALL: &str =
    "curl -fsSL https://github.com/DoniLite/igris/releases/latest/download/install.sh | sh";
const MAX_TITLE_LEN: usize = 70;
const MAX_DESCRIPTION_LEN: usize = 160;
const OG_WIDTH: u32 = 1200;
const OG_HEIGHT: u32 = 630;
const OG_BG: [u8; 3] = [0x15, 0x11, 0x0E];
const OG_AMBER: [u8; 3] = [0xF0, 0xA6, 0x40];
const OG_HOT: [u8; 3] = [0xFF, 0xD3, 0x8A];

#[derive(Debug, Clone, PartialEq, Eq)]
struct NavItem {
    title: String,
    page: Option<String>,
    group: Option<String>,
    depth: usize,
}

#[derive(Debug, Clone)]
struct DocPage {
    url_path: String,
    title: String,
    description: String,
    group: Option<String>,
    html: String,
}

#[derive(Debug, Clone)]
struct InternalLink {
    source: String,
    raw: String,
    target_path: String,
    anchor: Option<String>,
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(prefix: &str) -> Result<Self, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!("{prefix}-{}-{nanos}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Builds the static site into `target/site/`, or into a temporary directory
/// when `check` is true. Returns every validation problem found.
pub fn run(check: bool, root: &Path) -> Result<Vec<String>, String> {
    if check {
        let tmp = TempDir::new("igris-site-check")?;
        build(root, &tmp.0)
    } else {
        let out = root.join("target/site");
        if out.exists() {
            fs::remove_dir_all(&out).map_err(|e| format!("cannot clean {}: {e}", out.display()))?;
        }
        fs::create_dir_all(&out).map_err(|e| format!("cannot create {}: {e}", out.display()))?;
        build(root, &out)
    }
}

fn build(root: &Path, out: &Path) -> Result<Vec<String>, String> {
    let docs_dir = root.join("docs");
    let mut problems = Vec::new();
    let version = workspace_version(&read_file(&root.join("Cargo.toml"))?)?;
    let summary_text = read_file(&docs_dir.join("SUMMARY.md"))?;
    let nav = parse_summary(&summary_text);
    let reading_order: Vec<&NavItem> = nav.iter().filter(|item| item.page.is_some()).collect();

    check_summary_coverage(&docs_dir, &reading_order, &mut problems)?;

    let mut pages = Vec::new();
    let mut headings_by_path: HashMap<String, HashSet<String>> = HashMap::new();
    let mut canonicals = HashSet::new();

    let landing_path = docs_dir.join("landing.md");
    let landing_raw = read_file(&landing_path)?;
    let (landing_title, landing_desc) =
        validate_front_matter("docs/landing.md", &landing_raw, &mut problems);
    let landing_rendered =
        render_landing(&body(&landing_raw), &landing_title, &landing_desc, &version);
    check_duplicate_canonical(
        &format!("{SITE_URL}/"),
        "docs/landing.md",
        &mut canonicals,
        &mut problems,
    );
    headings_by_path.insert(
        "/".to_owned(),
        landing_rendered.headings.iter().cloned().collect(),
    );
    write_file(&out.join("index.html"), &landing_rendered.html)?;

    let mut sitemap_urls = vec![format!("{SITE_URL}/")];
    let mut all_links = landing_rendered.links;

    for item in &reading_order {
        let Some(page_rel) = item.page.as_deref() else {
            continue;
        };
        let file_path = docs_dir.join(page_rel);
        let Ok(raw) = fs::read_to_string(&file_path) else {
            problems.push(format!(
                "docs/SUMMARY.md links docs/{page_rel}, which does not exist"
            ));
            continue;
        };
        let source = format!("docs/{page_rel}");
        let (title, description) = validate_front_matter(&source, &raw, &mut problems);
        let url_path = doc_url_path(page_rel);
        let rendered = render_markdown(&body(&raw), &source, Some(page_rel));
        headings_by_path.insert(
            url_path.clone(),
            rendered.headings.iter().cloned().collect(),
        );
        let canonical = format!("{SITE_URL}{url_path}");
        check_duplicate_canonical(&canonical, &source, &mut canonicals, &mut problems);
        sitemap_urls.push(canonical);
        all_links.extend(rendered.links);
        pages.push(DocPage {
            url_path,
            title,
            description,
            group: item.group.clone(),
            html: rendered.html,
        });
    }

    for (idx, page) in pages.iter().enumerate() {
        let prev = idx.checked_sub(1).and_then(|i| pages.get(i));
        let next = pages.get(idx + 1);
        let html = render_doc_page(page, &nav, prev, next, &version);
        let rel = page.url_path.trim_matches('/');
        write_file(&out.join(rel).join("index.html"), &html)?;
    }

    let not_found_url = format!("{SITE_URL}/404.html");
    check_duplicate_canonical(&not_found_url, "404.html", &mut canonicals, &mut problems);
    write_file(&out.join("404.html"), &render_not_found(&version))?;

    validate_links(&all_links, &headings_by_path, &mut problems);

    write_file(&out.join("style.css"), STYLESHEET)?;
    write_file(&out.join("site.js"), SCRIPT)?;
    write_file(&out.join("sitemap.xml"), &render_sitemap(&sitemap_urls))?;
    write_file(&out.join("robots.txt"), &render_robots())?;
    write_file(&out.join("CNAME"), &format!("{SITE_HOST}\n"))?;
    write_file(&out.join("site.webmanifest"), &render_manifest())?;
    write_bytes(&out.join("og.png"), &render_og_png()?)?;
    copy_brand_assets(root, out)?;

    Ok(problems)
}

fn read_file(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|e| format!("cannot read {}: {e}", path.display()))
}

fn write_file(path: &Path, text: &str) -> Result<(), String> {
    write_bytes(path, text.as_bytes())
}

fn write_bytes(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    fs::write(path, bytes).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn copy_brand_assets(root: &Path, out: &Path) -> Result<(), String> {
    let src = root.join("assets/brand");
    let dst = out.join("assets/brand");
    fs::create_dir_all(&dst).map_err(|e| format!("cannot create {}: {e}", dst.display()))?;
    let entries = fs::read_dir(&src).map_err(|e| format!("cannot read {}: {e}", src.display()))?;
    for entry in entries.flatten() {
        if entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let name = entry.file_name();
            fs::copy(entry.path(), dst.join(&name))
                .map_err(|e| format!("cannot copy {}: {e}", entry.path().display()))?;
            if name == "favicon.ico" {
                fs::copy(entry.path(), out.join("favicon.ico"))
                    .map_err(|e| format!("cannot copy favicon.ico: {e}"))?;
            }
        }
    }
    Ok(())
}

fn workspace_version(cargo_toml: &str) -> Result<String, String> {
    let mut in_section = false;
    for line in cargo_toml.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            in_section = trimmed == "[workspace.package]";
            continue;
        }
        if in_section
            && let Some(rest) = trimmed.strip_prefix("version")
            && let Some(value) = rest.trim_start().strip_prefix('=')
        {
            let version = value.trim().trim_matches('"');
            if !version.is_empty() {
                return Ok(version.to_owned());
            }
        }
    }
    Err("missing [workspace.package] version in Cargo.toml".to_owned())
}

fn validate_front_matter(source: &str, raw: &str, problems: &mut Vec<String>) -> (String, String) {
    match front_matter(raw) {
        Some((title, description)) => {
            if title.chars().count() > MAX_TITLE_LEN {
                problems.push(format!(
                    "{source} title is {} characters (max {MAX_TITLE_LEN})",
                    title.chars().count()
                ));
            }
            if description.chars().count() > MAX_DESCRIPTION_LEN {
                problems.push(format!(
                    "{source} description is {} characters (max {MAX_DESCRIPTION_LEN})",
                    description.chars().count()
                ));
            }
            (title, description)
        }
        None => {
            problems.push(format!(
                "{source} is missing front matter with title and description"
            ));
            ("Untitled".to_owned(), String::new())
        }
    }
}

fn check_summary_coverage(
    docs_dir: &Path,
    reading_order: &[&NavItem],
    problems: &mut Vec<String>,
) -> Result<(), String> {
    let listed: HashSet<&str> = reading_order
        .iter()
        .filter_map(|item| item.page.as_deref())
        .collect();
    for page in markdown_pages(docs_dir)? {
        if page == "SUMMARY.md" || page == "landing.md" || listed.contains(page.as_str()) {
            continue;
        }
        problems.push(format!("docs/{page} is not in docs/SUMMARY.md"));
    }
    Ok(())
}

fn check_duplicate_canonical(
    canonical: &str,
    source: &str,
    seen: &mut HashSet<String>,
    problems: &mut Vec<String>,
) {
    if !seen.insert(canonical.to_owned()) {
        problems.push(format!("duplicate canonical URL {canonical} ({source})"));
    }
}

fn validate_links(
    links: &[InternalLink],
    headings: &HashMap<String, HashSet<String>>,
    problems: &mut Vec<String>,
) {
    for link in links {
        let Some(page_headings) = headings.get(&link.target_path) else {
            problems.push(format!(
                "{} links {}, which does not resolve to a generated page",
                link.source, link.raw
            ));
            continue;
        };
        if let Some(anchor) = &link.anchor
            && !anchor.is_empty()
            && !page_headings.contains(anchor)
        {
            problems.push(format!(
                "{} links {}, anchor #{anchor} does not exist on {}",
                link.source, link.raw, link.target_path
            ));
        }
    }
}

/// Parses `docs/SUMMARY.md` into ordered navigation entries, preserving
/// unlinked group headings (such as `Guides` and `Reference`) and nesting.
fn parse_summary(summary: &str) -> Vec<NavItem> {
    let mut items = Vec::new();
    let mut group_stack: Vec<(usize, String)> = Vec::new();
    for line in summary.lines() {
        let trimmed = line.trim_start();
        let Some(rest) = trimmed
            .strip_prefix("- ")
            .or_else(|| trimmed.strip_prefix("* "))
        else {
            continue;
        };
        let indent = line.len() - trimmed.len();
        while group_stack
            .last()
            .is_some_and(|(level, _)| *level >= indent)
        {
            group_stack.pop();
        }
        let current_group = group_stack.last().map(|(_, name)| name.clone());
        if let Some(link) = rest.strip_prefix('[')
            && let Some((title, target)) = link.split_once("](")
            && let Some((page, _)) = target.split_once(')')
        {
            items.push(NavItem {
                title: title.trim().to_owned(),
                page: Some(page.trim().to_owned()),
                group: current_group,
                depth: group_stack.len(),
            });
        } else {
            let label = rest.trim().to_owned();
            items.push(NavItem {
                title: label.clone(),
                page: None,
                group: current_group,
                depth: group_stack.len(),
            });
            group_stack.push((indent, label));
        }
    }
    items
}

/// Maps a docs-relative Markdown path to its trailing-slash URL path.
fn doc_url_path(page_rel: &str) -> String {
    let clean = page_rel.replace('\\', "/");
    if clean == "index.md" {
        return "/docs/".to_owned();
    }
    let stem = clean.strip_suffix(".md").unwrap_or(&clean);
    if let Some(dir) = stem.strip_suffix("/index") {
        format!("/docs/{dir}/")
    } else {
        format!("/docs/{stem}/")
    }
}

/// Rewrites a link destination relative to the source page (under `docs/`).
/// Returns `(href, optional_internal_link_for_validation)`.
fn rewrite_link(
    dest: &str,
    source: &str,
    current_doc: Option<&str>,
    is_image: bool,
) -> (String, Option<InternalLink>) {
    let current_url = current_doc
        .map(doc_url_path)
        .unwrap_or_else(|| "/".to_owned());
    if dest.is_empty()
        || dest.starts_with("http://")
        || dest.starts_with("https://")
        || dest.starts_with("mailto:")
        || dest.starts_with("data:")
    {
        return (dest.to_owned(), None);
    }
    if let Some(anchor) = dest.strip_prefix('#') {
        let link = InternalLink {
            source: source.to_owned(),
            raw: dest.to_owned(),
            target_path: current_url,
            anchor: Some(anchor.to_owned()),
        };
        return (dest.to_owned(), Some(link));
    }

    let (path_part, anchor) = match dest.split_once('#') {
        Some((p, a)) => (p, Some(a.to_owned())),
        None => (dest, None),
    };
    let base_dir = current_doc
        .and_then(|p| Path::new(p).parent())
        .unwrap_or_else(|| Path::new(""));
    let joined = normalize(&Path::new("docs").join(base_dir).join(path_part));
    let normalized_str = joined.to_string_lossy().replace('\\', "/");

    if let Some(doc_rel) = normalized_str.strip_prefix("docs/") {
        if doc_rel.ends_with(".md") {
            let target_path = doc_url_path(doc_rel);
            let href = match &anchor {
                Some(a) => format!("{target_path}#{a}"),
                None => target_path.clone(),
            };
            let check = InternalLink {
                source: source.to_owned(),
                raw: dest.to_owned(),
                target_path,
                anchor,
            };
            return (href, Some(check));
        }
        let target_path = format!("/{normalized_str}");
        let href = match &anchor {
            Some(a) => format!("{target_path}#{a}"),
            None => target_path,
        };
        return (href, None);
    }

    if is_image && normalized_str.starts_with("assets/brand/") {
        return (format!("/{normalized_str}"), None);
    }

    let trailing = if path_part.ends_with('/') && !normalized_str.ends_with('/') {
        "/"
    } else {
        ""
    };
    let href = match &anchor {
        Some(a) => format!("{REPO_BLOB_URL}{normalized_str}{trailing}#{a}"),
        None => format!("{REPO_BLOB_URL}{normalized_str}{trailing}"),
    };
    (href, None)
}

/// Converts heading plain text into a GitHub-style anchor slug.
fn slugify(text: &str) -> String {
    let mut out = String::new();
    let mut last_dash = false;
    for ch in text.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if (ch.is_whitespace() || ch == '-' || ch == '_') && !out.is_empty() && !last_dash {
            out.push('-');
            last_dash = true;
        }
    }
    while out.ends_with('-') {
        out.pop();
    }
    out
}

fn unique_slug(raw: &str, used: &mut HashMap<String, usize>) -> String {
    let base = slugify(raw);
    let base = if base.is_empty() {
        "section".to_owned()
    } else {
        base
    };
    let count = used.entry(base.clone()).or_insert(0);
    let slug = if *count == 0 {
        base
    } else {
        format!("{base}-{count}")
    };
    *count += 1;
    slug
}

struct RenderedMarkdown {
    html: String,
    headings: Vec<String>,
    links: Vec<InternalLink>,
}

fn render_markdown(markdown: &str, source: &str, current_doc: Option<&str>) -> RenderedMarkdown {
    let options =
        Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
    let events: Vec<Event<'_>> = Parser::new_ext(markdown, options).collect();
    let mut renderer = HtmlRenderer {
        source,
        current_doc,
        out: String::new(),
        headings: Vec::new(),
        used_slugs: HashMap::new(),
        links: Vec::new(),
        alignments: Vec::new(),
        in_table_head: false,
        in_table_body: false,
        cell_index: 0,
    };
    renderer.render_events(&events);
    RenderedMarkdown {
        html: renderer.out,
        headings: renderer.headings,
        links: renderer.links,
    }
}

struct HtmlRenderer<'a> {
    source: &'a str,
    current_doc: Option<&'a str>,
    out: String,
    headings: Vec<String>,
    used_slugs: HashMap<String, usize>,
    links: Vec<InternalLink>,
    alignments: Vec<Alignment>,
    in_table_head: bool,
    in_table_body: bool,
    cell_index: usize,
}

impl<'a> HtmlRenderer<'a> {
    fn render_events(&mut self, events: &[Event<'_>]) {
        let mut i = 0;
        while i < events.len() {
            match &events[i] {
                Event::Start(Tag::Heading { level, .. }) => {
                    let level_num = heading_number(*level);
                    let end = find_matching_end(events, i);
                    let inner = &events[i + 1..end];
                    let plain = plain_text(inner);
                    let slug = unique_slug(&plain, &mut self.used_slugs);
                    self.headings.push(slug.clone());
                    self.out
                        .push_str(&format!("<h{level_num} id=\"{}\">", escape_html(&slug)));
                    self.render_events(inner);
                    if level_num >= 2 {
                        self.out.push_str(&format!(
                            " <a class=\"heading-anchor\" href=\"#{}\" aria-label=\"Link to {}\">#</a>",
                            escape_html(&slug),
                            escape_html(&plain)
                        ));
                    }
                    self.out.push_str(&format!("</h{level_num}>\n"));
                    i = end + 1;
                }
                Event::Start(Tag::CodeBlock(kind)) => {
                    let lang = match kind {
                        CodeBlockKind::Fenced(info) => info.split_whitespace().next().unwrap_or(""),
                        CodeBlockKind::Indented => "",
                    };
                    let end = find_matching_end(events, i);
                    let mut code = String::new();
                    for ev in &events[i + 1..end] {
                        if let Event::Text(text) = ev {
                            code.push_str(text);
                        }
                    }
                    self.push_code_block(lang, &code);
                    i = end + 1;
                }
                Event::Start(Tag::Image {
                    dest_url, title, ..
                }) => {
                    let end = find_matching_end(events, i);
                    let alt = plain_text(&events[i + 1..end]);
                    let (src, _) = rewrite_link(dest_url, self.source, self.current_doc, true);
                    self.out.push_str(&format!(
                        "<img src=\"{}\" alt=\"{}\"",
                        escape_html(&src),
                        escape_html(&alt)
                    ));
                    if !title.is_empty() {
                        self.out
                            .push_str(&format!(" title=\"{}\"", escape_html(title)));
                    }
                    self.out.push_str(" loading=\"lazy\">");
                    i = end + 1;
                }
                Event::Start(Tag::Link {
                    dest_url, title, ..
                }) => {
                    let (href, check) =
                        rewrite_link(dest_url, self.source, self.current_doc, false);
                    if let Some(link) = check {
                        self.links.push(link);
                    }
                    self.out
                        .push_str(&format!("<a href=\"{}\"", escape_html(&href)));
                    if !title.is_empty() {
                        self.out
                            .push_str(&format!(" title=\"{}\"", escape_html(title)));
                    }
                    self.out.push('>');
                    i += 1;
                }
                Event::End(TagEnd::Link) => {
                    self.out.push_str("</a>");
                    i += 1;
                }
                Event::Start(Tag::Paragraph) => {
                    self.out.push_str("<p>");
                    i += 1;
                }
                Event::End(TagEnd::Paragraph) => {
                    self.out.push_str("</p>\n");
                    i += 1;
                }
                Event::Start(Tag::BlockQuote(_)) => {
                    self.out.push_str("<blockquote>\n");
                    i += 1;
                }
                Event::End(TagEnd::BlockQuote(_)) => {
                    self.out.push_str("</blockquote>\n");
                    i += 1;
                }
                Event::Start(Tag::List(None)) => {
                    self.out.push_str("<ul>\n");
                    i += 1;
                }
                Event::Start(Tag::List(Some(1))) => {
                    self.out.push_str("<ol>\n");
                    i += 1;
                }
                Event::Start(Tag::List(Some(start))) => {
                    self.out.push_str(&format!("<ol start=\"{start}\">\n"));
                    i += 1;
                }
                Event::End(TagEnd::List(ordered)) => {
                    self.out
                        .push_str(if *ordered { "</ol>\n" } else { "</ul>\n" });
                    i += 1;
                }
                Event::Start(Tag::Item) => {
                    self.out.push_str("<li>");
                    i += 1;
                }
                Event::End(TagEnd::Item) => {
                    self.out.push_str("</li>\n");
                    i += 1;
                }
                Event::Start(Tag::Emphasis) => {
                    self.out.push_str("<em>");
                    i += 1;
                }
                Event::End(TagEnd::Emphasis) => {
                    self.out.push_str("</em>");
                    i += 1;
                }
                Event::Start(Tag::Strong) => {
                    self.out.push_str("<strong>");
                    i += 1;
                }
                Event::End(TagEnd::Strong) => {
                    self.out.push_str("</strong>");
                    i += 1;
                }
                Event::Start(Tag::Strikethrough) => {
                    self.out.push_str("<del>");
                    i += 1;
                }
                Event::End(TagEnd::Strikethrough) => {
                    self.out.push_str("</del>");
                    i += 1;
                }
                Event::Start(Tag::Table(alignments)) => {
                    self.alignments = alignments.clone();
                    self.in_table_body = false;
                    self.out.push_str("<div class=\"table-wrap\"><table>\n");
                    i += 1;
                }
                Event::End(TagEnd::Table) => {
                    if self.in_table_body {
                        self.out.push_str("</tbody>\n");
                        self.in_table_body = false;
                    }
                    self.out.push_str("</table></div>\n");
                    i += 1;
                }
                Event::Start(Tag::TableHead) => {
                    self.in_table_head = true;
                    self.cell_index = 0;
                    self.out.push_str("<thead><tr>");
                    i += 1;
                }
                Event::End(TagEnd::TableHead) => {
                    self.in_table_head = false;
                    self.out.push_str("</tr></thead>\n");
                    i += 1;
                }
                Event::Start(Tag::TableRow) => {
                    if !self.in_table_body {
                        self.in_table_body = true;
                        self.out.push_str("<tbody>\n");
                    }
                    self.cell_index = 0;
                    self.out.push_str("<tr>");
                    i += 1;
                }
                Event::End(TagEnd::TableRow) => {
                    self.out.push_str("</tr>\n");
                    i += 1;
                }
                Event::Start(Tag::TableCell) => {
                    let tag = if self.in_table_head { "th" } else { "td" };
                    let align = match self.alignments.get(self.cell_index) {
                        Some(Alignment::Left) => " style=\"text-align:left\"",
                        Some(Alignment::Center) => " style=\"text-align:center\"",
                        Some(Alignment::Right) => " style=\"text-align:right\"",
                        _ => "",
                    };
                    self.cell_index += 1;
                    self.out.push_str(&format!("<{tag}{align}>"));
                    i += 1;
                }
                Event::End(TagEnd::TableCell) => {
                    let tag = if self.in_table_head { "th" } else { "td" };
                    self.out.push_str(&format!("</{tag}>"));
                    i += 1;
                }
                Event::Text(text) => {
                    self.out.push_str(&escape_html(text));
                    i += 1;
                }
                Event::Code(code) => {
                    self.out.push_str("<code>");
                    self.out.push_str(&escape_html(code));
                    self.out.push_str("</code>");
                    i += 1;
                }
                Event::Html(raw) | Event::InlineHtml(raw) => {
                    self.out.push_str(&escape_html(raw));
                    i += 1;
                }
                Event::SoftBreak => {
                    self.out.push('\n');
                    i += 1;
                }
                Event::HardBreak => {
                    self.out.push_str("<br>\n");
                    i += 1;
                }
                Event::Rule => {
                    self.out.push_str("<hr>\n");
                    i += 1;
                }
                Event::TaskListMarker(checked) => {
                    if *checked {
                        self.out
                            .push_str("<input type=\"checkbox\" checked disabled> ");
                    } else {
                        self.out.push_str("<input type=\"checkbox\" disabled> ");
                    }
                    i += 1;
                }
                _ => {
                    i += 1;
                }
            }
        }
    }

    fn push_code_block(&mut self, lang: &str, code: &str) {
        let code = code.strip_suffix('\n').unwrap_or(code);
        let lang_attr = if lang.is_empty() {
            String::new()
        } else {
            format!(" class=\"language-{}\"", escape_html(lang))
        };
        let label_attr = if lang.is_empty() {
            String::new()
        } else {
            format!(" data-lang=\"{}\"", escape_html(lang))
        };
        self.out.push_str(&format!(
            "<div class=\"code-block\"{label_attr}><pre><code{lang_attr}>{}</code></pre></div>\n",
            escape_html(code)
        ));
    }
}

fn find_matching_end(events: &[Event<'_>], start: usize) -> usize {
    let mut depth = 0usize;
    for (idx, event) in events.iter().enumerate().skip(start) {
        match event {
            Event::Start(_) => depth += 1,
            Event::End(_) => {
                depth -= 1;
                if depth == 0 {
                    return idx;
                }
            }
            _ => {}
        }
    }
    events.len().saturating_sub(1)
}

fn plain_text(events: &[Event<'_>]) -> String {
    let mut out = String::new();
    for ev in events {
        match ev {
            Event::Text(t) | Event::Code(t) => out.push_str(t),
            Event::SoftBreak | Event::HardBreak => out.push(' '),
            _ => {}
        }
    }
    out
}

fn heading_number(level: HeadingLevel) -> u8 {
    match level {
        HeadingLevel::H1 => 1,
        HeadingLevel::H2 => 2,
        HeadingLevel::H3 => 3,
        HeadingLevel::H4 => 4,
        HeadingLevel::H5 => 5,
        HeadingLevel::H6 => 6,
    }
}

/// Splits Markdown by `## ` headings into `(heading, content)` sections.
fn split_sections(markdown: &str) -> Vec<(String, String)> {
    let mut sections = Vec::new();
    let mut current: Option<(String, Vec<&str>)> = None;
    for line in markdown.lines() {
        if let Some(heading) = line.strip_prefix("## ") {
            if let Some((title, lines)) = current.take() {
                sections.push((title, lines.join("\n").trim().to_owned()));
            }
            current = Some((heading.trim().to_owned(), Vec::new()));
        } else if let Some((_, lines)) = &mut current {
            lines.push(line);
        }
    }
    if let Some((title, lines)) = current {
        sections.push((title, lines.join("\n").trim().to_owned()));
    }
    sections
}

fn render_landing(
    markdown: &str,
    front_title: &str,
    description: &str,
    version: &str,
) -> RenderedMarkdown {
    let sections = split_sections(markdown);
    let mut headings = Vec::new();
    let mut links = Vec::new();
    let mut hero_html = String::new();
    let mut body_sections = String::new();

    for (heading, content) in sections {
        if heading.eq_ignore_ascii_case("Hero") {
            let (tagline, copy, sh_cmd, ps_cmd) = parse_hero(&content);
            let mut installs = String::new();
            installs.push_str(&render_install_block("PowerShell", "powershell", &ps_cmd));
            installs.push_str(&render_install_block("Shell", "sh", &sh_cmd));
            hero_html = format!(
                "<section class=\"hero\" aria-labelledby=\"hero-title\">\n\
                 <img src=\"/assets/brand/igris-wordmark.svg\" alt=\"igris\" width=\"360\" height=\"180\" class=\"hero-wordmark\">\n\
                 <h1 id=\"hero-title\">{}</h1>\n\
                 <p class=\"hero-lead\">{}</p>\n\
                 <div class=\"install-grid\">\n{installs}</div>\n\
                 <div class=\"hero-actions\">\n\
                   <a class=\"btn btn-primary\" href=\"/docs/getting-started/\">Get started</a>\n\
                   <a class=\"btn btn-secondary\" href=\"/docs/\">Read the docs</a>\n\
                 </div>\n\
                 </section>\n",
                escape_html(&tagline),
                escape_html(&copy)
            );
            continue;
        }
        let slug = slugify(&heading);
        headings.push(slug.clone());
        let rendered = render_markdown(&content, "docs/landing.md", None);
        headings.extend(rendered.headings);
        links.extend(rendered.links);
        let class = match heading.to_ascii_lowercase().as_str() {
            "what it adds" => "landing-section card-grid-section",
            "how it works" => "landing-section steps-section",
            "works with" => "landing-section harness-section",
            "safe by design" => "landing-section safety-section",
            "get started" => "landing-section cta-section",
            _ => "landing-section",
        };
        body_sections.push_str(&format!(
            "<section class=\"{class}\" aria-labelledby=\"{slug}\">\n\
             <h2 id=\"{slug}\">{} <a class=\"heading-anchor\" href=\"#{slug}\" aria-label=\"Link to {}\">#</a></h2>\n\
             {}\
             </section>\n",
            escape_html(&heading),
            escape_html(&heading),
            rendered.html
        ));
    }

    let page_title = if front_title.eq_ignore_ascii_case("Igris") {
        "Igris: your coding agents, coordinated".to_owned()
    } else {
        format!("{front_title} · Igris")
    };
    let canonical = format!("{SITE_URL}/");
    let json_ld = json!({
        "@context": "https://schema.org",
        "@graph": [
            {
                "@type": "SoftwareApplication",
                "name": "Igris",
                "applicationCategory": "DeveloperApplication",
                "operatingSystem": "Windows, macOS, Linux",
                "offers": {
                    "@type": "Offer",
                    "price": "0",
                    "priceCurrency": "USD"
                },
                "url": canonical,
                "downloadUrl": RELEASES_LATEST_URL,
                "softwareVersion": version,
                "license": "MIT",
                "description": description
            },
            {
                "@type": "WebSite",
                "name": "Igris",
                "url": canonical,
                "description": description
            }
        ]
    });
    let head = render_head(&Head {
        page_title: &page_title,
        og_title: &page_title,
        description,
        canonical: &canonical,
        og_type: "website",
        json_ld: Some(&json_ld),
        noindex: false,
    });
    let html = format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n{head}<body>\n\
         <a class=\"skip-link\" href=\"#main\">Skip to content</a>\n\
         {}\
         <main id=\"main\" class=\"landing\">\n{hero_html}{body_sections}</main>\n\
         {}\
         <script src=\"/site.js\" defer></script>\n</body>\n</html>\n",
        render_header(false),
        render_footer(version)
    );
    RenderedMarkdown {
        html,
        headings,
        links,
    }
}

fn parse_hero(content: &str) -> (String, String, String, String) {
    let mut tagline = String::new();
    let mut copy_parts = Vec::new();
    let mut sh_cmd = SHELL_INSTALL.to_owned();
    let mut ps_cmd = POWERSHELL_INSTALL.to_owned();
    let mut in_fence: Option<String> = None;
    let mut fence_buf = Vec::new();

    for line in content.lines() {
        if let Some(info) = line.strip_prefix("```") {
            if let Some(lang) = in_fence.take() {
                let cmd = fence_buf.join("\n").trim().to_owned();
                fence_buf.clear();
                if !cmd.is_empty() {
                    if lang.eq_ignore_ascii_case("powershell") || lang.eq_ignore_ascii_case("ps1") {
                        ps_cmd = cmd;
                    } else if lang.eq_ignore_ascii_case("sh") || lang.eq_ignore_ascii_case("bash") {
                        sh_cmd = cmd;
                    }
                }
            } else {
                in_fence = Some(info.trim().to_owned());
            }
            continue;
        }
        if in_fence.is_some() {
            fence_buf.push(line);
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if tagline.is_empty()
            && let Some(inner) = trimmed
                .strip_prefix("**")
                .and_then(|s| s.strip_suffix("**"))
        {
            tagline = inner.to_owned();
            continue;
        }
        copy_parts.push(trimmed);
    }

    if tagline.is_empty() {
        tagline = "Your coding agents, coordinated.".to_owned();
    }
    (tagline, copy_parts.join(" "), sh_cmd, ps_cmd)
}

fn render_install_block(label: &str, lang: &str, cmd: &str) -> String {
    format!(
        "<div class=\"install-block\">\n\
         <div class=\"install-label\">{}</div>\n\
         <div class=\"code-block\" data-lang=\"{}\"><pre><code class=\"language-{}\">{}</code></pre></div>\n\
         </div>\n",
        escape_html(label),
        escape_html(lang),
        escape_html(lang),
        escape_html(cmd)
    )
}

fn render_doc_page(
    page: &DocPage,
    nav: &[NavItem],
    prev: Option<&DocPage>,
    next: Option<&DocPage>,
    version: &str,
) -> String {
    let page_title = format!("{} · Igris", page.title);
    let canonical = format!("{SITE_URL}{}", page.url_path);
    let mut crumbs = vec![
        json!({
            "@type": "ListItem",
            "position": 1,
            "name": "Home",
            "item": format!("{SITE_URL}/")
        }),
        json!({
            "@type": "ListItem",
            "position": 2,
            "name": "Docs",
            "item": format!("{SITE_URL}/docs/")
        }),
    ];
    let mut next_pos = 3usize;
    if page.url_path != "/docs/" {
        if let Some(group) = &page.group {
            crumbs.push(json!({
                "@type": "ListItem",
                "position": next_pos,
                "name": group
            }));
            next_pos += 1;
        }
        crumbs.push(json!({
            "@type": "ListItem",
            "position": next_pos,
            "name": page.title,
            "item": canonical
        }));
    }
    let json_ld = json!({
        "@context": "https://schema.org",
        "@graph": [
            {
                "@type": "TechArticle",
                "headline": page.title,
                "description": page.description,
                "url": canonical,
                "isPartOf": {
                    "@type": "WebSite",
                    "name": "Igris",
                    "url": format!("{SITE_URL}/")
                }
            },
            {
                "@type": "BreadcrumbList",
                "itemListElement": crumbs
            }
        ]
    });
    let head = render_head(&Head {
        page_title: &page_title,
        og_title: &page_title,
        description: &page.description,
        canonical: &canonical,
        og_type: "article",
        json_ld: Some(&json_ld),
        noindex: false,
    });
    let sidebar = render_sidebar(nav, &page.url_path);
    let breadcrumbs_html = render_breadcrumbs(page);
    let pager = render_pager(prev, next);
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n{head}<body>\n\
         <a class=\"skip-link\" href=\"#main\">Skip to content</a>\n\
         {}\
         <div class=\"docs-layout\">\n\
         <aside class=\"sidebar\" aria-label=\"Documentation\">\n\
           <details class=\"sidebar-toggle\">\n\
             <summary>Menu</summary>\n\
             <nav aria-label=\"Documentation pages\">{sidebar}</nav>\n\
           </details>\n\
           <nav class=\"sidebar-desktop\" aria-label=\"Documentation pages\">{sidebar}</nav>\n\
         </aside>\n\
         <main id=\"main\" class=\"doc-content\">\n\
         {breadcrumbs_html}\
         <article>\n{}</article>\n\
         {pager}\
         </main>\n\
         </div>\n\
         {}\
         <script src=\"/site.js\" defer></script>\n</body>\n</html>\n",
        render_header(true),
        page.html,
        render_footer(version)
    )
}

fn render_sidebar(nav: &[NavItem], current_url: &str) -> String {
    let mut out = String::from("<ul class=\"nav-list\">\n");
    for item in nav {
        let class = if item.depth > 0 {
            " class=\"nav-nested\""
        } else {
            ""
        };
        match &item.page {
            Some(page_rel) => {
                let url = doc_url_path(page_rel);
                let active = if url == current_url {
                    " aria-current=\"page\""
                } else {
                    ""
                };
                out.push_str(&format!(
                    "<li{class}><a href=\"{url}\"{active}>{}</a></li>\n",
                    escape_html(&item.title)
                ));
            }
            None => {
                out.push_str(&format!(
                    "<li class=\"nav-group\">{}</li>\n",
                    escape_html(&item.title)
                ));
            }
        }
    }
    out.push_str("</ul>\n");
    out
}

fn render_breadcrumbs(page: &DocPage) -> String {
    let mut parts = vec![
        "<li><a href=\"/\">Home</a></li>".to_owned(),
        "<li><a href=\"/docs/\">Docs</a></li>".to_owned(),
    ];
    if page.url_path != "/docs/" {
        if let Some(group) = &page.group {
            parts.push(format!("<li><span>{}</span></li>", escape_html(group)));
        }
        parts.push(format!(
            "<li aria-current=\"page\">{}</li>",
            escape_html(&page.title)
        ));
    }
    format!(
        "<nav class=\"breadcrumbs\" aria-label=\"Breadcrumb\"><ol>{}</ol></nav>\n",
        parts.join("")
    )
}

fn render_pager(prev: Option<&DocPage>, next: Option<&DocPage>) -> String {
    if prev.is_none() && next.is_none() {
        return String::new();
    }
    let mut out = String::from("<nav class=\"pager\" aria-label=\"Page navigation\">\n");
    if let Some(p) = prev {
        out.push_str(&format!(
            "<a class=\"pager-link pager-prev\" href=\"{}\"><span class=\"pager-label\">Previous</span><span class=\"pager-title\">{}</span></a>\n",
            p.url_path,
            escape_html(&p.title)
        ));
    } else {
        out.push_str("<span></span>\n");
    }
    if let Some(n) = next {
        out.push_str(&format!(
            "<a class=\"pager-link pager-next\" href=\"{}\"><span class=\"pager-label\">Next</span><span class=\"pager-title\">{}</span></a>\n",
            n.url_path,
            escape_html(&n.title)
        ));
    }
    out.push_str("</nav>\n");
    out
}

fn render_not_found(version: &str) -> String {
    let canonical = format!("{SITE_URL}/404.html");
    let head = render_head(&Head {
        page_title: "Page not found · Igris",
        og_title: "Page not found · Igris",
        description: "The page you requested does not exist on Igris.",
        canonical: &canonical,
        og_type: "website",
        json_ld: None,
        noindex: true,
    });
    format!(
        "<!DOCTYPE html>\n<html lang=\"en\">\n{head}<body>\n\
         <a class=\"skip-link\" href=\"#main\">Skip to content</a>\n\
         {}\
         <main id=\"main\" class=\"not-found\">\n\
           <p class=\"error-code\">404</p>\n\
           <h1>Page not found</h1>\n\
           <p>The page you asked for does not exist or may have moved.</p>\n\
           <div class=\"hero-actions\">\n\
             <a class=\"btn btn-primary\" href=\"/\">Go home</a>\n\
             <a class=\"btn btn-secondary\" href=\"/docs/\">Read the docs</a>\n\
           </div>\n\
         </main>\n\
         {}\
         </body>\n</html>\n",
        render_header(false),
        render_footer(version)
    )
}

struct Head<'a> {
    page_title: &'a str,
    og_title: &'a str,
    description: &'a str,
    canonical: &'a str,
    og_type: &'a str,
    json_ld: Option<&'a Value>,
    noindex: bool,
}

fn render_head(head: &Head<'_>) -> String {
    let og_image = format!("{SITE_URL}/og.png");
    let robots = if head.noindex {
        "<meta name=\"robots\" content=\"noindex\">\n"
    } else {
        ""
    };
    let ld = match head.json_ld {
        Some(value) => format!(
            "<script type=\"application/ld+json\">{}</script>\n",
            escape_json_ld(value)
        ),
        None => String::new(),
    };
    format!(
        "<head>\n\
         <meta charset=\"utf-8\">\n\
         <meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n\
         <title>{}</title>\n\
         <meta name=\"description\" content=\"{}\">\n\
         {robots}\
         <link rel=\"canonical\" href=\"{}\">\n\
         <meta property=\"og:site_name\" content=\"Igris\">\n\
         <meta property=\"og:title\" content=\"{}\">\n\
         <meta property=\"og:description\" content=\"{}\">\n\
         <meta property=\"og:url\" content=\"{}\">\n\
         <meta property=\"og:type\" content=\"{}\">\n\
         <meta property=\"og:image\" content=\"{og_image}\">\n\
         <meta property=\"og:image:width\" content=\"{OG_WIDTH}\">\n\
         <meta property=\"og:image:height\" content=\"{OG_HEIGHT}\">\n\
         <meta property=\"og:image:alt\" content=\"Igris wordmark on a dark background\">\n\
         <meta name=\"twitter:card\" content=\"summary_large_image\">\n\
         <meta name=\"twitter:title\" content=\"{}\">\n\
         <meta name=\"twitter:description\" content=\"{}\">\n\
         <meta name=\"twitter:image\" content=\"{og_image}\">\n\
         <meta name=\"theme-color\" content=\"#15110E\">\n\
         <link rel=\"icon\" href=\"/favicon.ico\" sizes=\"any\">\n\
         <link rel=\"icon\" type=\"image/png\" sizes=\"32x32\" href=\"/assets/brand/igris-icon-32.png\">\n\
         <link rel=\"icon\" type=\"image/png\" sizes=\"192x192\" href=\"/assets/brand/igris-icon-192.png\">\n\
         <link rel=\"icon\" type=\"image/png\" sizes=\"512x512\" href=\"/assets/brand/igris-icon-512.png\">\n\
         <link rel=\"apple-touch-icon\" sizes=\"192x192\" href=\"/assets/brand/igris-icon-192.png\">\n\
         <link rel=\"manifest\" href=\"/site.webmanifest\">\n\
         <link rel=\"stylesheet\" href=\"/style.css\">\n\
         {ld}</head>\n",
        escape_html(head.page_title),
        escape_html(head.description),
        escape_html(head.canonical),
        escape_html(head.og_title),
        escape_html(head.description),
        escape_html(head.canonical),
        escape_html(head.og_type),
        escape_html(head.og_title),
        escape_html(head.description),
    )
}

fn render_header(docs_active: bool) -> String {
    let docs_current = if docs_active {
        " aria-current=\"page\""
    } else {
        ""
    };
    format!(
        "<header class=\"site-header\">\n\
         <div class=\"header-inner\">\n\
           <a class=\"brand-link\" href=\"/\" aria-label=\"Igris home\">\n\
             <img src=\"/assets/brand/igris-wordmark.svg\" alt=\"igris\" width=\"96\" height=\"48\">\n\
           </a>\n\
           <nav class=\"header-nav\" aria-label=\"Primary\">\n\
             <a href=\"/docs/\"{docs_current}>Docs</a>\n\
             <a href=\"{RELEASES_LATEST_URL}\">Releases</a>\n\
             <a href=\"{REPO_URL}\">GitHub</a>\n\
           </nav>\n\
         </div>\n\
         </header>\n"
    )
}

fn render_footer(version: &str) -> String {
    format!(
        "<footer class=\"site-footer\">\n\
         <div class=\"footer-inner\">\n\
           <p>Igris v{} · MIT License</p>\n\
           <nav aria-label=\"Footer\">\n\
             <a href=\"/docs/\">Docs</a>\n\
             <a href=\"{REPO_URL}\">GitHub</a>\n\
             <a href=\"{RELEASES_LATEST_URL}\">Releases</a>\n\
           </nav>\n\
         </div>\n\
         </footer>\n",
        escape_html(version)
    )
}

fn render_sitemap(urls: &[String]) -> String {
    let mut out = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <urlset xmlns=\"http://www.sitemaps.org/schemas/sitemap/0.9\">\n",
    );
    for url in urls {
        out.push_str(&format!("  <url><loc>{}</loc></url>\n", escape_html(url)));
    }
    out.push_str("</urlset>\n");
    out
}

fn render_robots() -> String {
    format!("User-agent: *\nAllow: /\n\nSitemap: {SITE_URL}/sitemap.xml\n")
}

fn render_manifest() -> String {
    let manifest = json!({
        "name": "Igris",
        "short_name": "Igris",
        "start_url": "/",
        "display": "standalone",
        "background_color": "#15110E",
        "theme_color": "#15110E",
        "icons": [
            {
                "src": "/assets/brand/igris-icon-192.png",
                "sizes": "192x192",
                "type": "image/png"
            },
            {
                "src": "/assets/brand/igris-icon-512.png",
                "sizes": "512x512",
                "type": "image/png"
            }
        ]
    });
    serde_json::to_string_pretty(&manifest).expect("manifest json") + "\n"
}

/// Renders the 1200x630 Open Graph PNG from `brand::WORDMARK`, scaled and
/// centered in amber on the dark Braise background.
fn render_og_png() -> Result<Vec<u8>, String> {
    let grid = &brand::WORDMARK;
    let rows = grid.len() as u32;
    let cols = grid[0].chars().count() as u32;
    let scale = 32u32;
    let art_w = cols * scale;
    let art_h = rows * scale;
    let offset_x = (OG_WIDTH - art_w) / 2;
    let offset_y = (OG_HEIGHT - art_h) / 2;

    let mut pixels = vec![0u8; (OG_WIDTH * OG_HEIGHT * 3) as usize];
    for chunk in pixels.as_chunks_mut::<3>().0 {
        *chunk = OG_BG;
    }

    for (gy, row) in grid.iter().enumerate() {
        for (gx, ch) in row.chars().enumerate() {
            let color = match ch {
                '#' | 'a' => OG_AMBER,
                'h' => OG_HOT,
                _ => continue,
            };
            let px0 = offset_x + (gx as u32) * scale;
            let py0 = offset_y + (gy as u32) * scale;
            for py in py0..(py0 + scale) {
                for px in px0..(px0 + scale) {
                    let idx = ((py * OG_WIDTH + px) * 3) as usize;
                    pixels[idx..idx + 3].copy_from_slice(&color);
                }
            }
        }
    }

    let mut buf = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut buf, OG_WIDTH, OG_HEIGHT);
        encoder.set_color(png::ColorType::Rgb);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("cannot write og.png header: {e}"))?;
        writer
            .write_image_data(&pixels)
            .map_err(|e| format!("cannot write og.png pixels: {e}"))?;
    }
    Ok(buf)
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            other => out.push(other),
        }
    }
    out
}

fn escape_json_ld(value: &Value) -> String {
    let raw = serde_json::to_string(value).unwrap_or_else(|_| "{}".to_owned());
    raw.replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

const STYLESHEET: &str = r#":root {
  --bg: #15110E;
  --surface: #211A15;
  --line: #3A2E24;
  --shadow: #5A3F26;
  --text: #EFE3CF;
  --muted: #A8957D;
  --amber: #F0A640;
  --hot: #FFD38A;
  --ember: #D8663F;
  --green: #A9C46F;
  --font-sans: ui-sans-serif, system-ui, -apple-system, "Segoe UI", Roboto, sans-serif;
  --font-mono: ui-monospace, "Cascadia Code", "SFMono-Regular", Menlo, Consolas, monospace;
}

*, *::before, *::after {
  box-sizing: border-box;
}

html {
  background: var(--bg);
  color: var(--text);
  font-family: var(--font-sans);
  line-height: 1.6;
  -webkit-text-size-adjust: 100%;
}

body {
  margin: 0;
  min-height: 100vh;
  display: flex;
  flex-direction: column;
  background: var(--bg);
  color: var(--text);
}

a {
  color: var(--amber);
  text-decoration-thickness: 1px;
  text-underline-offset: 0.18em;
}

a:hover {
  color: var(--hot);
}

:focus-visible {
  outline: 2px solid var(--amber);
  outline-offset: 3px;
}

.skip-link {
  position: absolute;
  left: -9999px;
  top: 0;
  background: var(--amber);
  color: var(--bg);
  padding: 0.6rem 1rem;
  font-weight: 700;
  z-index: 100;
}

.skip-link:focus {
  left: 0.75rem;
  top: 0.75rem;
}

.site-header {
  border-bottom: 2px solid var(--line);
  background: var(--bg);
}

.header-inner {
  max-width: 74rem;
  margin: 0 auto;
  padding: 0.85rem 1rem;
  display: flex;
  align-items: center;
  justify-content: space-between;
  flex-wrap: wrap;
  gap: 0.5rem 1rem;
}

.brand-link {
  display: inline-flex;
  align-items: center;
  text-decoration: none;
}

.brand-link img {
  display: block;
  width: 96px;
  height: 48px;
}

.header-nav {
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  gap: 0.5rem 1.25rem;
  font-family: var(--font-mono);
  font-size: 0.9rem;
}

.header-nav a {
  color: var(--text);
  text-decoration: none;
}

.header-nav a:hover,
.header-nav a[aria-current="page"] {
  color: var(--amber);
}

main {
  flex: 1;
  width: 100%;
}

.landing {
  max-width: 68rem;
  margin: 0 auto;
  padding: 2rem 1rem 4rem;
}

.hero {
  padding: 1.5rem 0 2.5rem;
  border-bottom: 2px solid var(--line);
}

.hero-wordmark {
  display: block;
  width: min(360px, 100%);
  height: auto;
  margin-bottom: 1.5rem;
}

.hero h1 {
  margin: 0 0 1rem;
  font-size: clamp(1.75rem, 5vw, 2.75rem);
  line-height: 1.15;
  letter-spacing: -0.02em;
  color: var(--text);
}

.hero-lead {
  max-width: 44rem;
  margin: 0 0 1.75rem;
  font-size: 1.05rem;
  color: var(--muted);
}

.install-grid {
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 1rem;
  margin-bottom: 1.75rem;
}

.install-label {
  font-family: var(--font-mono);
  font-size: 0.8rem;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--muted);
  margin-bottom: 0.35rem;
}

.hero-actions {
  display: flex;
  flex-wrap: wrap;
  gap: 0.75rem;
}

.btn {
  display: inline-block;
  padding: 0.65rem 1.2rem;
  font-family: var(--font-mono);
  font-size: 0.9rem;
  font-weight: 700;
  text-decoration: none;
  border: 2px solid var(--line);
  box-shadow: 4px 4px 0 var(--shadow);
  transition: transform 0.08s ease;
}

.btn-primary {
  background: var(--amber);
  color: var(--bg);
  border-color: var(--amber);
}

.btn-primary:hover {
  background: var(--hot);
  border-color: var(--hot);
  color: var(--bg);
}

.btn-secondary {
  background: var(--surface);
  color: var(--text);
}

.btn-secondary:hover {
  border-color: var(--amber);
  color: var(--amber);
}

.landing-section {
  padding: 2.5rem 0;
  border-bottom: 2px solid var(--line);
}

.landing-section:last-child {
  border-bottom: none;
}

.landing-section h2 {
  margin: 0 0 1.25rem;
  font-size: 1.5rem;
  color: var(--amber);
}

.card-grid-section ul,
.safety-section ul {
  list-style: none;
  padding: 0;
  margin: 0;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 1rem;
}

.card-grid-section li,
.safety-section li {
  background: var(--surface);
  border: 2px solid var(--line);
  box-shadow: 4px 4px 0 var(--shadow);
  padding: 1rem 1.15rem;
}

.steps-section ol {
  list-style: none;
  padding: 0;
  margin: 0;
  counter-reset: step;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 1rem;
}

.steps-section li {
  counter-increment: step;
  background: var(--surface);
  border: 2px solid var(--line);
  box-shadow: 4px 4px 0 var(--shadow);
  padding: 1rem 1.15rem;
}

.steps-section li::before {
  content: "0" counter(step);
  display: block;
  font-family: var(--font-mono);
  font-weight: 700;
  color: var(--amber);
  margin-bottom: 0.35rem;
}

.harness-section ul {
  list-style: none;
  padding: 0;
  margin: 0;
  display: flex;
  flex-wrap: wrap;
  gap: 0.65rem;
}

.harness-section li {
  background: var(--surface);
  border: 2px solid var(--line);
  padding: 0.45rem 0.85rem;
  font-family: var(--font-mono);
  font-size: 0.9rem;
}

.cta-section p {
  background: var(--surface);
  border: 2px solid var(--amber);
  box-shadow: 4px 4px 0 var(--shadow);
  padding: 1.1rem 1.25rem;
  margin: 0;
}

.docs-layout {
  max-width: 74rem;
  margin: 0 auto;
  width: 100%;
  padding: 1.25rem 1rem 3rem;
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 1.5rem;
}

.sidebar-toggle {
  background: var(--surface);
  border: 2px solid var(--line);
  padding: 0.6rem 0.85rem;
}

.sidebar-toggle summary {
  cursor: pointer;
  font-family: var(--font-mono);
  font-weight: 700;
  color: var(--amber);
}

.sidebar-desktop {
  display: none;
}

.nav-list {
  list-style: none;
  padding: 0;
  margin: 0.5rem 0 0;
  font-size: 0.9rem;
}

.nav-list li {
  margin: 0.25rem 0;
}

.nav-list a {
  display: block;
  padding: 0.25rem 0.5rem;
  color: var(--text);
  text-decoration: none;
  border-left: 2px solid transparent;
}

.nav-list a:hover {
  color: var(--amber);
}

.nav-list a[aria-current="page"] {
  color: var(--amber);
  border-left-color: var(--amber);
  background: var(--surface);
  font-weight: 700;
}

.nav-group {
  margin-top: 1rem;
  padding: 0 0.5rem;
  font-family: var(--font-mono);
  font-size: 0.78rem;
  text-transform: uppercase;
  letter-spacing: 0.06em;
  color: var(--muted);
}

.nav-nested a {
  padding-left: 1rem;
}

.doc-content {
  min-width: 0;
}

.breadcrumbs ol {
  list-style: none;
  padding: 0;
  margin: 0 0 1rem;
  display: flex;
  flex-wrap: wrap;
  gap: 0.35rem;
  font-family: var(--font-mono);
  font-size: 0.82rem;
  color: var(--muted);
}

.breadcrumbs li:not(:last-child)::after {
  content: "/";
  margin-left: 0.35rem;
  color: var(--muted);
}

article h1 {
  margin: 0 0 1rem;
  font-size: clamp(1.6rem, 4vw, 2.2rem);
  line-height: 1.2;
}

article h2 {
  margin: 2rem 0 0.75rem;
  font-size: 1.35rem;
  border-bottom: 2px solid var(--line);
  padding-bottom: 0.3rem;
}

article h3 {
  margin: 1.5rem 0 0.5rem;
  font-size: 1.1rem;
  color: var(--hot);
}

article p,
article ul,
article ol,
article blockquote {
  margin: 0 0 1rem;
  max-width: 72ch;
}

article img {
  max-width: 100%;
  height: auto;
}

article blockquote {
  background: var(--surface);
  border-left: 4px solid var(--amber);
  padding: 0.75rem 1rem;
  color: var(--text);
}

article hr {
  border: 0;
  border-top: 2px solid var(--line);
  margin: 2rem 0;
}

.heading-anchor {
  color: var(--muted);
  text-decoration: none;
  font-family: var(--font-mono);
  font-weight: 400;
  opacity: 0.65;
}

.heading-anchor:hover,
.heading-anchor:focus-visible {
  color: var(--amber);
  opacity: 1;
}

code {
  font-family: var(--font-mono);
  font-size: 0.9em;
  background: var(--surface);
  border: 1px solid var(--line);
  padding: 0.1em 0.3em;
}

.code-block {
  position: relative;
  margin: 0 0 1.15rem;
  background: var(--surface);
  border: 2px solid var(--line);
  box-shadow: 4px 4px 0 var(--shadow);
}

.code-block pre {
  margin: 0;
  padding: 0.95rem 4.75rem 0.95rem 1rem;
  overflow-x: auto;
  font-family: var(--font-mono);
  font-size: 0.87rem;
  line-height: 1.5;
}

.code-block pre code {
  background: none;
  border: 0;
  padding: 0;
  font-size: inherit;
}

.copy-btn {
  position: absolute;
  top: 0.45rem;
  right: 0.45rem;
  background: var(--bg);
  color: var(--amber);
  border: 2px solid var(--line);
  font-family: var(--font-mono);
  font-size: 0.75rem;
  padding: 0.2rem 0.5rem;
  cursor: pointer;
}

.copy-btn:hover {
  border-color: var(--amber);
  color: var(--hot);
}

.copy-btn.copied {
  color: var(--green);
  border-color: var(--green);
}

.table-wrap {
  width: 100%;
  overflow-x: auto;
  margin: 0 0 1.25rem;
  border: 2px solid var(--line);
  background: var(--surface);
}

table {
  width: 100%;
  border-collapse: collapse;
  font-size: 0.92rem;
}

th, td {
  padding: 0.6rem 0.75rem;
  border-bottom: 1px solid var(--line);
  text-align: left;
  vertical-align: top;
}

th {
  font-family: var(--font-mono);
  color: var(--amber);
  border-bottom: 2px solid var(--line);
}

tr:last-child td {
  border-bottom: none;
}

.pager {
  margin-top: 2.5rem;
  padding-top: 1.25rem;
  border-top: 2px solid var(--line);
  display: grid;
  grid-template-columns: minmax(0, 1fr);
  gap: 0.75rem;
}

.pager-link {
  display: flex;
  flex-direction: column;
  padding: 0.75rem 1rem;
  background: var(--surface);
  border: 2px solid var(--line);
  box-shadow: 4px 4px 0 var(--shadow);
  text-decoration: none;
}

.pager-link:hover {
  border-color: var(--amber);
}

.pager-label {
  font-family: var(--font-mono);
  font-size: 0.75rem;
  color: var(--muted);
  text-transform: uppercase;
}

.pager-title {
  color: var(--amber);
  font-weight: 700;
}

.not-found {
  max-width: 40rem;
  margin: 0 auto;
  padding: 4rem 1rem;
}

.error-code {
  margin: 0 0 0.5rem;
  font-family: var(--font-mono);
  font-size: 3rem;
  font-weight: 700;
  color: var(--ember);
}

.site-footer {
  border-top: 2px solid var(--line);
  background: var(--bg);
}

.footer-inner {
  max-width: 74rem;
  margin: 0 auto;
  padding: 1.25rem 1rem;
  display: flex;
  flex-wrap: wrap;
  align-items: center;
  justify-content: space-between;
  gap: 0.75rem;
  font-family: var(--font-mono);
  font-size: 0.85rem;
  color: var(--muted);
}

.footer-inner p {
  margin: 0;
}

.footer-inner nav {
  display: flex;
  gap: 1rem;
}

@media (min-width: 48rem) {
  .card-grid-section ul {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }

  .steps-section ol {
    grid-template-columns: repeat(3, minmax(0, 1fr));
  }

  .safety-section ul {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }

  .pager {
    grid-template-columns: repeat(2, minmax(0, 1fr));
  }

  .pager-next {
    text-align: right;
  }
}

@media (min-width: 58rem) {
  .docs-layout {
    grid-template-columns: 16rem minmax(0, 1fr);
    gap: 2.5rem;
    padding: 2rem 1rem 4rem;
  }

  .sidebar-toggle {
    display: none;
  }

  .sidebar-desktop {
    display: block;
    position: sticky;
    top: 1.25rem;
    max-height: calc(100vh - 2.5rem);
    overflow-y: auto;
  }
}

@media (prefers-reduced-motion: reduce) {
  *, *::before, *::after {
    animation-duration: 0.01ms !important;
    animation-iteration-count: 1 !important;
    transition-duration: 0.01ms !important;
    scroll-behavior: auto !important;
  }
}
"#;

const SCRIPT: &str = r#"(function () {
  var blocks = document.querySelectorAll('.code-block');
  for (var i = 0; i < blocks.length; i++) {
    (function (block) {
      var code = block.querySelector('code');
      if (!code || !navigator.clipboard) return;
      var btn = document.createElement('button');
      btn.type = 'button';
      btn.className = 'copy-btn';
      btn.textContent = 'Copy';
      btn.setAttribute('aria-label', 'Copy code');
      btn.addEventListener('click', function () {
        navigator.clipboard.writeText(code.textContent).then(function () {
          btn.textContent = 'Copied';
          btn.classList.add('copied');
          setTimeout(function () {
            btn.textContent = 'Copy';
            btn.classList.remove('copied');
          }, 1500);
        });
      });
      block.appendChild(btn);
    })(blocks[i]);
  }
})();
"#;

#[cfg(test)]
mod tests {
    use super::*;

    struct TestRoot(PathBuf);

    impl TestRoot {
        fn new(name: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("igris-site-test-{name}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join("docs/guides")).expect("docs dir");
            fs::create_dir_all(dir.join("assets/brand")).expect("brand dir");
            Self(dir)
        }

        fn write(&self, rel: &str, content: &str) {
            let path = self.0.join(rel);
            fs::create_dir_all(path.parent().expect("parent")).expect("parent dir");
            fs::write(path, content).expect("write");
        }

        fn seed_minimal(&self) {
            self.write(
                "Cargo.toml",
                "[workspace]\nresolver = \"3\"\n\n[workspace.package]\nversion = \"0.1.2\"\n",
            );
            self.write(
                "docs/SUMMARY.md",
                "# Summary\n\n- [Overview](index.md)\n- Guides\n  - [Kits](guides/kits.md)\n",
            );
            self.write(
                "docs/landing.md",
                "---\ntitle: Igris\ndescription: Coordinated agents.\n---\n\n# Igris\n\n## Hero\n\n**Your coding agents, coordinated.**\n\nOne control plane.\n\n```sh\ncurl -fsSL https://example.com/install.sh | sh\n```\n\n## Get started\n\nRead [kits](guides/kits.md).\n",
            );
            self.write(
                "docs/index.md",
                "---\ntitle: Overview\ndescription: What Igris adds.\n---\n\n# Overview\n\nSee [kits](guides/kits.md#usage).\n",
            );
            self.write(
                "docs/guides/kits.md",
                "---\ntitle: Kits\ndescription: Scripts that follow you.\n---\n\n# Kits\n\n## Usage\n\nRun a kit. See [changelog](../../CHANGELOG.md).\n",
            );
            self.write("assets/brand/favicon.ico", "ico");
            self.write("assets/brand/igris-wordmark.svg", "<svg/>");
        }
    }

    impl Drop for TestRoot {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn rewrites_relative_anchor_and_external_links() {
        let (href, check) = rewrite_link(
            "../getting-started.md#prerequisites",
            "docs/guides/kits.md",
            Some("guides/kits.md"),
            false,
        );
        assert_eq!(href, "/docs/getting-started/#prerequisites");
        let check = check.expect("internal check");
        assert_eq!(check.target_path, "/docs/getting-started/");
        assert_eq!(check.anchor.as_deref(), Some("prerequisites"));

        let (index_href, _) = rewrite_link("index.md", "docs/kits.md", Some("kits.md"), false);
        assert_eq!(index_href, "/docs/");

        let (outside, check) = rewrite_link(
            "../CHANGELOG.md",
            "docs/releases.md",
            Some("releases.md"),
            false,
        );
        assert_eq!(
            outside,
            "https://github.com/DoniLite/igris/blob/main/CHANGELOG.md"
        );
        assert!(check.is_none());

        let (outside_nested, _) = rewrite_link(
            "../changes/README.md",
            "docs/releases.md",
            Some("releases.md"),
            false,
        );
        assert_eq!(
            outside_nested,
            "https://github.com/DoniLite/igris/blob/main/changes/README.md"
        );

        let (img, _) = rewrite_link(
            "../assets/brand/igris-wordmark.svg",
            "docs/brand.md",
            Some("brand.md"),
            true,
        );
        assert_eq!(img, "/assets/brand/igris-wordmark.svg");

        let (anchor, check) =
            rewrite_link("#versions", "docs/releases.md", Some("releases.md"), false);
        assert_eq!(anchor, "#versions");
        assert_eq!(check.expect("anchor check").target_path, "/docs/releases/");
    }

    #[test]
    fn strips_front_matter_when_rendering() {
        let raw = "---\ntitle: Kits\ndescription: Scripts.\n---\n\n# Kits\n\nBody text.\n";
        let (title, desc) = front_matter(raw).expect("front matter");
        assert_eq!(title, "Kits");
        assert_eq!(desc, "Scripts.");
        let rendered = render_markdown(&body(raw), "docs/kits.md", Some("kits.md"));
        assert!(rendered.html.contains("<h1 id=\"kits\">Kits</h1>"));
        assert!(rendered.html.contains("Body text."));
        assert!(!rendered.html.contains("description:"));
    }

    #[test]
    fn doc_head_has_seo_tags_and_escaped_values() {
        let page = DocPage {
            url_path: "/docs/guides/test/".to_owned(),
            title: "A \"quoted\" <tag> & title".to_owned(),
            description: "Desc with \"quotes\" & <script>.".to_owned(),
            group: Some("Guides".to_owned()),
            html: "<h1 id=\"a-quoted-tag-title\">Test</h1>\n".to_owned(),
        };
        let html = render_doc_page(&page, &[], None, None, "0.1.2");
        assert!(html.contains(
            "<link rel=\"canonical\" href=\"https://igris.donilite.me/docs/guides/test/\">"
        ));
        assert!(html.contains("property=\"og:type\" content=\"article\""));
        assert!(
            html.contains("property=\"og:image\" content=\"https://igris.donilite.me/og.png\"")
        );
        assert!(html.contains("name=\"twitter:card\" content=\"summary_large_image\""));
        assert!(html.contains("A &quot;quoted&quot; &lt;tag&gt; &amp; title · Igris"));
        assert!(html.contains("Desc with &quot;quotes&quot; &amp; &lt;script&gt;."));
        assert!(html.contains("application/ld+json"));
        assert!(html.contains("\"TechArticle\""));
        assert!(html.contains("\"BreadcrumbList\""));
        assert!(html.contains("\\u003cscript\\u003e"));
        assert!(!html.contains("<script>."));
    }

    #[test]
    fn sitemap_lists_every_page() {
        let root = TestRoot::new("sitemap");
        root.seed_minimal();
        let problems = run(false, &root.0).expect("build");
        assert!(problems.is_empty(), "{problems:?}");
        let sitemap = fs::read_to_string(root.0.join("target/site/sitemap.xml")).expect("sitemap");
        assert!(sitemap.contains("<loc>https://igris.donilite.me/</loc>"));
        assert!(sitemap.contains("<loc>https://igris.donilite.me/docs/</loc>"));
        assert!(sitemap.contains("<loc>https://igris.donilite.me/docs/guides/kits/</loc>"));
        assert!(!sitemap.contains("404.html"));
    }

    #[test]
    fn og_png_is_1200_by_630() {
        let bytes = render_og_png().expect("png");
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let reader = decoder.read_info().expect("header");
        let info = reader.info();
        assert_eq!(info.width, 1200);
        assert_eq!(info.height, 630);
    }

    #[test]
    fn check_catches_broken_links_and_anchors() {
        let root = TestRoot::new("broken");
        root.seed_minimal();
        root.write(
            "docs/index.md",
            "---\ntitle: Overview\ndescription: What Igris adds.\n---\n\n# Overview\n\n[bad](missing.md) [bad-anchor](guides/kits.md#nope)\n",
        );
        let problems = run(true, &root.0).expect("check");
        assert!(
            problems.iter().any(|p| p.contains("missing.md")),
            "{problems:?}"
        );
        assert!(problems.iter().any(|p| p.contains("#nope")), "{problems:?}");
        assert!(!root.0.join("target/site").exists());
    }
}
