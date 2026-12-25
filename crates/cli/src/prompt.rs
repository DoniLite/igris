//! Questions to the person at the terminal (spec 0021 U2): selectors,
//! confirmations, and text, drawn with `inquire` in the Braise look.
//! Callers keep their own check that a person is there.

use inquire::InquireError;

/// The error a person gets by pressing Escape or Ctrl+C: the command
/// stops with exit status 130 and writes nothing.
pub(crate) const CANCELLED: &str = "cancelled; nothing was written";

/// Whether a person can answer: standard input and output are terminals.
pub(crate) fn interactive() -> bool {
    use std::io::IsTerminal;
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
}

/// The answer to a yes-or-no question.
pub(crate) fn confirm(question: &str, default: bool) -> Result<bool, String> {
    look();
    inquire::Confirm::new(question)
        .with_default(default)
        .prompt()
        .map_err(failed)
}

/// One of `options`, chosen with the arrows (type to filter).
pub(crate) fn select(question: &str, options: Vec<String>) -> Result<String, String> {
    if options.is_empty() {
        return Err(format!("{question}: nothing to choose from"));
    }
    look();
    inquire::Select::new(question, options)
        .prompt()
        .map_err(failed)
}

/// A line of text; `default` is taken when the person just presses Enter.
pub(crate) fn text(question: &str, default: Option<&str>) -> Result<String, String> {
    look();
    let prompt = inquire::Text::new(question);
    let prompt = match default {
        Some(value) => prompt.with_default(value),
        None => prompt,
    };
    prompt
        .prompt()
        .map(|answer| answer.trim().to_owned())
        .map_err(failed)
}

/// What a failed question becomes for the caller.
fn failed(error: InquireError) -> String {
    match error {
        InquireError::OperationCanceled | InquireError::OperationInterrupted => {
            CANCELLED.to_owned()
        }
        InquireError::NotTTY => "this question needs a terminal".to_owned(),
        other => other.to_string(),
    }
}

/// The Braise look for the questions: amber prompt and cursor, muted help.
fn look() {
    use inquire::ui::{Color, RenderConfig, Styled};
    let style = crate::style::current();
    let mut config = RenderConfig::default_colored();
    if style.color == crate::style::Color::None {
        config = RenderConfig::empty();
    } else {
        let amber = Color::rgb(0xF0, 0xA6, 0x40);
        config = config
            .with_prompt_prefix(Styled::new("?").with_fg(amber))
            .with_answered_prompt_prefix(Styled::new(style.done()).with_fg(amber))
            .with_highlighted_option_prefix(
                Styled::new(if style.unicode { "›" } else { ">" }).with_fg(amber),
            );
    }
    inquire::set_global_render_config(config);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escape_and_interrupt_cancel_and_other_errors_say_why() {
        assert_eq!(failed(InquireError::OperationCanceled), CANCELLED);
        assert_eq!(failed(InquireError::OperationInterrupted), CANCELLED);
        assert_eq!(
            failed(InquireError::NotTTY),
            "this question needs a terminal"
        );
    }

    #[test]
    fn nothing_to_choose_from_is_an_error_before_any_drawing() {
        let error = select("Which project", Vec::new()).expect_err("empty");
        assert!(error.contains("nothing to choose from"), "{error}");
    }
}
