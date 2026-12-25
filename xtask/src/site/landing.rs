//! The landing page: the hero, the live scene, what Igris does, and how to install it.
//!
//! The copy comes from `docs/landing.md`. The scene is drawn by `scene.js` into the
//! SVG this page leaves for it; its scenario names stay in the HTML.

use super::*;

/// Pixel icons, 7 by 7: `#` is the icon's colour, `+` a dark detail.
pub(super) const ICONS: &[(&str, &str, [&str; 7])] = &[
    (
        "ctx",
        "#F0A640",
        [
            "#####..", "#...##.", "#.+..#.", "#.+++#.", "#.....#", "#.+++.#", "#######",
        ],
    ),
    (
        "rec",
        "#EFE3CF",
        [
            ".#####.", "#.....#", "#.+++.#", "#.....#", "#.++..#", "#.....#", ".#####.",
        ],
    ),
    (
        "task",
        "#7FC8A9",
        [
            "...#...", "..###..", ".#####.", "#######", "#..+..#", "#.+++.#", "#######",
        ],
    ),
    (
        "deny",
        "#E5604D",
        [
            ".#####.", "#.....#", "#.+.+.#", "#..+..#", "#.+.+.#", ".#...#.", "..###..",
        ],
    ),
    (
        "kit",
        "#C9A0DC",
        [
            "..###..", "###.###", "#######", "#..+..#", "#.+++.#", "#..+..#", "#######",
        ],
    ),
    (
        "key",
        "#E8C86A",
        [
            ".###...", "#...#..", "#.+.#..", "#...#..", ".####..", "...####", "...#.##",
        ],
    ),
    (
        "book",
        "#EFE3CF",
        [
            "###.###", "#.+#+.#", "#.+#+.#", "#..#..#", "#..#..#", "###.###", "...#...",
        ],
    ),
    (
        "tag",
        "#EFE3CF",
        [
            "####...", "#..##..", "#.+..#.", "#....##", ".#....#", "..#..#.", "...##..",
        ],
    ),
    (
        "git",
        "#EFE3CF",
        [
            "+.....+", "#.....#", "#..+..#", "#.###.#", "#..#..#", ".#.#.#.", "..###..",
        ],
    ),
    (
        "down",
        "#15110E",
        [
            "...#...", "...#...", "...#...", ".#.#.#.", "..###..", "...#...", "#######",
        ],
    ),
];

/// The icon of each row under "What it does", in order.
const ROW_ICONS: &[&str] = &["rec", "task", "ctx", "deny", "kit", "key"];

/// The scene's scenarios, in the order `scene.js` plays them: icon, name, one line.
const SCENES: &[(&str, &str, &str)] = &[
    ("rec", "Hand over", "Codex continues Claude's work"),
    ("task", "Parallel tasks", "three tasks, two machines"),
    ("ctx", "Shared context", "a new agent knows the project"),
    ("deny", "Blocked", "a deny rule stops a risky read"),
];

const LEGEND: &[(&str, &str)] = &[
    ("ctx", "project context"),
    ("rec", "session record"),
    ("task", "task"),
    ("deny", "blocked by a rule"),
];

/// An inline SVG of a pixel icon, one rect per lit pixel, hidden from screen readers.
pub(super) fn pixel_icon(name: &str, class: &str) -> String {
    let Some((_, color, rows)) = ICONS.iter().find(|icon| icon.0 == name) else {
        return String::new();
    };
    let mut out = format!(
        "<svg class=\"{class}\" viewBox=\"0 0 7 7\" aria-hidden=\"true\" focusable=\"false\" shape-rendering=\"crispEdges\">"
    );
    for (y, row) in rows.iter().enumerate() {
        for (x, ch) in row.chars().enumerate() {
            let fill = match ch {
                '#' => color,
                '+' => "#15110E",
                _ => continue,
            };
            out.push_str(&format!(
                "<rect x=\"{x}\" y=\"{y}\" width=\"1\" height=\"1\" fill=\"{fill}\"/>"
            ));
        }
    }
    out.push_str("</svg>");
    out
}

/// The tagline with `_words_` turned into the highlighted words.
fn highlight(tagline: &str) -> String {
    let escaped = escape_html(tagline);
    let mut parts = escaped.splitn(3, '_');
    match (parts.next(), parts.next(), parts.next()) {
        (Some(before), Some(words), Some(after)) => format!("{before}<em>{words}</em>{after}"),
        _ => escaped,
    }
}

