//! Claude Code adapter: translates Igris policies into Claude Code
//! permission rules and merges them into a project's local settings.
//!
//! Claude Code merges permission arrays across settings files and lets no
//! allow rule lift a deny, so Igris only ever adds deny and ask rules.

pub mod apply;
pub mod rules;
pub mod settings;
