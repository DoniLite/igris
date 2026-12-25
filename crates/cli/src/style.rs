//! The CLI's look (spec 0019 §6, spec 0021): color roles and symbols in a
//! terminal, plain text everywhere else.

/// How much color the terminal shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Color {
    None,
    Ansi256,
    True,
}

/// The look of one run of the CLI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Style {
    pub color: Color,
    /// Whether the terminal shows the symbols; otherwise ASCII fallbacks.
    pub unicode: bool,
}

/// The Braise palette (spec 0019).
const AMBER: (u8, u8, u8) = (0xF0, 0xA6, 0x40);
const MUTED: (u8, u8, u8) = (0xA8, 0x95, 0x7D);
const GREEN: (u8, u8, u8) = (0xA9, 0xC4, 0x6F);
const EMBER: (u8, u8, u8) = (0xD8, 0x66, 0x3F);

impl Style {
    /// No color, ASCII symbols: output that is not a terminal.
    pub(crate) fn plain() -> Style {
        Style {
            color: Color::None,
            unicode: false,
        }
    }

    fn paint(&self, (r, g, b): (u8, u8, u8), text: &str) -> String {
        match self.color {
            Color::None => text.to_owned(),
            Color::Ansi256 => format!("\u{1b}[38;5;{}m{text}\u{1b}[39m", nearest_256((r, g, b))),
            Color::True => format!("\u{1b}[38;2;{r};{g};{b}m{text}\u{1b}[39m"),
        }
    }

    fn symbol(&self, unicode: &'static str, ascii: &'static str) -> &'static str {
        if self.unicode { unicode } else { ascii }
    }

    /// Text to act on: a command to run, the selected item.
    pub(crate) fn act(&self, text: &str) -> String {
        self.paint(AMBER, text)
    }

    /// Hints, paths, secondary detail.
    pub(crate) fn muted(&self, text: &str) -> String {
        self.paint(MUTED, text)
    }

    /// Success.
    pub(crate) fn good(&self, text: &str) -> String {
        self.paint(GREEN, text)
    }

    /// Errors and refusals.
    pub(crate) fn bad(&self, text: &str) -> String {
        self.paint(EMBER, text)
    }

    /// Done or healthy.
    pub(crate) fn done(&self) -> &'static str {
        self.symbol("◆", "*")
    }

    /// Waiting or needs attention.
    pub(crate) fn wait(&self) -> &'static str {
        self.symbol("◇", "o")
    }

    /// Failed or refused.
    pub(crate) fn fail(&self) -> &'static str {
        self.symbol("✕", "x")
    }

    /// A change from one value to another.
    pub(crate) fn arrow(&self) -> &'static str {
        self.symbol("→", "->")
    }
}

/// The look decided once per run; plain until [`init`] runs.
static CURRENT: std::sync::OnceLock<Style> = std::sync::OnceLock::new();
/// Whether this run talks to a person at a terminal.
static TERMINAL: std::sync::OnceLock<bool> = std::sync::OnceLock::new();

/// Decides the look of this run from the terminal and the environment.
pub(crate) fn init(no_color: bool) {
    use std::io::IsTerminal;
    let terminal = std::io::stdout().is_terminal() && virtual_terminal();
    let style = decide(
        |name| std::env::var(name).ok(),
        terminal,
        cfg!(windows),
        no_color,
    );
    let _ = CURRENT.set(style);
    let _ = TERMINAL.set(terminal);
}

/// Whether standard output is a terminal a person reads: banners and
/// welcome screens only then.
pub(crate) fn terminal() -> bool {
    TERMINAL.get().copied().unwrap_or(false)
}

/// How a state reads at a glance.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Mark {
    Done,
    Wait,
    Fail,
}

impl Style {
    /// The symbol of a state, colored, and a space; empty when `terminal`
    /// is false, so output that is not a terminal stays as it was.
    pub(crate) fn mark(&self, mark: Mark, terminal: bool) -> String {
        if !terminal {
            return String::new();
        }
        let symbol = match mark {
            Mark::Done => self.good(self.done()),
            Mark::Wait => self.act(self.wait()),
            Mark::Fail => self.bad(self.fail()),
        };
        format!("{symbol} ")
    }
}

/// The mark of a task status.
pub(crate) fn task_mark(status: &str) -> Mark {
    match status {
        "succeeded" | "running" => Mark::Done,
        "failed" | "cancelled" | "timed-out" | "lost" => Mark::Fail,
        _ => Mark::Wait,
    }
}

