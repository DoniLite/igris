//! Claude Code adapter: translates Igris policies into Claude Code
//! permission rules in a project's `.claude/settings.local.json`.
//!
//! Claude Code merges permission arrays across settings files and lets no
//! allow rule lift a deny, so Igris only ever adds deny and ask rules.

pub mod rules;

use igris_core::domain::policy::PolicyRules;
use igris_integration_shared::{Adapter, ManagedList, Output, Rendered};
use serde_json::Value;

pub const ADAPTER: Adapter = Adapter {
    name: "claude-code",
    config_file: |root| root.join(".claude").join("settings.local.json"),
    render,
};

fn render(policy: &PolicyRules) -> Result<Rendered, String> {
    let rules = rules::render(policy)?;
    Ok(Rendered {
        output: Output::JsonLists(vec![
            ManagedList {
                path: vec!["permissions", "deny"],
                entries: rules.deny.into_iter().map(Value::String).collect(),
            },
            ManagedList {
                path: vec!["permissions", "ask"],
                entries: rules.ask.into_iter().map(Value::String).collect(),
            },
        ]),
        gaps: Vec::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use igris_core::domain::policy::{CommandRules, PathRules, SCHEMA_VERSION};
    use std::path::Path;

    #[test]
    fn the_adapter_writes_project_local_settings() {
        assert_eq!(
            (ADAPTER.config_file)(Path::new("/p")),
            Path::new("/p").join(".claude").join("settings.local.json")
        );
    }

    #[test]
    fn the_adapter_fills_the_deny_and_ask_lists() {
        let rendered = (ADAPTER.render)(&PolicyRules {
            schema_version: SCHEMA_VERSION,
            paths: PathRules {
                deny: vec!["C:/x/**".into()],
            },
            commands: CommandRules {
                ask: vec!["git push*".into()],
                deny: Vec::new(),
            },
        })
        .expect("render");
        let Output::JsonLists(lists) = rendered.output else {
            panic!("Claude Code merges JSON lists");
        };
        assert_eq!(lists[0].path, vec!["permissions", "deny"]);
        assert_eq!(lists[0].entries.len(), 2);
        assert_eq!(lists[1].path, vec!["permissions", "ask"]);
        assert_eq!(lists[1].entries, vec![Value::from("Bash(git push*)")]);
    }
}
