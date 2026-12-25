//! Model profiles for launched tasks (spec 0023): a name the owner chooses,
//! mapped per harness to the model string that harness takes. Defined in
//! the workspace as `models/<id>.toml`; requests name a profile, never a
//! model string.

use serde::Serialize;
use std::collections::BTreeMap;

/// One profile, as its workspace file declares it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskModel {
    pub id: String,
    pub description: Option<String>,
    /// Harness id to the model string that harness takes.
    pub harnesses: BTreeMap<String, String>,
}

/// Why a model string cannot be passed to a harness, if it cannot: it must
/// be 1–200 characters, start with neither `-` nor whitespace, and hold no
/// control character, so a workspace file cannot inject a flag.
pub fn value_problem(value: &str) -> Option<&'static str> {
    if value.is_empty() || value.chars().count() > 200 {
        Some("a model string has 1 to 200 characters")
    } else if value.starts_with('-') || value.starts_with(char::is_whitespace) {
        Some("a model string starts with neither `-` nor a space, so it cannot become a flag")
    } else if value.chars().any(char::is_control) {
        Some("a model string holds no control character")
    } else {
        None
    }
}

/// Whether `id` can name a profile: a plain name that starts with a letter
/// or a digit, so it never reads as a flag.
pub fn is_profile_id(id: &str) -> bool {
    crate::domain::peer::is_plain_name(id) && id.starts_with(|c: char| c.is_ascii_alphanumeric())
}

/// Reads a `models/<id>.toml` file's fields into a profile.
pub fn parse(text: &str) -> Result<TaskModel, String> {
    let table: toml::Table = text
        .parse()
        .map_err(|error: toml::de::Error| format!("model: {}", error.message()))?;
    let id = table
        .get("id")
        .and_then(toml::Value::as_str)
        .unwrap_or_default()
        .to_owned();
    if !is_profile_id(&id) {
        return Err(format!(
            "model id `{id}`: start with a letter or a digit, then letters, digits, `-`, `_`, or `.`"
        ));
    }
    let Some(listed) = table.get("harnesses").and_then(toml::Value::as_table) else {
        return Err("a model file needs `[harnesses]`: harness = \"model string\"".to_owned());
    };
    if listed.is_empty() {
        return Err("a model file names at least one harness in `[harnesses]`".to_owned());
    }
    let mut harnesses = BTreeMap::new();
    for (harness, value) in listed {
        let Some(value) = value.as_str() else {
            return Err(format!("`{harness}` takes a model string"));
        };
        if let Some(problem) = value_problem(value) {
            return Err(format!("`{harness}`: {problem}"));
        }
        harnesses.insert(harness.clone(), value.to_owned());
    }
    Ok(TaskModel {
        id,
        description: table
            .get("description")
            .and_then(toml::Value::as_str)
            .map(str::to_owned),
        harnesses,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_model_string_can_never_become_a_flag() {
        for good in [
            "sonnet",
            "moonshotai/kimi-k2",
            "gpt-5.1 codex",
            &"m".repeat(200),
        ] {
            assert_eq!(value_problem(good), None, "{good}");
        }
        for bad in [
            "",
            "-x",
            "--dangerously-skip-permissions",
            " sonnet",
            "\tx",
            "a\nb",
            "a\u{7}b",
            &"m".repeat(201),
        ] {
            assert!(value_problem(bad).is_some(), "{bad:?}");
        }
    }

    #[test]
    fn a_profile_maps_harnesses_to_checked_model_strings() {
        let model = parse(
            "type = \"model\"\nschema = 1\nid = \"kimi\"\ndescription = \"Kimi K2\"\n[harnesses]\nopencode = \"moonshotai/kimi-k2\"\nhermes = \"kimi-k2\"\n",
        )
        .expect("profile");
        assert_eq!(model.id, "kimi");
        assert_eq!(model.description.as_deref(), Some("Kimi K2"));
        assert_eq!(model.harnesses["opencode"], "moonshotai/kimi-k2");
        for (text, expected) in [
            ("id = \"kimi\"\n", "harnesses"),
            ("id = \"kimi\"\n[harnesses]\n", "harnesses"),
            ("id = \"../k\"\n[harnesses]\ncodex = \"m\"\n", "id"),
            ("id = \"-k\"\n[harnesses]\ncodex = \"m\"\n", "id"),
            ("id = \"kimi\"\n[harnesses]\ncodex = \"-m\"\n", "codex"),
            ("id = \"kimi\"\n[harnesses]\ncodex = 3\n", "codex"),
        ] {
            let error = parse(text).expect_err(text);
            assert!(error.contains(expected), "{text}: {error}");
        }
    }
}