/// `args` without `--no-color` (before any `--`), and whether it was there.
pub(crate) fn take_no_color(args: Vec<String>) -> (Vec<String>, bool) {
    let end = args
        .iter()
        .position(|arg| arg == "--")
        .unwrap_or(args.len());
    let found = args[..end].iter().any(|arg| arg == "--no-color");
    let kept = args
        .into_iter()
        .enumerate()
        .filter(|(index, arg)| *index >= end || arg != "--no-color")
        .map(|(_, arg)| arg)
        .collect();
    (kept, found)
}

/// The look of this run.
pub(crate) fn current() -> Style {
    CURRENT.get().copied().unwrap_or_else(Style::plain)
}

/// The look for output that is or is not a terminal, given the
/// environment (`NO_COLOR`, `TERM`, `COLORTERM`, `WT_SESSION`,
/// `IGRIS_ASCII`) and `--no-color`.
fn decide(
    env: impl Fn(&str) -> Option<String>,
    terminal: bool,
    windows: bool,
    no_color: bool,
) -> Style {
    let term = env("TERM").unwrap_or_default();
    if !terminal || term == "dumb" {
        return Style::plain();
    }
    let set = |name: &str| env(name).is_some_and(|value| !value.is_empty());
    let color = if no_color || set("NO_COLOR") {
        Color::None
    } else if env("COLORTERM").is_some_and(|value| value == "truecolor" || value == "24bit")
        || set("WT_SESSION")
        || (windows && term.is_empty())
    {
        Color::True
    } else {
        Color::Ansi256
    };
    let unicode = !(set("IGRIS_ASCII") || term == "linux");
    Style { color, unicode }
}

/// Turns on escape sequences in a Windows console; elsewhere they work.
#[cfg(windows)]
fn virtual_terminal() -> bool {
    use windows_sys::Win32::System::Console::{
        ENABLE_VIRTUAL_TERMINAL_PROCESSING, GetConsoleMode, GetStdHandle, STD_OUTPUT_HANDLE,
        SetConsoleMode,
    };
    // SAFETY: plain console calls on this process's own output handle.
    unsafe {
        let handle = GetStdHandle(STD_OUTPUT_HANDLE);
        let mut mode = 0;
        GetConsoleMode(handle, &mut mode) != 0
            && (mode & ENABLE_VIRTUAL_TERMINAL_PROCESSING != 0
                || SetConsoleMode(handle, mode | ENABLE_VIRTUAL_TERMINAL_PROCESSING) != 0)
    }
}

#[cfg(not(windows))]
fn virtual_terminal() -> bool {
    true
}

/// The wordmark grid, generated from the brand source by `cargo xtask docs`.
const BANNER: &str = include_str!("banner.txt");

/// What the banner says beside the wordmark.
const TAGLINE: &str = "a lieutenant for your coding agents";

/// The welcome banner: the wordmark in half blocks, 24 columns by 6 lines,
/// with the version and the tagline; one plain line without symbols.
pub(crate) fn banner(style: &Style, version: &str) -> String {
    if !style.unicode {
        return format!("igris {version} — {TAGLINE}\n");
    }
    let ink = |cell: char| match cell {
        '#' => Some((0xEF, 0xE3, 0xCF)),
        'a' => Some(AMBER),
        'h' => Some((0xFF, 0xD3, 0x8A)),
        _ => None,
    };
    let rows: Vec<Vec<char>> = BANNER.lines().map(|row| row.chars().collect()).collect();
    let side = [
        String::new(),
        String::new(),
        style.act(&format!("igris {version}")),
        style.muted(TAGLINE),
        String::new(),
        String::new(),
    ];
    let mut out = String::new();
    for (index, pair) in rows.chunks(2).enumerate() {
        let empty = Vec::new();
        let (top, bottom) = (&pair[0], pair.get(1).unwrap_or(&empty));
        for (column, &pixel) in top.iter().enumerate() {
            let upper = ink(pixel);
            let lower = bottom.get(column).copied().and_then(ink);
            out.push_str(&cell(style, upper, lower));
        }
        if style.color != Color::None {
            out.push_str("\u{1b}[0m");
        }
        let text = side.get(index).map(String::as_str).unwrap_or("");
        if !text.is_empty() {
            out.push_str("   ");
            out.push_str(text);
        }
        out.push('\n');
    }
    out
}

