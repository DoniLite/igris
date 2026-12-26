//! Skills in the open Agent Skills format: a folder holding a `SKILL.md`
//! whose front matter names the skill and says when to use it (spec 0018).
//! Igris reads only `name` and `description`; the file is never changed.

/// The file that makes a folder a skill.
pub const SKILL_FILE: &str = "SKILL.md";

/// Igris's own settings beside `SKILL.md`: scope and provenance.
pub const SKILL_SETTINGS: &str = "skill.toml";

/// Longest skill name (Agent Skills).
pub const MAX_NAME: usize = 64;

/// Longest description (Agent Skills).
pub const MAX_DESCRIPTION: usize = 1024;

/// What Igris reads of a `SKILL.md`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Header {
    pub name: String,
    pub description: String,
}

/// Whether `name` is a valid skill name: lowercase ASCII letters, digits,
/// and `-`, 1 to 64 characters, not starting or ending with `-`, and not a
/// name Windows reserves for a device (it becomes the skill's folder).
pub fn valid_name(name: &str) -> bool {
    const DEVICES: [&str; 4] = ["con", "prn", "aux", "nul"];
    let device = DEVICES.contains(&name)
        || ((name.starts_with("com") || name.starts_with("lpt"))
            && name.len() == 4
            && name.as_bytes()[3].is_ascii_digit());
    !name.is_empty()
        && name.len() <= MAX_NAME
        && !name.starts_with('-')
        && !name.ends_with('-')
        && !device
        && name
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
}

/// The `/` command a skill is offered as (spec 0025 R5), from `command`
/// in its `skill.toml`: its own name by default or with `true`, none with
/// `false`, or the name given.
pub fn command(settings: &toml::Table, name: &str) -> Result<Option<String>, String> {
    match settings.get("command") {
        None | Some(toml::Value::Boolean(true)) => Ok(Some(name.to_owned())),
        Some(toml::Value::Boolean(false)) => Ok(None),
        Some(toml::Value::String(renamed)) if valid_name(renamed) => Ok(Some(renamed.clone())),
        Some(_) => Err(format!(
            "{SKILL_SETTINGS}: `command` must be true, false, or a name of lowercase letters, digits, and -"
        )),
    }
}

/// Reads `name` and `description` from the front matter of a `SKILL.md`.
/// The front matter is YAML; only top-level keys are read, with plain,
/// quoted, and block (`|`, `>`) values. Other keys, lists, and maps are
/// skipped. An error carries the line when known.
pub fn header(text: &str) -> Result<Header, (Option<usize>, String)> {
    let lines: Vec<&str> = text
        .split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line))
        .collect();
    if lines.first().map(|line| line.trim_end()) != Some("---") {
        return Err((
            Some(1),
            "SKILL.md needs front matter between `---` lines with name and description".to_owned(),
        ));
    }
    let Some(end) = lines
        .iter()
        .skip(1)
        .position(|line| line.trim_end() == "---")
        .map(|index| index + 1)
    else {
        return Err((Some(1), "front matter is not closed by `---`".to_owned()));
    };
    let body = &lines[1..end];
    let mut name = None;
    let mut description = None;
    let mut index = 0;
    while index < body.len() {
        let line = body[index];
        let number = index + 2;
        index += 1;
        if line.trim().is_empty() || line.trim_start().starts_with('#') || indented(line) {
            continue;
        }
        let Some((key, rest)) = line.split_once(':') else {
            return Err((
                Some(number),
                format!("front matter line `{line}` is not `key: value`"),
            ));
        };
        // The lines that belong to this key: more indented, or blank.
        let start = index;
        while index < body.len() && (body[index].trim().is_empty() || indented(body[index])) {
            index += 1;
        }
        let continuation = &body[start..index];
        let key = key.trim();
        if key != "name" && key != "description" {
            continue;
        }
        let value = value(rest.trim(), continuation).map_err(|message| (Some(number), message))?;
        if key == "name" {
            name = Some(value);
        } else {
            description = Some(value);
        }
    }
    let name = name
        .filter(|name| !name.is_empty())
        .ok_or((None, "SKILL.md needs a `name`".to_owned()))?;
    let description = description
        .filter(|description| !description.is_empty())
        .ok_or((None, "SKILL.md needs a `description`".to_owned()))?;
    if description.chars().count() > MAX_DESCRIPTION {
        return Err((
            None,
            format!("the description is longer than {MAX_DESCRIPTION} characters"),
        ));
    }
    Ok(Header { name, description })
}

fn indented(line: &str) -> bool {
    line.starts_with(' ') || line.starts_with('\t')
}

/// The value of one key: `first` is what follows the colon, `more` the
/// indented lines after it.
fn value(first: &str, more: &[&str]) -> Result<String, String> {
    let indicator = first.split_whitespace().next().unwrap_or_default();
    if let Some(style) = indicator.chars().next().filter(|c| *c == '|' || *c == '>')
        && indicator[1..]
            .chars()
            .all(|c| matches!(c, '-' | '+' | '1'..='9'))
    {
        let lines = more.iter().map(|line| line.trim());
        let text = if style == '|' {
            lines.collect::<Vec<_>>().join("\n")
        } else {
            fold(lines)
        };
        return Ok(text.trim().to_owned());
    }
    if let Some(inner) = first.strip_prefix('"') {
        let mut out = String::new();
        let mut chars = inner.chars();
        loop {
            match chars.next() {
                None => return Err("a double-quoted value must end on its line".to_owned()),
                Some('"') => break,
                Some('\\') => match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => return Err("a double-quoted value must end on its line".to_owned()),
                },
                Some(c) => out.push(c),
            }
        }
        after_quote(chars.as_str())?;
        return Ok(out.trim().to_owned());
    }
    if let Some(inner) = first.strip_prefix('\'') {
        let mut out = String::new();
        let mut chars = inner.chars().peekable();
        loop {
            match chars.next() {
                None => return Err("a single-quoted value must end on its line".to_owned()),
                Some('\'') if chars.peek() == Some(&'\'') => {
                    chars.next();
                    out.push('\'');
                }
                Some('\'') => break,
                Some(c) => out.push(c),
            }
        }
        after_quote(&chars.collect::<String>())?;
        return Ok(out.trim().to_owned());
    }
    let lines = std::iter::once(first).chain(more.iter().map(|line| line.trim()));
    Ok(fold(lines).trim().to_owned())
}

