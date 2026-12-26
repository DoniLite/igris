//! Starting the daemon at logon, without elevation: a `HKCU` Run value on
//! Windows, a systemd user unit on Linux, a LaunchAgent on macOS. Set up
//! by `igris setup` like a harness, so Igris owns only its own entry.

use harness::setup::{Format, Registration, Setup, SetupFile};
use serde_json::json;
use std::path::Path;

/// The setup target name, also the state folder name.
pub(super) const TARGET: &str = "daemon";
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const UNIT: &str = "igris.service";
const AGENT: &str = "dev.igris.daemon.plist";

/// What starting the daemon at logon takes on `os` (`windows`, `linux`,
/// `macos`), for the executable `exe` serving `registry`. `home` holds the
/// user's configuration on Linux and macOS; `path`, when given, becomes
/// the service's `PATH` there (a Windows Run value inherits the user's).
pub(super) fn setup(os: &str, exe: &str, registry: &str, home: &Path, path: Option<&str>) -> Setup {
    let mut setup = Setup {
        harness: TARGET,
        gaps: Vec::new(),
        files: Vec::new(),
        registrations: Vec::new(),
        manual: Vec::new(),
        notes: vec![
            "the daemon starts at your next logon; run `igris daemon start` to start it now"
                .to_owned(),
        ],
    };
    match os {
        "windows" => {
            let windows = |path: &str| path.replace('/', "\\");
            // `daemon start` returns at once, leaving the daemon in the
            // background without a window.
            let command = format!(
                "\"{}\" daemon start --path \"{}\"",
                windows(exe),
                windows(registry)
            );
            let value = |rest: &[&str]| {
                let mut args: Vec<String> = rest.iter().map(|arg| (*arg).to_owned()).collect();
                args.splice(
                    1..1,
                    [RUN_KEY.to_owned(), "/v".to_owned(), "Igris".to_owned()],
                );
                args
            };
            setup.registrations.push(Registration {
                name: "logon".to_owned(),
                program: "reg",
                check: value(&["query"]),
                add: {
                    let mut add = value(&["add", "/t", "REG_SZ", "/d"]);
                    add.push(command.clone());
                    add.push("/f".to_owned());
                    add
                },
                remove: value(&["delete", "/f"]),
                value: json!(command),
                retired: false,
            });
        }
        "macos" => setup.files.push(SetupFile {
            path: home.join("Library").join("LaunchAgents").join(AGENT),
            format: Format::Whole(launch_agent(exe, registry, path)),
            lists: Vec::new(),
            keys: Vec::new(),
        }),
        _ => {
            setup.files.push(SetupFile {
                path: home.join(".config").join("systemd").join("user").join(UNIT),
                format: Format::Whole(systemd_unit(exe, registry, path)),
                lists: Vec::new(),
                keys: Vec::new(),
            });
            let systemctl = |verb: &str| {
                let mut args = vec!["--user".to_owned(), verb.to_owned()];
                if verb == "is-enabled" {
                    args.push("--quiet".to_owned());
                }
                args.push(UNIT.to_owned());
                args
            };
            setup.registrations.push(Registration {
                name: "systemd".to_owned(),
                program: "systemctl",
                check: systemctl("is-enabled"),
                add: systemctl("enable"),
                remove: systemctl("disable"),
                value: json!(UNIT),
                retired: false,
            });
        }
    }
    setup
}

/// The operating system this build runs on, as `setup` names it.
pub(super) fn current_os() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

/// The `PATH` a service gets: the setup's own, without relative entries
/// or duplicates, plus the user tool folders where official installers
/// put harness commands, when they exist. A service started by systemd or
/// launchd gets none of the login shell's `PATH`.
pub(super) fn service_path(current: &str, home: &Path, exists: impl Fn(&Path) -> bool) -> String {
    let mut entries: Vec<String> = Vec::new();
    for entry in current.split(':') {
        if entry.starts_with('/') && !entries.iter().any(|known| known == entry) {
            entries.push(entry.to_owned());
        }
    }
    for folder in [".local/bin", ".npm-global/bin", ".bun/bin", ".cargo/bin"] {
        // A Unix PATH, whichever system wrote the plan.
        let text = format!(
            "{}/{folder}",
            home.display()
                .to_string()
                .replace('\\', "/")
                .trim_end_matches('/')
        );
        if exists(Path::new(&text)) && !entries.contains(&text) {
            entries.push(text);
        }
    }
    entries.join(":")
}

fn systemd_unit(exe: &str, registry: &str, path: Option<&str>) -> String {
    // systemd reads `%` as a specifier and splits on unquoted spaces.
    let quote = |path: &str| format!("\"{}\"", path.replace('%', "%%").replace('"', "\\\""));
    let environment = path
        .map(|path| format!("Environment={}\n", quote(&format!("PATH={path}"))))
        .unwrap_or_default();
    format!(
        "# Written by `igris setup`; `igris setup --remove` takes it out.\n[Unit]\nDescription=Igris daemon\n\n[Service]\n{}ExecStart={} daemon run --path {}\nRestart=on-failure\n\n[Install]\nWantedBy=default.target\n",
        environment,
        quote(exe),
        quote(registry)
    )
}

