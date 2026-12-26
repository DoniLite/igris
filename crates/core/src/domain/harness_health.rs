//! Why a harness run failed, from what it printed (spec 0026 F2): never
//! from its credentials. Igris keeps the last class per harness, and per
//! model profile, so the fleet can say a harness cannot run before a task
//! fails on it.

use serde::{Deserialize, Serialize};

/// The class of a failed run.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Failure {
    /// The login is missing or expired.
    Auth,
    /// The account refuses the model.
    Model,
    /// The account's quota or rate limit is reached.
    Quota,
    /// The harness crashed before it could start.
    Install,
    /// Anything else, such as the task's own work failing.
    Other,
}

impl Failure {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auth => "auth",
            Self::Model => "model",
            Self::Quota => "quota",
            Self::Install => "install",
            Self::Other => "other",
        }
    }

    /// Whether `--node auto` avoids the harness, or the profile, until a
    /// later run succeeds.
    pub fn blocks(self) -> bool {
        matches!(self, Self::Auth | Self::Model | Self::Install)
    }

    /// In words, for the fleet and doctor.
    pub fn describe(self) -> &'static str {
        match self {
            Self::Auth => "login missing or expired",
            Self::Model => "model refused by the account",
            Self::Quota => "quota or rate limit reached",
            Self::Install => "the harness does not start",
            Self::Other => "the run failed",
        }
    }
}

// Patterns are matched lowercased. Sources: messages seen on the owner's
// machines on 2026-12-25 (Claude Code 2.1.346 "Failed to authenticate: this
// login reached its time limit ... Run `claude auth login`"; Codex 0.139
// "model_not_found ... model_not_in_accessible_catalog"; Hermes 0.21
// "No access token found for Nous Portal login" and "ModuleNotFoundError:
// No module named 'yaml'"), and the HTTP status texts providers return.
const AUTH: &[&str] = &[
    "failed to authenticate",
    "authentication_failed",
    "not logged in",
    "login expired",
    "please log in",
    "please login",
    "auth login",
    "no access token",
    "re-authenticate",
    "invalid api key",
    "401 unauthorized",
    "\"status\":401",
];
const MODEL: &[&str] = &[
    "model_not_found",
    "model_not_in_accessible_catalog",
    "model is not supported",
    "is not supported when using",
    "unknown model",
    "model not found",
    "invalid model",
];
const QUOTA: &[&str] = &[
    "insufficient_quota",
    "usage limit",
    "rate limit",
    "rate_limit",
    "quota exceeded",
    "429 too many requests",
    "\"status\":429",
];
const INSTALL: &[&str] = &[
    "command not found",
    "modulenotfounderror",
    "no module named",
    "cannot find module",
    "error while loading shared libraries",
    "exec format error",
];

/// The class of a failed run of `harness`, from its exit code and what it
/// printed (its result, error, and last log lines).
pub fn classify(exit_code: Option<i32>, texts: &[&str]) -> Failure {
    let text = texts.join("\n").to_lowercase();
    let any = |patterns: &[&str]| patterns.iter().any(|pattern| text.contains(pattern));
    if any(AUTH) {
        Failure::Auth
    } else if any(MODEL) {
        Failure::Model
    } else if any(QUOTA) {
        Failure::Quota
    } else if exit_code == Some(127) || any(INSTALL) {
        Failure::Install
    } else {
        Failure::Other
    }
}

/// The line that shows the failure: the first one matching its class, cut
/// to 200 characters; else the first non-empty line.
pub fn summary(failure: Failure, texts: &[&str]) -> String {
    let patterns: &[&str] = match failure {
        Failure::Auth => AUTH,
        Failure::Model => MODEL,
        Failure::Quota => QUOTA,
        Failure::Install => INSTALL,
        Failure::Other => &[],
    };
    let lines = texts.iter().flat_map(|text| text.lines()).map(str::trim);
    let chosen = lines
        .clone()
        .find(|line| {
            let lower = line.to_lowercase();
            patterns.iter().any(|pattern| lower.contains(pattern))
        })
        .or_else(|| lines.clone().find(|line| !line.is_empty()))
        .unwrap_or_default();
    chosen.chars().take(200).collect()
}

/// What the person can do, run on the node where it failed.
pub fn hint(harness: &str, failure: Failure, model: Option<&str>) -> String {
    match failure {
        Failure::Auth => match harness {
            "claude-code" => "sign in again: `claude auth login`".to_owned(),
            "codex" => "sign in again: `codex login`".to_owned(),
            "hermes" => "sign in again: `hermes model`".to_owned(),
            "opencode" => "sign in again: `opencode auth login`".to_owned(),
            other => format!("sign in to {other} again"),
        },
        Failure::Model => match model {
            Some(model) => format!(
                "the account refuses the model of profile `{model}`: change that profile, or run without --model"
            ),
            None => format!(
                "the account refuses {harness}'s default model: update {harness} or set its model"
            ),
        },
        Failure::Quota => "wait for the quota to reset, or use another node".to_owned(),
        Failure::Install => format!("{harness} does not start: update or reinstall it"),
        Failure::Other => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_messages_seen_on_the_owner_machines_are_classified() {
        let claude = "Failed to authenticate: this login reached its time limit and cannot be renewed. Run `claude auth login` to sign in again";
        assert_eq!(classify(Some(1), &[claude]), Failure::Auth);
        let codex = r#"{"type":"error","message":"{\"type\":\"error\",\"status\":400,\"error\":{\"message\":\"The 'gpt-6-luna' model is not supported when using Codex with a ChatGPT account.\",\"code\":\"model_not_found\"}}"}"#;
        assert_eq!(classify(Some(1), &["", codex]), Failure::Model);
        let hermes =
            "No access token found for Nous Portal login. Run `hermes model` to re-authenticate.";
        assert_eq!(classify(Some(1), &[hermes]), Failure::Auth);
        let broken =
            "Traceback (most recent call last):\nModuleNotFoundError: No module named 'yaml'";
        assert_eq!(classify(Some(1), &[broken]), Failure::Install);
        assert_eq!(classify(Some(127), &["sh: 1: x"]), Failure::Install);
        assert_eq!(
            classify(Some(1), &["Error: 429 Too Many Requests"]),
            Failure::Quota
        );
        assert_eq!(classify(Some(1), &["tests failed"]), Failure::Other);
    }

    #[test]
    fn the_summary_is_the_line_that_shows_the_failure() {
        let texts = ["", "starting\nError: model_not_found for gpt-x\nbye"];
        assert_eq!(
            summary(Failure::Model, &texts),
            "Error: model_not_found for gpt-x"
        );
        assert_eq!(summary(Failure::Other, &["\n  first  \nsecond"]), "first");
        assert_eq!(summary(Failure::Other, &[&"x".repeat(300)]).len(), 200);
    }

    #[test]
    fn only_lasting_failures_block_a_node() {
        assert!(Failure::Auth.blocks() && Failure::Model.blocks() && Failure::Install.blocks());
        assert!(!Failure::Quota.blocks() && !Failure::Other.blocks());
        assert_eq!(
            hint("claude-code", Failure::Auth, None),
            "sign in again: `claude auth login`"
        );
        assert!(hint("codex", Failure::Model, Some("quick")).contains("profile `quick`"));
    }
}
