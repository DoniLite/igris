//! The release page: `cargo xtask release notes`, built from the version's
//! changelog section, with the brand, copyable install blocks, the
//! contributors, and links. Every release uses it (release.yml).

/// What a release page is made from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// `OWNER/NAME` on GitHub.
    pub repo: String,
    /// `vX.Y.Z`.
    pub tag: String,
    /// The tag before this one, for the comparison link.
    pub previous: Option<String>,
    /// The version's changelog section without its heading.
    pub body: String,
    /// `@login` for GitHub accounts, or plain author names offline.
    pub contributors: Vec<String>,
}

/// The version's section of `changelog`, without its heading; `None` when
/// there is none or it is empty.
pub fn section_body(changelog: &str, version: &str) -> Option<String> {
    let changelog = changelog.replace("\r\n", "\n");
    let heading = format!("## {version}");
    let mut lines = changelog.lines();
    lines.find(|line| {
        line.strip_prefix(&heading)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with(' '))
    })?;
    let body: Vec<&str> = lines.take_while(|line| !line.starts_with("## ")).collect();
    let body = body.join("\n").trim().to_owned();
    (!body.is_empty()).then_some(body)
}

/// Contributors once each (case ignored, first spelling kept), sorted
/// ignoring `@` and case, without bots or blanks.
pub fn contributors(names: &[String]) -> Vec<String> {
    let key = |name: &str| name.trim_start_matches('@').to_lowercase();
    let mut out: Vec<String> = Vec::new();
    for name in names.iter().map(|name| name.trim()) {
        if name.trim_start_matches('@').is_empty()
            || name.ends_with("[bot]")
            || out.iter().any(|kept| key(kept) == key(name))
        {
            continue;
        }
        out.push(name.to_owned());
    }
    out.sort_by_key(|name| key(name));
    out
}