/// What may follow a closing quote: nothing, or a `#` comment.
fn after_quote(rest: &str) -> Result<(), String> {
    let rest = rest.trim_start();
    if rest.is_empty() || rest.starts_with('#') {
        Ok(())
    } else {
        Err(format!("unexpected `{rest}` after a quoted value"))
    }
}

/// Joins lines with spaces; a blank line becomes a line break.
fn fold<'a>(lines: impl Iterator<Item = &'a str>) -> String {
    let mut out = String::new();
    for line in lines {
        if line.is_empty() {
            out.push('\n');
        } else {
            if !out.is_empty() && !out.ends_with('\n') {
                out.push(' ');
            }
            out.push_str(line);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_skill_is_a_command_by_its_name_unless_its_settings_say_otherwise() {
        let table = |text: &str| text.parse::<toml::Table>().expect("toml");
        assert_eq!(command(&table(""), "pdf"), Ok(Some("pdf".to_owned())));
        assert_eq!(
            command(&table("command = true"), "pdf"),
            Ok(Some("pdf".to_owned()))
        );
        assert_eq!(command(&table("command = false"), "pdf"), Ok(None));
        assert_eq!(
            command(&table("command = \"read-pdf\""), "pdf"),
            Ok(Some("read-pdf".to_owned()))
        );
        assert!(command(&table("command = \"Read PDF\""), "pdf").is_err());
        assert!(command(&table("command = 3"), "pdf").is_err());
    }

    use super::*;

    #[test]
    fn reads_plain_and_quoted_values() {
        let h = header("---\nname: pdf\ndescription: \"Fill \\\"PDF\\\" forms: fast\"\n---\nBody")
            .unwrap();
        assert_eq!(
            (h.name.as_str(), h.description.as_str()),
            ("pdf", "Fill \"PDF\" forms: fast")
        );
        let h = header("---\nname: 'it''s'\ndescription: 'a: b'\n---\n").unwrap();
        assert_eq!((h.name.as_str(), h.description.as_str()), ("it's", "a: b"));
    }

    #[test]
    fn reads_block_scalars_and_skips_nested_keys() {
        let text = "---\nname: codeql\ndescription: >-\n  Scans a codebase\n  for bugs.\nallowed-tools:\n  - Read\n  - Bash\nmetadata:\n  author: someone\n---\n# CodeQL\n";
        let h = header(text).unwrap();
        assert_eq!(h.name, "codeql");
        assert_eq!(h.description, "Scans a codebase for bugs.");
        let literal =
            header("---\nname: x\ndescription: |\n  line one\n  line two\n---\n").unwrap();
        assert_eq!(literal.description, "line one\nline two");
        let plain =
            header("---\nname: x\ndescription: starts here\n  and continues\n---\n").unwrap();
        assert_eq!(plain.description, "starts here and continues");
    }

    #[test]
    fn a_comment_may_follow_a_quoted_value() {
        let h = header("---\nname: \"pdf\" # the id\ndescription: 'Fills forms' # short\n---\n")
            .unwrap();
        assert_eq!(
            (h.name.as_str(), h.description.as_str()),
            ("pdf", "Fills forms")
        );
    }

    #[test]
    fn reads_crlf_front_matter() {
        let h = header("---\r\nname: pdf\r\ndescription: >\r\n  Fill forms\r\n---\r\n").unwrap();
        assert_eq!(
            (h.name.as_str(), h.description.as_str()),
            ("pdf", "Fill forms")
        );
    }

    #[test]
    fn reports_missing_or_unclosed_front_matter_and_fields() {
        assert!(
            header("# no front matter")
                .unwrap_err()
                .1
                .contains("front matter")
        );
        assert!(
            header("---\nname: x\n")
                .unwrap_err()
                .1
                .contains("not closed")
        );
        assert!(
            header("---\nname: x\n---\n")
                .unwrap_err()
                .1
                .contains("description")
        );
        assert!(
            header("---\ndescription: d\n---\n")
                .unwrap_err()
                .1
                .contains("name")
        );
        let long = format!(
            "---\nname: x\ndescription: {}\n---\n",
            "a".repeat(MAX_DESCRIPTION + 1)
        );
        assert!(header(&long).unwrap_err().1.contains("1024"));
    }

    #[test]
    fn names_are_lowercase_digits_and_dashes_up_to_64() {
        assert!(valid_name("web-quality-2"));
        let long = "a".repeat(MAX_NAME + 1);
        for bad in [
            "",
            "Web",
            "a_b",
            "a b",
            "a/b",
            ".x",
            long.as_str(),
            "-x",
            "--apply",
            "x-",
            "con",
            "nul",
            "com1",
            "lpt9",
            "aux",
            "prn",
        ] {
            assert!(!valid_name(bad), "{bad}");
        }
    }
}