fn launch_agent(exe: &str, registry: &str, path: Option<&str>) -> String {
    let xml = |text: &str| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
    };
    let arguments: String = [exe, "daemon", "run", "--path", registry]
        .iter()
        .map(|argument| format!("        <string>{}</string>\n", xml(argument)))
        .collect();
    let environment = path
        .map(|path| {
            format!(
                "    <key>EnvironmentVariables</key>\n    <dict>\n        <key>PATH</key>\n        <string>{}</string>\n    </dict>\n",
                xml(path)
            )
        })
        .unwrap_or_default();
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n<!-- Written by `igris setup`; `igris setup --remove` takes it out. -->\n<plist version=\"1.0\">\n<dict>\n    <key>Label</key>\n    <string>dev.igris.daemon</string>\n    <key>ProgramArguments</key>\n    <array>\n{arguments}    </array>\n{environment}    <key>RunAtLoad</key>\n    <true/>\n</dict>\n</plist>\n"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_registers_a_run_value_that_starts_the_daemon() {
        let setup = setup(
            "windows",
            "C:/Tools/igris.exe",
            "C:/Users/me/.igris/registry.toml",
            Path::new("C:/Users/me"),
            None,
        );
        assert!(setup.files.is_empty());
        let registration = &setup.registrations[0];
        assert_eq!(registration.program, "reg");
        assert_eq!(registration.check, ["query", RUN_KEY, "/v", "Igris"]);
        assert_eq!(
            registration.remove,
            ["delete", RUN_KEY, "/v", "Igris", "/f"]
        );
        let command =
            r#""C:\Tools\igris.exe" daemon start --path "C:\Users\me\.igris\registry.toml""#;
        assert_eq!(
            registration.add,
            [
                "add", RUN_KEY, "/v", "Igris", "/t", "REG_SZ", "/d", command, "/f"
            ]
        );
        assert_eq!(registration.value, json!(command));
    }

    #[test]
    fn linux_writes_a_user_unit_and_enables_it() {
        let setup = setup(
            "linux",
            "/home/me/.local/bin/igris",
            "/home/me/.config/igris/registry.toml",
            Path::new("/home/me"),
            None,
        );
        let file = &setup.files[0];
        assert_eq!(
            file.path,
            Path::new("/home/me/.config/systemd/user/igris.service")
        );
        let Format::Whole(unit) = &file.format else {
            panic!("a unit is owned whole");
        };
        assert!(unit.contains("ExecStart=\"/home/me/.local/bin/igris\" daemon run --path \"/home/me/.config/igris/registry.toml\"\n"), "{unit}");
        assert!(unit.contains("WantedBy=default.target"));
        let registration = &setup.registrations[0];
        assert_eq!(registration.add, ["--user", "enable", "igris.service"]);
        assert_eq!(
            registration.check,
            ["--user", "is-enabled", "--quiet", "igris.service"]
        );
    }

    #[test]
    fn macos_writes_a_launch_agent_that_runs_at_load() {
        let setup = setup(
            "macos",
            "/Users/me/bin/igris",
            "/Users/me/a&b/registry.toml",
            Path::new("/Users/me"),
            None,
        );
        assert!(setup.registrations.is_empty());
        let file = &setup.files[0];
        assert_eq!(
            file.path,
            Path::new("/Users/me/Library/LaunchAgents/dev.igris.daemon.plist")
        );
        let Format::Whole(plist) = &file.format else {
            panic!("an agent is owned whole");
        };
        assert!(plist.contains("<string>/Users/me/bin/igris</string>\n        <string>daemon</string>\n        <string>run</string>"), "{plist}");
        assert!(plist.contains("<string>/Users/me/a&amp;b/registry.toml</string>"));
        assert!(plist.contains("<key>RunAtLoad</key>\n    <true/>"));
    }

    #[test]
    fn systemd_specifiers_in_paths_are_escaped() {
        assert!(systemd_unit("/opt/100%/igris", "/r.toml", None).contains("\"/opt/100%%/igris\""));
    }

    #[test]
    fn the_linux_unit_gives_the_daemon_the_setup_path() {
        let setup = setup(
            "linux",
            "/home/me/.local/bin/igris",
            "/home/me/.config/igris/registry.toml",
            Path::new("/home/me"),
            Some("/home/me/.local/bin:/usr/bin:/opt/50%"),
        );
        let Format::Whole(unit) = &setup.files[0].format else {
            panic!("a unit is owned whole");
        };
        assert!(
            unit.contains(
                "[Service]\nEnvironment=\"PATH=/home/me/.local/bin:/usr/bin:/opt/50%%\"\nExecStart="
            ),
            "{unit}"
        );
    }

    #[test]
    fn the_launch_agent_gives_the_daemon_the_setup_path() {
        let setup = setup(
            "macos",
            "/Users/me/bin/igris",
            "/Users/me/registry.toml",
            Path::new("/Users/me"),
            Some("/Users/me/.local/bin:/usr/bin"),
        );
        let Format::Whole(plist) = &setup.files[0].format else {
            panic!("an agent is owned whole");
        };
        assert!(
            plist.contains("<key>EnvironmentVariables</key>\n    <dict>\n        <key>PATH</key>\n        <string>/Users/me/.local/bin:/usr/bin</string>\n    </dict>"),
            "{plist}"
        );
    }

    #[test]
    fn the_service_path_adds_user_tool_folders_and_drops_relative_entries() {
        let home = Path::new("/home/me");
        let exists = |path: &Path| {
            path == Path::new("/home/me/.local/bin") || path == Path::new("/home/me/.cargo/bin")
        };
        assert_eq!(
            service_path("/usr/bin:.::bin:/usr/local/bin:/usr/bin", home, exists),
            "/usr/bin:/usr/local/bin:/home/me/.local/bin:/home/me/.cargo/bin"
        );
        assert_eq!(
            service_path("/home/me/.local/bin:/usr/bin", home, exists),
            "/home/me/.local/bin:/usr/bin:/home/me/.cargo/bin"
        );
    }
}