fn render_scene() -> String {
    let mut tabs = String::new();
    for (i, (icon, name, line)) in SCENES.iter().enumerate() {
        let selected = if i == 0 { "true" } else { "false" };
        tabs.push_str(&format!(
            "<button type=\"button\" role=\"tab\" aria-selected=\"{selected}\" data-scene=\"{i}\">{}<b>{}</b><span>{}</span><i class=\"scene-bar\"></i></button>\n",
            pixel_icon(icon, "pixel-icon"),
            escape_html(name),
            escape_html(line)
        ));
    }
    let legend: String = LEGEND
        .iter()
        .map(|(icon, label)| {
            format!(
                "<span>{}{}</span>",
                pixel_icon(icon, "pixel-icon"),
                escape_html(label)
            )
        })
        .collect();
    format!(
        "<section class=\"scene-stage\" aria-label=\"Igris at work: agents share context, records and tasks through it\">\n\
         <div class=\"scene\" id=\"scene\">\n\
         <svg id=\"scene-svg\" role=\"img\" aria-label=\"Claude Code, Codex, Hermes, OpenCode and Antigravity exchange context, session records and tasks through Igris, and a deny rule stops a risky read\"></svg>\n\
         <div class=\"scene-tip\" id=\"scene-tip\" role=\"tooltip\"></div>\n\
         </div>\n\
         <div class=\"scene-console\">\n\
         <div class=\"scene-term\"><span class=\"scene-prompt\">$</span><span id=\"scene-term\">igris record update</span></div>\n\
         <div class=\"scene-tabs\" role=\"tablist\" aria-label=\"Scenarios\">\n{tabs}</div>\n\
         <div class=\"scene-legend\">{legend}</div>\n\
         <p class=\"scene-note\">Everything travels through Igris: agents never talk to each other directly.</p>\n\
         </div>\n\
         </section>\n"
    )
}

/// The `### ` subsections of a section: title and body.
fn subsections(content: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for line in content.lines() {
        if let Some(title) = line.strip_prefix("### ") {
            out.push((title.trim().to_owned(), String::new()));
        } else if let Some((_, body)) = out.last_mut() {
            body.push_str(line);
            body.push('\n');
        }
    }
    out
}

