//! `igris notices [mute ID]` (spec 0025 R4): the notices a harness shows
//! at session start, and hiding one until it changes.

use igris::application::notices;

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let places = super::locations(args)?;
    let cwd = std::env::current_dir()
        .map_err(|error| format!("cannot read the current folder: {error}"))?;
    let outside = super::context::locate_place(&places.registry, &cwd)?.is_none();
    let found = super::hook::current_notices(&places.registry, &places.state, &cwd, outside);
    match args.first().map(String::as_str) {
        Some("mute") => {
            let id = args
                .get(1)
                .filter(|id| !id.starts_with("--"))
                .ok_or_else(|| {
                    "igris notices mute takes the ID `igris notices` shows".to_owned()
                })?;
            notices::mute(&places.state, &found, id)?;
            println!("muted {id} until it changes");
            Ok(())
        }
        Some(other) if !other.starts_with("--") => Err(format!(
            "unknown notices command `{other}`; use `igris notices` or `igris notices mute ID`"
        )),
        _ => {
            for line in lines(&notices::listed(&places.state, &found)) {
                println!("{line}");
            }
            Ok(())
        }
    }
}

/// One line per notice: its id, its text, and whether it is muted.
fn lines(listed: &[(notices::Notice, bool)]) -> Vec<String> {
    if listed.is_empty() {
        return vec!["no notices".to_owned()];
    }
    listed
        .iter()
        .map(|(notice, muted)| {
            format!(
                "{}{}: {}",
                notice.id,
                if *muted { " (muted)" } else { "" },
                notice.text
            )
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_notice_shows_its_id_and_whether_it_is_muted() {
        assert_eq!(lines(&[]), ["no notices"]);
        let listed = [
            (notices::Notice::new("a", "do this"), false),
            (notices::Notice::new("b", "do that"), true),
        ];
        assert_eq!(lines(&listed), ["a: do this", "b (muted): do that"]);
    }
}