/// The page in GitHub Markdown.
pub fn page(page: &Page) -> String {
    let Page {
        repo, tag, body, ..
    } = page;
    let raw = format!("https://raw.githubusercontent.com/{repo}/{tag}/assets/brand");
    let blob = format!("https://github.com/{repo}/blob/{tag}");
    let download = format!("https://github.com/{repo}/releases/latest/download");
    let site = crate::site::SITE_URL;
    let mut out = format!(
        "<p>\n  <picture>\n    <source media=\"(prefers-color-scheme: dark)\" srcset=\"{raw}/igris-wordmark.svg\">\n    <img alt=\"igris\" src=\"{raw}/igris-wordmark-light.svg\" width=\"200\" height=\"100\">\n  </picture>\n</p>\n\n{body}\n"
    );
    if body.lines().any(|line| line.trim() == "### Breaking") {
        out.push_str(&format!(
            "\n## Upgrading\n\nThis release changes a public surface. `igris update` migrates your files and keeps a backup; read the Breaking entries above and [what a breaking change promises]({blob}/docs/releases.md#versions).\n"
        ));
    }
    out.push_str(&format!(
        "\n## Install\n\nWindows, in PowerShell:\n\n```powershell\nirm {download}/install.ps1 | iex\n```\n\nLinux or macOS, in a shell:\n\n```sh\ncurl -fsSL {download}/install.sh | sh\n```\n\nThen follow [getting started]({site}/docs/getting-started/).\n\n## Update\n\n```sh\nigris update\n```\n\n## Verify\n\nCheck downloaded assets against the checksums, then their build provenance:\n\n```sh\nsha256sum -c SHA256SUMS --ignore-missing\ngh attestation verify <file> --repo {repo}\n```\n"
    ));
    if !page.contributors.is_empty() {
        let names = &page.contributors;
        let list = match names.split_last() {
            Some((last, [])) => last.clone(),
            Some((last, rest)) => format!("{} and {last}", rest.join(", ")),
            None => String::new(),
        };
        out.push_str(&format!("\n## Contributors\n\nThanks to {list}.\n"));
    }
    out.push_str(&format!(
        "\n## Links\n\n- [Documentation]({site}/docs/)\n- [Full changelog]({blob}/CHANGELOG.md)\n"
    ));
    if let Some(previous) = &page.previous {
        out.push_str(&format!(
            "- [Changes since {previous}](https://github.com/{repo}/compare/{previous}...{tag})\n"
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGELOG: &str = "# Changelog\n\n## 0.2.0 (2026-12-30)\n\nThe interactive CLI.\n\n### Added\n\n- Welcome screen.\n\n## 0.1.2 (2026-12-24)\n\n### Changed\n\n- macOS.\n";

    fn sample() -> Page {
        Page {
            repo: "DoniLite/igris".to_owned(),
            tag: "v0.2.0".to_owned(),
            previous: Some("v0.1.2".to_owned()),
            body: "The interactive CLI.\n\n### Added\n\n- Welcome screen.".to_owned(),
            contributors: vec!["@DoniLite".to_owned(), "@octo".to_owned()],
        }
    }

    #[test]
    fn the_section_body_is_found_without_its_heading() {
        assert_eq!(
            section_body(CHANGELOG, "0.2.0").as_deref(),
            Some("The interactive CLI.\n\n### Added\n\n- Welcome screen.")
        );
        assert_eq!(
            section_body(CHANGELOG, "0.1.2").as_deref(),
            Some("### Changed\n\n- macOS.")
        );
        assert_eq!(section_body(CHANGELOG, "0.1.0"), None);
        assert_eq!(section_body(CHANGELOG, "0.2"), None);
        assert_eq!(
            section_body("# Changelog\n\n## 0.3.0 (d)\n\n## 0.2.0 (d)\n", "0.3.0"),
            None
        );
    }

    #[test]
    fn contributors_are_listed_once_without_bots() {
        let names: Vec<String> = [
            "@octo",
            "@DoniLite",
            "@dependabot[bot]",
            " ",
            "@Octo",
            "@alice",
            "Ada",
        ]
        .iter()
        .map(|n| n.to_string())
        .collect();
        assert_eq!(
            contributors(&names),
            ["Ada", "@alice", "@DoniLite", "@octo"]
        );
    }

    #[test]
    fn the_page_has_the_brand_the_changes_and_copyable_commands() {
        let page = page(&sample());
        let at = |text: &str| {
            page.find(text)
                .unwrap_or_else(|| panic!("missing {text}\n{page}"))
        };
        assert!(
            at(
                "https://raw.githubusercontent.com/DoniLite/igris/v0.2.0/assets/brand/igris-wordmark.svg"
            ) < at("The interactive CLI.")
        );
        assert!(page.contains("igris-wordmark-light.svg"));
        assert!(at("- Welcome screen.") < at("## Install"));
        assert!(page.contains("```powershell\nirm https://github.com/DoniLite/igris/releases/latest/download/install.ps1 | iex\n```"));
        assert!(page.contains("```sh\ncurl -fsSL https://github.com/DoniLite/igris/releases/latest/download/install.sh | sh\n```"));
        assert!(page.contains("```sh\nigris update\n```"));
        assert!(page.contains("sha256sum -c SHA256SUMS --ignore-missing"));
        assert!(page.contains("gh attestation verify <file> --repo DoniLite/igris"));
        assert!(page.contains("## Contributors\n\nThanks to @DoniLite and @octo."));
        assert!(page.contains("https://github.com/DoniLite/igris/compare/v0.1.2...v0.2.0"));
        assert!(
            page.contains("[getting started](https://igris.donilite.me/docs/getting-started/)")
        );
        assert!(page.contains("- [Documentation](https://igris.donilite.me/docs/)"));
        assert!(!page.contains("Upgrading"));
    }

    #[test]
    fn a_breaking_release_says_how_to_upgrade() {
        let mut breaking = sample();
        breaking
            .body
            .push_str("\n\n### Breaking\n\n- The registry moves.");
        assert!(page(&breaking).contains("## Upgrading"));
        assert!(page(&breaking).contains("docs/releases.md"));
    }

    #[test]
    fn contributors_without_logins_and_a_first_release_still_read_well() {
        let mut offline = sample();
        offline.contributors = vec!["Ada Lovelace".to_owned()];
        offline.previous = None;
        let page = page(&offline);
        assert!(page.contains("Thanks to Ada Lovelace."), "{page}");
        assert!(!page.contains("/compare/"));
        let mut three = sample();
        three.contributors = vec!["@a".into(), "@b".into(), "@c".into()];
        assert!(super::page(&three).contains("Thanks to @a, @b and @c."));
        let mut none = sample();
        none.contributors.clear();
        assert!(!super::page(&none).contains("## Contributors"));
    }
}
