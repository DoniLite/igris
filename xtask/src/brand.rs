//! Igris's brand assets (spec 0019): the pixel wordmark and icon, drawn as
//! grids and written as SVG into `assets/brand/` by `cargo xtask docs`.

/// The wordmark `igris` on a 12-row grid: the ember dot (`h` corner, `a`),
/// the x-height of 6, the descender of 3. Letters are 2-pixel stems.
pub const WORDMARK: [&str; 12] = [
    "ha..............ha......",
    "aa..............aa......",
    "........................",
    "##..#####.##.##.##..####",
    "##.##..##.####..##.##...",
    "##.##..##.##....##.####.",
    "##.##..##.##....##..####",
    "##.##..##.##....##....##",
    "##..#####.##....##.####.",
    ".......##...............",
    ".......##...............",
    "...#####................",
];

/// The icon: the `i` alone with its ember, on a 16-pixel square.
const ICON: [&str; 16] = [
    "................",
    "......haaa......",
    "......aaaa......",
    "......aaaa......",
    "................",
    "......####......",
    "......####......",
    "......####......",
    "......####......",
    "......####......",
    "......####......",
    "......####......",
    "......####......",
    "......####......",
    "................",
    "................",
];

const BACKGROUND: &str = "#15110E";
/// Letters, ember, ember core on a dark background.
const DARK: [(char, &str); 3] = [('#', "#EFE3CF"), ('a', "#F0A640"), ('h', "#FFD38A")];
/// The same on a light background.
const LIGHT: [(char, &str); 3] = [('#', "#15110E"), ('a', "#C27A1E"), ('h', "#E09A3A")];

/// Every generated brand file, as (path from the repository root, content).
pub fn files() -> Vec<(&'static str, String)> {
    vec![
        (
            "assets/brand/igris-wordmark.svg",
            svg(&WORDMARK, &DARK, 10, None, "igris"),
        ),
        (
            "assets/brand/igris-wordmark-light.svg",
            svg(&WORDMARK, &LIGHT, 10, None, "igris"),
        ),
        (
            "crates/cli/src/banner.txt",
            format!("{}\n", WORDMARK.join("\n")),
        ),
        (
            "assets/brand/igris-icon.svg",
            svg(&ICON, &DARK, 1, Some(BACKGROUND), "igris"),
        ),
    ]
}

/// One rectangle per run of a color on a row, on a grid of `scale` units.
fn svg(
    rows: &[&str],
    ink: &[(char, &str)],
    scale: usize,
    background: Option<&str>,
    title: &str,
) -> String {
    let width = rows[0].chars().count() * scale;
    let height = rows.len() * scale;
    let mut out = format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {width} {height}\" width=\"{width}\" height=\"{height}\" shape-rendering=\"crispEdges\" role=\"img\">\n<title>{title}</title>\n"
    );
    if let Some(color) = background {
        out.push_str(&format!(
            "<rect width=\"{width}\" height=\"{height}\" fill=\"{color}\"/>\n"
        ));
    }
    for (y, row) in rows.iter().enumerate() {
        let cells: Vec<char> = row.chars().collect();
        let mut x = 0;
        while x < cells.len() {
            let Some((_, color)) = ink.iter().find(|(key, _)| *key == cells[x]) else {
                x += 1;
                continue;
            };
            let start = x;
            while x < cells.len() && cells[x] == cells[start] {
                x += 1;
            }
            out.push_str(&format!(
                "<rect x=\"{}\" y=\"{}\" width=\"{}\" height=\"{scale}\" fill=\"{color}\"/>\n",
                start * scale,
                y * scale,
                (x - start) * scale
            ));
        }
    }
    out.push_str("</svg>\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(name: &str) -> String {
        files()
            .into_iter()
            .find(|(path, _)| path.ends_with(name))
            .map(|(_, text)| text)
            .unwrap_or_else(|| panic!("no {name}"))
    }

    #[test]
    fn wordmark_is_drawn_from_rectangles_on_the_grid() {
        let svg = file("igris-wordmark.svg");
        assert!(svg.contains(r#"viewBox="0 0 240 120""#), "{svg}");
        assert!(svg.contains(r#"shape-rendering="crispEdges""#));
        assert!(svg.contains("<rect") && !svg.contains("<text"));
        assert!(svg.contains("#EFE3CF") && svg.contains("#F0A640"));
        let tags: Vec<&str> = svg
            .split('<')
            .skip(1)
            .map(|tag| tag.split([' ', '>']).next().unwrap_or(""))
            .collect();
        assert!(
            tags.iter()
                .all(|tag| ["svg", "rect", "title", "/title", "/svg"].contains(tag)),
            "{tags:?}"
        );
    }

    #[test]
    fn the_terminal_banner_is_the_wordmark_grid() {
        let banner = file("crates/cli/src/banner.txt");
        assert_eq!(banner, format!("{}\n", WORDMARK.join("\n")));
    }

    #[test]
    fn light_wordmark_and_icon_use_their_palettes() {
        let light = file("igris-wordmark-light.svg");
        assert!(
            light.contains("#15110E") && light.contains("#C27A1E"),
            "{light}"
        );
        assert!(!light.contains("#EFE3CF"));
        let icon = file("igris-icon.svg");
        assert!(icon.contains(r#"viewBox="0 0 16 16""#), "{icon}");
        assert!(icon.contains(r##"fill="#15110E""##));
    }
}
