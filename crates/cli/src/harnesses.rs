//! The harnesses this build supports: the CLI composes them, each crate
//! describes its own.

use harness::{Adapter, Harness};

pub(super) const ALL: [Harness; 4] = [
    claude::HARNESS,
    codex::HARNESS,
    opencode::HARNESS,
    hermes::HARNESS,
];

pub(super) fn find(name: &str) -> Option<&'static Harness> {
    ALL.iter().find(|harness| harness.name == name)
}

pub(super) fn names() -> Vec<&'static str> {
    ALL.iter().map(|harness| harness.name).collect()
}

/// Every policy adapter, in table order.
pub(super) fn adapters() -> Vec<Adapter> {
    ALL.iter().filter_map(|harness| harness.adapter).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
        move |name| {
            pairs
                .iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    fn dir(
        name: &str,
        home: Option<&Path>,
        env: &dyn Fn(&str) -> Option<String>,
    ) -> std::path::PathBuf {
        find(name)
            .expect("known harness")
            .config_dir(home, env)
            .expect("dir")
    }

    #[test]
    fn harness_directories_follow_their_own_variables() {
        let env = vars(&[("USERPROFILE", "C:/u"), ("CODEX_HOME", "D:/codex")]);
        assert_eq!(dir("claude-code", None, &env), Path::new("C:/u/.claude"));
        assert_eq!(dir("codex", None, &env), Path::new("D:/codex"));
        assert_eq!(
            dir("opencode", None, &env),
            Path::new("C:/u/.config/opencode")
        );
        let hermes = find("hermes").expect("hermes");
        assert_eq!(
            hermes.config_dir_on(false, None, &env).expect("dir"),
            Path::new("C:/u/.hermes")
        );
        // On Windows Hermes keeps its home in the local application data.
        assert_eq!(
            hermes.config_dir_on(true, None, &env).expect("dir"),
            Path::new("C:/u/AppData/Local/hermes")
        );
        let local = vars(&[("USERPROFILE", "C:/u"), ("LOCALAPPDATA", "E:/local")]);
        assert_eq!(
            hermes.config_dir_on(true, None, &local).expect("dir"),
            Path::new("E:/local/hermes")
        );
        assert_eq!(
            hermes
                .config_dir_on(true, Some(Path::new("T:/tmp")), &local)
                .expect("dir"),
            Path::new("T:/tmp/AppData/Local/hermes")
        );
        assert_eq!(
            find("codex")
                .expect("codex")
                .config_dir_on(true, None, &local)
                .expect("dir"),
            Path::new("C:/u/.codex")
        );
    }

    #[test]
    fn an_explicit_home_ignores_harness_variables() {
        let env = vars(&[("CODEX_HOME", "D:/codex")]);
        assert_eq!(
            dir("codex", Some(Path::new("T:/tmp")), &env),
            Path::new("T:/tmp/.codex")
        );
    }

    #[test]
    fn names_and_adapters_are_unique() {
        let mut names = names();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), ALL.len());
        assert_eq!(adapters().len(), 3);
    }
}
