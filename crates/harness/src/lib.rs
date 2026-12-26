//! Shared machinery for harness configuration adapters.
//!
//! An adapter renders a context policy into entries of JSON lists in one
//! harness configuration file. Igris records the entries it added and later
//! replaces only those, so entries a person wrote are never changed.

pub mod apply;
pub mod commands;
pub mod doctor;
pub mod mcp;
pub mod merge;
pub mod setup;
pub mod skills;

use igris::domain::policy::PolicyRules;
use igris::domain::task::Executor;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// What Igris knows about one harness: where its user configuration lives,
/// what `igris setup` adds there, and how context policies reach it.
#[derive(Clone, Copy)]
pub struct Harness {
    /// Harness id, as `--harness` names it.
    pub name: &'static str,
    /// Other names `--harness` accepts for it.
    pub aliases: &'static [&'static str],
    /// The variable that moves the configuration directory, if any.
    pub config_var: Option<&'static str>,
    /// The configuration directory, as folders under the home directory.
    pub config_home: &'static [&'static str],
    /// On Windows, the folder under the local application data that holds
    /// the configuration instead, for harnesses that keep it there.
    pub windows_local_data: Option<&'static str>,
    pub setup: fn(exe: &str, config_dir: &Path) -> setup::Setup,
    /// How policies are rendered into project configuration, when the
    /// harness has such a file.
    pub adapter: Option<Adapter>,
    /// How Igris launches the harness for a task, without a person at the
    /// keyboard.
    pub executor: Option<fn() -> Executor>,
    /// Where the harness reads skills, when it reads any.
    pub skills: Option<SkillFolders>,
    /// How the harness keeps MCP servers, for the workspace's servers.
    pub mcp: Option<mcp::McpFormat>,
    /// Where Igris writes a `/` command per skill, for a harness that does
    /// not offer skills as commands itself (spec 0025 R5).
    pub skill_commands: Option<SkillCommands>,
}

/// A harness's own commands folder, for commands that load a skill.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillCommands {
    /// Under the user configuration directory, with `/`.
    pub folder: &'static str,
    /// The harness's built-in commands, which a skill never shadows.
    pub builtin: &'static [&'static str],
}

/// The folders a harness reads skills from, with `/`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillFolders {
    /// Under the user configuration directory.
    pub user: &'static str,
    /// An older user folder, used when it exists and `user` does not.
    pub legacy_user: Option<&'static str>,
    /// Under a project checkout, when the harness reads one.
    pub project: Option<&'static str>,
}

impl Harness {
    /// The user skills folder under `config_dir`, if the harness reads one.
    pub fn user_skills_dir(&self, config_dir: &Path) -> Option<PathBuf> {
        let folders = self.skills?;
        let main = config_dir.join(folders.user);
        if let Some(legacy) = folders.legacy_user.map(|folder| config_dir.join(folder))
            && legacy.is_dir()
            && !main.is_dir()
        {
            return Some(legacy);
        }
        Some(main)
    }

    /// The user configuration directory: the harness's own variable, else
    /// its folder under the home directory. An explicit `home` ignores the
    /// variable, for disposable setups.
    pub fn config_dir(
        &self,
        home: Option<&Path>,
        var: &dyn Fn(&str) -> Option<String>,
    ) -> Result<PathBuf, String> {
        self.config_dir_on(cfg!(windows), home, var)
    }

    /// [`Harness::config_dir`] for Windows or another system.
    pub fn config_dir_on(
        &self,
        windows: bool,
        home: Option<&Path>,
        var: &dyn Fn(&str) -> Option<String>,
    ) -> Result<PathBuf, String> {
        if home.is_none()
            && let Some(dir) = self.config_var.and_then(var).filter(|dir| !dir.is_empty())
        {
            return Ok(PathBuf::from(dir));
        }
        if windows
            && let Some(folder) = self.windows_local_data
            && home.is_none()
            && let Some(local) = var("LOCALAPPDATA").filter(|dir| !dir.trim().is_empty())
        {
            return Ok(PathBuf::from(local).join(folder));
        }
        let home = match home {
            Some(home) => home.to_path_buf(),
            None => var("USERPROFILE")
                .or_else(|| var("HOME"))
                .map(PathBuf::from)
                .ok_or("cannot find the home directory; pass --home DIR")?,
        };
        if windows && let Some(folder) = self.windows_local_data {
            return Ok(home.join("AppData").join("Local").join(folder));
        }
        Ok(self
            .config_home
            .iter()
            .fold(home, |dir, part| dir.join(part)))
    }
}