/// One character cell of the banner: two pixels, upper and lower.
fn cell(style: &Style, upper: Option<(u8, u8, u8)>, lower: Option<(u8, u8, u8)>) -> String {
    let fore = |rgb: (u8, u8, u8)| match style.color {
        Color::None => String::new(),
        Color::Ansi256 => format!("\u{1b}[38;5;{}m", nearest_256(rgb)),
        Color::True => format!("\u{1b}[38;2;{};{};{}m", rgb.0, rgb.1, rgb.2),
    };
    let back = |rgb: (u8, u8, u8)| match style.color {
        Color::None => String::new(),
        Color::Ansi256 => format!("\u{1b}[48;5;{}m", nearest_256(rgb)),
        Color::True => format!("\u{1b}[48;2;{};{};{}m", rgb.0, rgb.1, rgb.2),
    };
    let reset_back = if style.color == Color::None {
        ""
    } else {
        "\u{1b}[49m"
    };
    match (upper, lower) {
        (None, None) => format!("{reset_back} "),
        (Some(up), None) => format!("{reset_back}{}▀", fore(up)),
        (None, Some(down)) => format!("{reset_back}{}▄", fore(down)),
        (Some(up), Some(down)) if up == down || style.color == Color::None => {
            format!("{reset_back}{}█", fore(up))
        }
        (Some(up), Some(down)) => format!("{}{}▀", fore(up), back(down)),
    }
}