pub(super) fn render_landing(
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
    let (mut sh_cmd, mut ps_cmd) = (SHELL_INSTALL.to_owned(), POWERSHELL_INSTALL.to_owned());

    for (heading, content) in &sections {
        if heading.eq_ignore_ascii_case("Hero") {
            let (tagline, copy, sh, ps) = parse_hero(content);
            (sh_cmd, ps_cmd) = (sh, ps);
            hero_html = format!(
                "<section class=\"hero\" aria-labelledby=\"hero-title\">\n\
                 <h1 id=\"hero-title\">{}</h1>\n\
                 <p class=\"hero-lead\">{}</p>\n\
                 <div class=\"hero-actions\">\n\
                   <a class=\"btn btn-primary\" href=\"#get-started\">{}Install Igris</a>\n\
                   <a class=\"btn btn-secondary\" href=\"/docs/\">{}Read the docs</a>\n\
                 </div>\n\
                 </section>\n",
                highlight(&tagline),
                escape_html(&copy),
                pixel_icon("down", "pixel-icon"),
                pixel_icon("book", "pixel-icon")
            );
        }
    }

    for (heading, content) in sections {
        if heading.eq_ignore_ascii_case("Hero") {
            continue;
        }
        let slug = slugify(&heading);
        headings.push(slug.clone());
        let lower = heading.to_ascii_lowercase();
        let inner = if lower == "what it does" {
            let mut rows = String::new();
            for (i, (title, body)) in subsections(&content).into_iter().enumerate() {
                let icon = ROW_ICONS.get(i).copied().unwrap_or("ctx");
                let row_slug = slugify(&title);
                headings.push(row_slug.clone());
                let rendered = render_markdown(&body, "docs/landing.md", None);
                links.extend(rendered.links);
                rows.push_str(&format!(
                    "<article class=\"feature-row\">\n\
                     <div class=\"feature-text\">\n<h3 id=\"{row_slug}\">{}{}</h3>\n{}</div>\n\
                     <div class=\"feature-art\" data-art=\"{icon}\" aria-hidden=\"true\">{}</div>\n\
                     </article>\n",
                    pixel_icon(icon, "pixel-icon"),
                    escape_html(&title),
                    rendered.html,
                    pixel_icon(icon, "feature-icon")
                ));
            }
            rows
        } else {
            let rendered = render_markdown(&content, "docs/landing.md", None);
            headings.extend(rendered.headings);
            links.extend(rendered.links);
            if lower == "get started" {
                format!(
                    "<div class=\"install-grid\">\n{}{}</div>\n{}\
                     <div class=\"hero-actions\"><a class=\"btn btn-primary\" href=\"/docs/getting-started/\">Get started</a></div>\n",
                    render_install_block("Windows, in PowerShell", "powershell", &ps_cmd),
                    render_install_block("Linux or macOS, in a shell", "sh", &sh_cmd),
                    rendered.html
                )
            } else {
                rendered.html
            }
        };
        let class = match lower.as_str() {
            "what it does" => "landing-section features-section",
            "how it works" => "landing-section steps-section",
            "works with" => "landing-section harness-section",
            "safe by design" => "landing-section safety-section",
            "get started" => "landing-section cta-section",
            _ => "landing-section",
        };
        body_sections.push_str(&format!(
            "<section class=\"{class}\" aria-labelledby=\"{slug}\">\n\
             <h2 id=\"{slug}\">{} <a class=\"heading-anchor\" href=\"#{slug}\" aria-label=\"Link to {}\">#</a></h2>\n\
             {inner}\
             </section>\n",
            escape_html(&heading),
            escape_html(&heading)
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
         <script>document.documentElement.classList.add('js')</script>\n\
         <a class=\"skip-link\" href=\"#main\">Skip to content</a>\n\
         {}\
         <main id=\"main\" class=\"landing\">\n\
         <div class=\"landing-world\">\n{hero_html}{}</div>\n\
         <div class=\"landing-body\">\n{body_sections}</div>\n\
         </main>\n\
         {}\
         <script src=\"/site.js\" defer></script>\n\
         <script src=\"/scene.js\" defer></script>\n</body>\n</html>\n",
        render_header(false),
        render_scene(),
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

#[cfg(test)]
mod tests {
    use super::*;

    const LANDING: &str = "# Igris\n\n## Hero\n\n**Why use one coding agent when you can use _them all_?**\n\nOne memory for every harness.\n\n```sh\ncurl -fsSL https://example.com/install.sh | sh\n```\n\n## What it does\n\n### Pick up where another agent stopped\n\nEvery session keeps a record. [Context and memory](guides/kits.md)\n\n### Your rules, in every harness\n\nDeny and ask rules.\n\n## Get started\n\nRead [kits](guides/kits.md).\n";

    fn landing() -> RenderedMarkdown {
        render_landing(LANDING, "Igris", "Coordinated agents.", "0.2.0")
    }

    #[test]
    fn the_hero_asks_the_question_with_the_last_words_highlighted_and_no_second_wordmark() {
        let html = landing().html;
        assert!(html.contains("Why use one coding agent when you can use <em>them all</em>?"));
        assert!(!html.contains("hero-wordmark"));
        assert!(html.contains("href=\"#get-started\""));
    }

    #[test]
    fn the_scene_is_on_the_page_with_its_four_scenarios_in_the_html() {
        let html = landing().html;
        assert!(html.contains("id=\"scene-svg\""));
        for title in ["Hand over", "Parallel tasks", "Shared context", "Blocked"] {
            assert!(html.contains(&format!("<b>{title}</b>")), "{title}");
        }
        assert!(html.contains("<script src=\"/scene.js\" defer></script>"));
        assert!(html.contains("project context") && html.contains("blocked by a rule"));
    }

    #[test]
    fn each_thing_igris_does_is_a_row_with_an_icon_and_its_links_are_checked() {
        let rendered = landing();
        assert_eq!(rendered.html.matches("class=\"feature-row\"").count(), 2);
        assert!(
            rendered
                .html
                .contains("<h3 id=\"pick-up-where-another-agent-stopped\">")
        );
        assert!(rendered.html.contains("class=\"pixel-icon\""));
        assert!(
            rendered.html.contains("data-art=\"rec\"")
                && rendered.html.contains("data-art=\"task\"")
        );
        assert!(
            rendered
                .links
                .iter()
                .filter(|l| l.target_path.contains("kits"))
                .count()
                >= 2
        );
    }

    #[test]
    fn get_started_gives_both_install_commands() {
        let html = landing().html;
        let start = html.find("id=\"get-started\"").expect("get started");
        let tail = &html[start..];
        assert!(tail.contains("curl -fsSL https://example.com/install.sh | sh"));
        assert!(tail.contains("install.ps1 | iex"));
    }

    #[test]
    fn a_pixel_icon_is_one_rect_per_lit_pixel() {
        let svg = pixel_icon("task", "pixel-icon");
        assert!(svg.starts_with("<svg class=\"pixel-icon\" viewBox=\"0 0 7 7\""));
        assert!(svg.contains("aria-hidden=\"true\""));
        let lit = ICONS
            .iter()
            .find(|i| i.0 == "task")
            .unwrap()
            .2
            .iter()
            .map(|r| r.chars().filter(|c| *c != '.').count())
            .sum::<usize>();
        assert_eq!(svg.matches("<rect").count(), lit);
    }
}