/// One harness configuration adapter.
#[derive(Debug, Clone, Copy)]
pub struct Adapter {
    /// Harness id, also the name of its Igris state directory.
    pub name: &'static str,
    /// The project-local configuration file Igris writes into.
    pub config_file: fn(project_root: &Path) -> PathBuf,
    pub render: fn(rules: &PolicyRules) -> Result<Rendered, String>,
}

/// What one policy produces for a harness.
#[derive(Debug, PartialEq)]
pub struct Rendered {
    pub output: Output,
    /// Policy rules the harness cannot enforce, reported to the user.
    pub gaps: Vec<String>,
}

/// How Igris writes into the harness configuration file.
#[derive(Debug, PartialEq)]
pub enum Output {
    /// Igris-owned entries merged into JSON lists of a shared file.
    JsonLists(Vec<ManagedList>),
    /// A file Igris owns entirely. Its first line must contain
    /// [`OWNED_FILE_MARKER`]; `None` removes the file.
    OwnedFile(Option<String>),
}

/// Marks a file Igris owns entirely. Igris never replaces a file without it.
pub const OWNED_FILE_MARKER: &str = "Generated by Igris";

/// Entries Igris wants in the JSON list at `path` (object keys from the
/// document root, for example `["permissions", "deny"]`).
#[derive(Debug, Clone, PartialEq)]
pub struct ManagedList {
    pub path: Vec<&'static str>,
    pub entries: Vec<Value>,
}

/// A value Igris wants at `path` (object keys from the document root), for
/// example its own entry in a map of MCP servers. Igris sets the key only
/// when it is absent or holds the value Igris wrote before.
#[derive(Debug, Clone, PartialEq)]
pub struct ManagedKey {
    pub path: Vec<String>,
    pub value: Value,
}

/// A key path from its parts.
pub fn key_path(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|part| (*part).to_owned()).collect()
}

/// A command line for harnesses that run hook commands through a shell or
/// split them like one: the executable is quoted when it holds a space.
pub fn command_line(exe: &str, args: &[&str]) -> String {
    let exe = if exe.contains(' ') {
        format!("\"{exe}\"")
    } else {
        exe.to_owned()
    };
    std::iter::once(exe)
        .chain(args.iter().map(|arg| (*arg).to_owned()))
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn harness(skills: Option<SkillFolders>) -> Harness {
        Harness {
            name: "test",
            aliases: &[],
            config_var: None,
            config_home: &[".test"],
            windows_local_data: None,
            setup: |_, _| setup::Setup {
                harness: "test",
                files: Vec::new(),
                registrations: Vec::new(),
                manual: Vec::new(),
                gaps: Vec::new(),
                notes: Vec::new(),
            },
            adapter: None,
            executor: None,
            skill_commands: None,
            skills,
            mcp: None,
        }
    }

    #[test]
    fn the_user_skills_folder_falls_back_to_a_legacy_one_only_when_alone() {
        let dir = std::env::temp_dir().join(format!("igris-skill-dirs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let folders = harness(Some(SkillFolders {
            user: "config/skills",
            legacy_user: Some("antigravity/skills"),
            project: Some(".agents/skills"),
        }));
        assert_eq!(
            folders.user_skills_dir(&dir),
            Some(dir.join("config/skills"))
        );
        std::fs::create_dir_all(dir.join("antigravity/skills")).expect("legacy");
        assert_eq!(
            folders.user_skills_dir(&dir),
            Some(dir.join("antigravity/skills"))
        );
        std::fs::create_dir_all(dir.join("config/skills")).expect("main");
        assert_eq!(
            folders.user_skills_dir(&dir),
            Some(dir.join("config/skills"))
        );
        assert_eq!(harness(None).user_skills_dir(&dir), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn command_lines_quote_an_executable_with_spaces() {
        assert_eq!(
            super::command_line("C:/bin/igris.exe", &["mcp", "serve"]),
            "C:/bin/igris.exe mcp serve"
        );
        assert_eq!(
            super::command_line("C:/Program Files/igris.exe", &["x"]),
            "\"C:/Program Files/igris.exe\" x"
        );
    }
}