/// The nearest color of the 256-color palette's 6×6×6 cube and gray ramp.
fn nearest_256((r, g, b): (u8, u8, u8)) -> u8 {
    const LEVELS: [i32; 6] = [0, 95, 135, 175, 215, 255];
    let distance = |(x, y, z): (i32, i32, i32)| {
        (x - i32::from(r)).pow(2) + (y - i32::from(g)).pow(2) + (z - i32::from(b)).pow(2)
    };
    let level = |value: u8| {
        (0..6)
            .min_by_key(|&index: &usize| (LEVELS[index] - i32::from(value)).abs())
            .unwrap_or(0)
    };
    let (ri, gi, bi) = (level(r), level(g), level(b));
    let cube = 16 + 36 * ri + 6 * gi + bi;
    let cube_distance = distance((LEVELS[ri], LEVELS[gi], LEVELS[bi]));
    let (gray, gray_distance) = (0..24)
        .map(|step: i32| {
            let value = 8 + 10 * step;
            (232 + step, distance((value, value, value)))
        })
        .min_by_key(|&(_, d)| d)
        .unwrap_or((232, i32::MAX));
    if gray_distance < cube_distance {
        gray as u8
    } else {
        cube as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn styled(color: Color, unicode: bool) -> Style {
        Style { color, unicode }
    }

    #[test]
    fn plain_output_has_no_escape_and_ascii_symbols() {
        let plain = Style::plain();
        for text in [
            plain.act("x"),
            plain.muted("x"),
            plain.good("x"),
            plain.bad("x"),
        ] {
            assert_eq!(text, "x");
        }
        assert_eq!(
            [plain.done(), plain.wait(), plain.fail(), plain.arrow()],
            ["*", "o", "x", "->"]
        );
    }

    #[test]
    fn a_true_color_terminal_gets_the_exact_palette_and_symbols() {
        let style = styled(Color::True, true);
        assert_eq!(style.act("run"), "\u{1b}[38;2;240;166;64mrun\u{1b}[39m");
        assert_eq!(style.bad("no"), "\u{1b}[38;2;216;102;63mno\u{1b}[39m");
        assert_eq!(
            [style.done(), style.wait(), style.fail(), style.arrow()],
            ["◆", "◇", "✕", "→"]
        );
    }

    #[test]
    fn a_256_color_terminal_gets_the_nearest_values() {
        assert_eq!(nearest_256(AMBER), 215);
        assert_eq!(nearest_256(GREEN), 149);
        assert_eq!(nearest_256((0x80, 0x80, 0x80)), 244);
        let style = styled(Color::Ansi256, false);
        assert_eq!(style.good("ok"), "\u{1b}[38;5;149mok\u{1b}[39m");
        assert_eq!(
            style.muted("p"),
            format!("\u{1b}[38;5;{}mp\u{1b}[39m", nearest_256(MUTED))
        );
        assert_eq!(style.done(), "*");
    }

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(k, _)| k == name)
                .map(|(_, v)| v.clone())
        }
    }

    #[test]
    fn the_terminal_and_the_environment_decide_the_look() {
        assert_eq!(decide(env(&[]), false, false, false), Style::plain());
        assert_eq!(
            decide(env(&[("TERM", "dumb")]), true, false, false),
            Style::plain()
        );
        assert_eq!(
            decide(env(&[("TERM", "xterm-256color")]), true, false, false),
            styled(Color::Ansi256, true)
        );
        assert_eq!(
            decide(env(&[("COLORTERM", "truecolor")]), true, false, false),
            styled(Color::True, true)
        );
        assert_eq!(
            decide(env(&[]), true, true, false),
            styled(Color::True, true)
        );
        assert_eq!(
            decide(env(&[("NO_COLOR", "1")]), true, false, false),
            styled(Color::None, true)
        );
        // An empty NO_COLOR does not count, as its convention says.
        assert_eq!(
            decide(
                env(&[("NO_COLOR", ""), ("WT_SESSION", "x")]),
                true,
                false,
                false
            ),
            styled(Color::True, true)
        );
        assert_eq!(
            decide(env(&[]), true, true, true),
            styled(Color::None, true)
        );
        assert_eq!(
            decide(env(&[("TERM", "linux")]), true, false, false),
            styled(Color::Ansi256, false)
        );
        assert_eq!(
            decide(env(&[("IGRIS_ASCII", "1")]), true, true, false),
            styled(Color::True, false)
        );
    }

    #[test]
    fn the_banner_draws_the_wordmark_in_half_blocks() {
        let banner = banner(&styled(Color::None, true), "0.2.0");
        let lines: Vec<&str> = banner.lines().collect();
        assert_eq!(lines.len(), 6, "{banner}");
        let art: Vec<String> = lines
            .iter()
            .map(|line| line.chars().take(24).collect())
            .collect();
        // The ember dots over each i, then the letters, then the descender.
        assert_eq!(art[0], "██              ██      ");
        assert_eq!(art[1], "▄▄  ▄▄▄▄▄ ▄▄ ▄▄ ▄▄  ▄▄▄▄");
        assert_eq!(art[5], "   ▄▄▄▄█▀               ");
        assert!(
            banner.contains("igris 0.2.0") && banner.contains(TAGLINE),
            "{banner}"
        );
    }

    #[test]
    #[ignore = "prints the banner for a person to look at"]
    fn show_banner() {
        print!("{}", banner(&styled(Color::None, true), "0.2.0"));
    }

    #[test]
    fn marks_appear_only_in_a_terminal() {
        let style = styled(Color::None, true);
        assert_eq!(style.mark(Mark::Done, false), "");
        assert_eq!(style.mark(Mark::Done, true), "◆ ");
        assert_eq!(style.mark(Mark::Fail, true), "✕ ");
        assert_eq!(Style::plain().mark(Mark::Wait, true), "o ");
        assert_eq!(task_mark("failed"), Mark::Fail);
        assert_eq!(task_mark("queued"), Mark::Wait);
        assert_eq!(task_mark("succeeded"), Mark::Done);
    }

    #[test]
    fn no_color_is_taken_out_before_the_command_runs() {
        let words = |list: &[&str]| list.iter().map(|w| (*w).to_owned()).collect::<Vec<_>>();
        assert_eq!(
            take_no_color(words(&["fleet", "--no-color", "--json"])),
            (words(&["fleet", "--json"]), true)
        );
        assert_eq!(
            take_no_color(words(&["secret", "run", "--", "tool", "--no-color"])),
            (words(&["secret", "run", "--", "tool", "--no-color"]), false)
        );
    }

    #[test]
    fn the_banner_colors_letters_and_embers_apart() {
        let banner = banner(&styled(Color::True, true), "0.2.0");
        assert!(banner.contains("38;2;239;227;207"), "letters: {banner}");
        assert!(
            banner.contains("38;2;240;166;64") || banner.contains("38;2;255;211;138"),
            "embers"
        );
        // An ember over a letter of another color: fore and background.
        assert!(banner.contains("48;2;240;166;64"), "{banner}");
        assert!(
            banner.lines().all(|line| line.contains("\u{1b}[0m")),
            "reset per line"
        );
    }

    #[test]
    fn without_symbols_the_banner_is_one_line() {
        assert_eq!(
            banner(&styled(Color::True, false), "0.2.0"),
            format!("igris 0.2.0 — {TAGLINE}\n")
        );
    }

    #[test]
    fn color_without_unicode_and_unicode_without_color_are_independent() {
        let style = styled(Color::None, true);
        assert_eq!(style.act("x"), "x");
        assert_eq!(style.done(), "◆");
        let _ = EMBER;
    }
}
