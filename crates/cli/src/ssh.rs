//! `igris ssh ID [-- COMMAND]` (spec 0028 A3): the system's `ssh` to a
//! server of the workspace, with its pinned host key and the key Igris
//! keeps. Igris implements no SSH: everything else is the person's `ssh`.

use igris::adapters::keystore;
use igris::application::{policy, registry, servers};
use igris::domain::policy::{Action, Decision};
use std::path::{Path, PathBuf};

use super::{option_value, parse_path};

const USAGE: &str = "usage: igris ssh ID [--project ID | --context ID] [-- COMMAND ARGS...]";

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let split = args.iter().position(|arg| arg == "--");
    let (args, command) = match split {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &args[args.len()..]),
    };
    let id = positional(args).ok_or(USAGE)?;
    let registry_path = parse_path(args)?;
    let root = super::space::root(&registry_path, args)?;
    let locations = super::locations(args)?;
    super::secret::check_state(&locations.state, &registry_path)?;
    let place = super::secret::project_here(&registry_path, args)?;
    denied(&locations.policies, place.as_ref(), &id)?;
    let os = keystore::Os::for_registry(&registry_path);
    let access = servers::access(&root, &locations.state, &os, place.as_ref(), &id)?;
    let mut untrusted = vec![root.clone()];
    if let Some(registry) = registry::load_if_exists(&registry_path)? {
        untrusted.extend(
            registry
                .projects
                .iter()
                .map(|project| PathBuf::from(&project.path)),
        );
    }
    let program = igris::adapters::program::find_trusted("ssh", &untrusted).ok_or(
        "igris ssh uses the system's ssh, which is not on PATH (outside the workspace and your projects)",
    )?;
    let run = Run::prepare(&locations.state, &access, &untrusted)?;
    let ssh_args = arguments(&access, &run.files(), command);
    let hidden = [(access.server.key.clone(), access.key.clone())];
    let code = super::secret::launch(
        &program.display().to_string(),
        &ssh_args,
        &[],
        &hidden,
        !command.is_empty(),
    );
    drop(run);
    let code = code?;
    if code != 0 {
        std::process::exit(code);
    }
    Ok(())
}

/// Refuses a server the place's context policy denies. Asking is the
/// harness hook's: a person who answered yes there is not asked again.
fn denied(
    policies: &Path,
    place: Option<&igris::domain::registry::Project>,
    id: &str,
) -> Result<(), String> {
    let Some(place) = place else {
        return Ok(());
    };
    match policy::load(policies, &place.organization)? {
        Some(rules) => match rules.evaluate(Action::Command(&format!("igris ssh {id}"))) {
            Decision::Deny(reason) => Err(reason),
            _ => Ok(()),
        },
        None => Ok(()),
    }
}

/// The files `ssh` reads for one run.
struct Files {
    known_hosts: PathBuf,
    identity: PathBuf,
    agent: Option<PathBuf>,
}

/// The arguments for the system's `ssh`: the pinned host key only, the
/// server's user and port, and Igris's key only.
fn arguments(access: &servers::Access, files: &Files, command: &[String]) -> Vec<String> {
    let server = &access.server;
    let option = |name: &str, value: String| ["-o".to_owned(), format!("{name}={value}")];
    let mut args = Vec::new();
    args.extend(option("StrictHostKeyChecking", "yes".to_owned()));
    args.extend(option("UserKnownHostsFile", quoted(&files.known_hosts)));
    args.extend(option("GlobalKnownHostsFile", "none".to_owned()));
    args.extend(option("HostKeyAlias", alias(&server.id)));
    args.extend(option("UpdateHostKeys", "no".to_owned()));
    args.extend(option("IdentitiesOnly", "yes".to_owned()));
    args.extend(option("IdentityFile", quoted(&files.identity)));
    args.extend(option(
        "IdentityAgent",
        files
            .agent
            .as_deref()
            .map(quoted)
            .unwrap_or_else(|| "none".to_owned()),
    ));
    args.extend(option("PasswordAuthentication", "no".to_owned()));
    args.extend(option("KbdInteractiveAuthentication", "no".to_owned()));
    args.extend([
        "-p".to_owned(),
        server.port.to_string(),
        "-l".to_owned(),
        server.user.clone(),
        "--".to_owned(),
        server.host.clone(),
    ]);
    args.extend(command.iter().cloned());
    args
}

/// The name the pinned host key is known by in the generated file.
fn alias(id: &str) -> String {
    format!("igris.{id}")
}

/// A path as an `ssh -o` value: forward slashes, `%` kept from token
/// expansion, quoted for spaces.
fn quoted(path: &Path) -> String {
    let text = path
        .display()
        .to_string()
        .replace('\\', "/")
        .replace('%', "%%");
    format!("\"{text}\"")
}

/// One run's private folder in Igris's state, removed at the end, with the
/// agent that holds the key on Unix.
struct Run {
    dir: PathBuf,
    identity: PathBuf,
    #[cfg(unix)]
    agent: Agent,
}

impl Run {
    fn prepare(
        state: &Path,
        access: &servers::Access,
        untrusted: &[PathBuf],
    ) -> Result<Self, String> {
        let parent = state.join("ssh");
        std::fs::create_dir_all(&parent)
            .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.subsec_nanos())
            .unwrap_or(0);
        let dir = parent.join(format!("run-{}-{nanos}", std::process::id()));
        create_private_dir(&dir)?;
        let mut partial = Partial(Some(dir.clone()));
        write_private(
            &dir.join("known_hosts"),
            &format!("{} {}\n", alias(&access.server.id), access.host_key),
        )?;
        let public = igris::domain::ssh::public_key(&access.key)?;
        let mut key = access.key.clone();
        if !key.ends_with('\n') {
            key.push('\n');
        }
        #[cfg(unix)]
        let (identity, agent) = {
            let identity = dir.join("id.pub");
            write_private(&identity, &format!("{}\n", public.line))?;
            (identity, Agent::start(&key, untrusted)?)
        };
        #[cfg(not(unix))]
        let identity = {
            // The Windows agent is a shared service: the key goes in a file
            // of this run's folder instead, deleted at the end.
            let _ = (untrusted, public);
            let identity = dir.join("id");
            write_private(&identity, &key)?;
            identity
        };
        partial.0 = None;
        Ok(Run {
            dir,
            identity,
            #[cfg(unix)]
            agent,
        })
    }

    fn files(&self) -> Files {
        Files {
            known_hosts: self.dir.join("known_hosts"),
            identity: self.identity.clone(),
            #[cfg(unix)]
            agent: Some(self.agent.socket.clone()),
            #[cfg(not(unix))]
            agent: None,
        }
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        #[cfg(unix)]
        self.agent.stop();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// Removes a run folder left half made by an error; `None` once the run
/// owns it.
struct Partial(Option<PathBuf>);

impl Drop for Partial {
    fn drop(&mut self) {
        if let Some(dir) = &self.0 {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}

fn create_private_dir(dir: &Path) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("cannot create {}: {error}", dir.display());
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt;
        std::fs::DirBuilder::new()
            .mode(0o700)
            .create(dir)
            .map_err(failed)
    }
    #[cfg(not(unix))]
    {
        std::fs::create_dir(dir).map_err(failed)
    }
}

fn write_private(path: &Path, text: &str) -> Result<(), String> {
    use std::io::Write;
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(path)
        .map_err(|error| format!("cannot write {}: {error}", path.display()))?;
    file.write_all(text.as_bytes())
        .map_err(|error| format!("cannot write {}: {error}", path.display()))
}

/// A private `ssh-agent` for one run, holding only the server's key.
#[cfg(unix)]
struct Agent {
    child: std::process::Child,
    socket: PathBuf,
    /// A private folder under `/tmp` holding only the socket: a socket
    /// path is limited to about 104 bytes, which the state folder can
    /// pass on macOS.
    dir: PathBuf,
}

#[cfg(unix)]
impl Agent {
    fn start(key: &str, untrusted: &[PathBuf]) -> Result<Self, String> {
        use igris::adapters::program::find_trusted;
        use std::io::Write;
        use std::process::{Command, Stdio};
        let agent = find_trusted("ssh-agent", untrusted)
            .ok_or("igris ssh uses the system's ssh-agent, which is not on PATH")?;
        let add = find_trusted("ssh-add", untrusted)
            .ok_or("igris ssh uses the system's ssh-add, which is not on PATH")?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|elapsed| elapsed.subsec_nanos())
            .unwrap_or(0);
        let dir = PathBuf::from(format!("/tmp/igris-ssh-{}-{nanos}", std::process::id()));
        create_private_dir(&dir)?;
        let socket = dir.join("agent.sock");
        let child = match Command::new(agent)
            .arg("-D")
            .arg("-a")
            .arg(&socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(child) => child,
            Err(error) => {
                let _ = std::fs::remove_dir_all(&dir);
                return Err(format!("cannot start ssh-agent: {error}"));
            }
        };
        let mut agent = Agent { child, socket, dir };
        let started = std::time::Instant::now();
        while !agent.socket.exists() {
            if started.elapsed() > std::time::Duration::from_secs(5) {
                agent.stop();
                return Err("ssh-agent did not start".to_owned());
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let mut adding = Command::new(add)
            .args(["-q", "-"])
            .env("SSH_AUTH_SOCK", &agent.socket)
            .env_remove("SSH_ASKPASS")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("cannot run ssh-add: {error}"))?;
        if let Some(mut stdin) = adding.stdin.take() {
            stdin
                .write_all(key.as_bytes())
                .map_err(|error| format!("cannot give ssh-add the key: {error}"))?;
        }
        let output = adding
            .wait_with_output()
            .map_err(|error| format!("ssh-add did not finish: {error}"))?;
        if !output.status.success() {
            agent.stop();
            return Err(format!(
                "ssh-add refused the key: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ));
        }
        Ok(agent)
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(unix)]
impl Drop for Agent {
    /// The agent never outlives its run, whatever stopped it.
    fn drop(&mut self) {
        self.stop();
    }
}

/// The first argument that is neither an option nor an option's value.
fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        if arg.starts_with("--") {
            skip = !arg.contains('=') && option_value(args, arg).is_some();
            continue;
        }
        return Some(arg.clone());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn access(port: u16) -> servers::Access {
        servers::Access {
            server: igris::domain::server::validate(&format!(
                "id = \"stalwart\"\nhost = \"mail.example.com\"\nport = {port}\nuser = \"igris-audit\"\nkey = \"mail.ssh\"\n"
            ))
            .expect("server"),
            host_key: "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJT65ZG03VDciRGtXoQUsPpSB8uSCYtng8lKN3Ix8MCL"
                .to_owned(),
            key: "private".to_owned(),
        }
    }

    /// An unencrypted OpenSSH container around the public test key, its
    /// private half zeros: never a usable key.
    fn test_key() -> String {
        use base64::Engine;
        let engine = base64::engine::general_purpose::STANDARD;
        let string = |bytes: &[u8]| {
            let mut out = (bytes.len() as u32).to_be_bytes().to_vec();
            out.extend_from_slice(bytes);
            out
        };
        let blob = engine
            .decode("AAAAC3NzaC1lZDI1NTE5AAAAIJT65ZG03VDciRGtXoQUsPpSB8uSCYtng8lKN3Ix8MCL")
            .expect("blob");
        let mut bytes = b"openssh-key-v1\0".to_vec();
        bytes.extend(string(b"none"));
        bytes.extend(string(b"none"));
        bytes.extend(string(b""));
        bytes.extend(1u32.to_be_bytes());
        bytes.extend(string(&blob));
        bytes.extend(string(&[0; 64]));
        format!(
            "-----BEGIN OPENSSH PRIVATE KEY-----\n{}\n-----END OPENSSH PRIVATE KEY-----",
            engine.encode(bytes)
        )
    }

    #[test]
    fn ssh_trusts_only_the_pinned_host_key_and_uses_only_igris_s_key() {
        let files = Files {
            known_hosts: PathBuf::from(r"C:\Users\A B\state\ssh\run-1\known_hosts"),
            identity: PathBuf::from("/state/ssh/run-1/id.pub"),
            agent: Some(PathBuf::from("/state/ssh/run-1/agent.sock")),
        };
        let args = arguments(&access(2222), &files, &["uptime".to_owned()]);
        let line = args.join(" ");
        for expected in [
            "-o StrictHostKeyChecking=yes",
            "-o UserKnownHostsFile=\"C:/Users/A B/state/ssh/run-1/known_hosts\"",
            "-o GlobalKnownHostsFile=none",
            "-o HostKeyAlias=igris.stalwart",
            "-o UpdateHostKeys=no",
            "-o IdentitiesOnly=yes",
            "-o IdentityFile=\"/state/ssh/run-1/id.pub\"",
            "-o IdentityAgent=\"/state/ssh/run-1/agent.sock\"",
            "-o PasswordAuthentication=no",
        ] {
            assert!(line.contains(expected), "{expected} in {line}");
        }
        assert!(
            line.ends_with("-p 2222 -l igris-audit -- mail.example.com uptime"),
            "{line}"
        );
        let windows = Files {
            agent: None,
            ..files
        };
        let line = arguments(&access(22), &windows, &[]).join(" ");
        assert!(line.contains("-o IdentityAgent=none"), "{line}");
        assert!(line.ends_with("-- mail.example.com"), "{line}");
        assert_eq!(quoted(Path::new("/a/100%/b")), "\"/a/100%%/b\"");
    }

    #[test]
    fn the_pinned_key_is_the_only_one_the_run_knows_and_the_run_leaves_nothing() {
        let state = std::env::temp_dir().join(format!("igris-ssh-run-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let mut access = access(22);
        access.key = test_key();
        #[cfg(not(unix))]
        {
            let run = Run::prepare(&state, &access, &[]).expect("prepare");
            let files = run.files();
            assert_eq!(
                std::fs::read_to_string(&files.known_hosts).expect("known hosts"),
                format!("igris.stalwart {}\n", access.host_key)
            );
            assert!(
                std::fs::read_to_string(&files.identity)
                    .expect("key")
                    .ends_with("-----END OPENSSH PRIVATE KEY-----\n")
            );
            drop(run);
            assert_eq!(
                std::fs::read_dir(state.join("ssh")).expect("ssh").count(),
                0,
                "nothing left"
            );
        }
        // The agent's socket stays short however long the state folder
        // is (macOS keeps it under ~/Library/Application Support).
        #[cfg(unix)]
        if igris::adapters::program::find_trusted("ssh-agent", &[]).is_some()
            && igris::adapters::program::find_trusted("ssh-keygen", &[]).is_some()
        {
            std::fs::create_dir_all(&state).expect("state");
            let made = state.join("user");
            let status = std::process::Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
                .arg(&made)
                .status()
                .expect("ssh-keygen");
            assert!(status.success());
            access.key = std::fs::read_to_string(&made).expect("key");
            let deep = state.join("a".repeat(120));
            let run = Run::prepare(&deep, &access, &[]).expect("prepare");
            let socket = run.files().agent.expect("agent");
            assert!(socket.exists(), "{}", socket.display());
            assert!(socket.as_os_str().len() < 100, "{}", socket.display());
            let folder = socket.parent().expect("folder").to_path_buf();
            drop(run);
            assert!(!folder.exists(), "the agent's folder stays");
        }
        let _ = std::fs::remove_dir_all(&state);
    }

    /// The spec's proof (0028 A3): an unprivileged `sshd` on loopback, with
    /// throwaway keys made for the test. `igris ssh` reaches it with the
    /// pinned host key and the key held by its private agent, never on
    /// disk, and refuses a host whose key changed. Skipped where there is
    /// no `sshd` (Windows, or a machine without the OpenSSH server).
    #[cfg(unix)]
    #[test]
    fn a_local_sshd_is_reached_with_the_pinned_key_and_refused_when_it_changes() {
        use std::process::{Command, Stdio};
        let Some(sshd) = ["/usr/sbin/sshd", "/usr/bin/sshd"]
            .into_iter()
            .find(|path| Path::new(path).exists())
        else {
            // CI's Linux runners have the OpenSSH server: there the proof runs.
            assert!(
                cfg!(not(target_os = "linux")) || std::env::var_os("GITHUB_ACTIONS").is_none(),
                "the Linux CI runner must have sshd for this proof"
            );
            eprintln!("skipped: no sshd on this machine");
            return;
        };
        let dir = std::env::temp_dir().join(format!("igris-sshd-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let keygen = |name: &str| {
            let status = Command::new("ssh-keygen")
                .args(["-q", "-t", "ed25519", "-N", "", "-C", "test", "-f"])
                .arg(dir.join(name))
                .status()
                .expect("ssh-keygen");
            assert!(status.success());
            let public = std::fs::read_to_string(dir.join(format!("{name}.pub"))).expect("pub");
            public
                .split_whitespace()
                .take(2)
                .collect::<Vec<_>>()
                .join(" ")
        };
        let host_key = keygen("host");
        let other_host_key = keygen("other");
        let user_public = keygen("user");
        std::fs::write(dir.join("authorized_keys"), format!("{user_public}\n")).expect("auth");
        let port = std::net::TcpListener::bind("127.0.0.1:0")
            .expect("port")
            .local_addr()
            .expect("addr")
            .port();
        std::fs::write(
            dir.join("sshd_config"),
            format!(
                "ListenAddress 127.0.0.1:{port}\nHostKey {host}\nAuthorizedKeysFile {auth}\nStrictModes no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\nPidFile {pid}\n",
                host = dir.join("host").display(),
                auth = dir.join("authorized_keys").display(),
                pid = dir.join("sshd.pid").display(),
            ),
        )
        .expect("config");
        let mut server = Command::new(sshd)
            .arg("-D")
            .arg("-e")
            .arg("-f")
            .arg(dir.join("sshd_config"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("sshd");
        let started = std::time::Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(started.elapsed().as_secs() < 10, "sshd did not start");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let user = String::from_utf8(Command::new("id").arg("-un").output().expect("id").stdout)
            .expect("user")
            .trim()
            .to_owned();
        let mut access = servers::Access {
            server: igris::domain::server::validate(&format!(
                "id = \"test\"\nhost = \"127.0.0.1\"\nport = {port}\nuser = \"{user}\"\nkey = \"test.ssh\"\n"
            ))
            .expect("server"),
            host_key,
            key: std::fs::read_to_string(dir.join("user")).expect("key"),
        };
        let state = dir.join("state");
        let ssh = |access: &servers::Access| {
            let run = Run::prepare(&state, access, &[]).expect("prepare");
            for entry in std::fs::read_dir(&run.dir).expect("run dir") {
                let path = entry.expect("entry").path();
                let text = std::fs::read(&path).unwrap_or_default();
                assert!(
                    !String::from_utf8_lossy(&text).contains("PRIVATE KEY"),
                    "{} holds the key",
                    path.display()
                );
            }
            let output = Command::new("ssh")
                .args(arguments(
                    access,
                    &run.files(),
                    &["echo".to_owned(), "ok".to_owned()],
                ))
                .env("HOME", &dir)
                .stdin(Stdio::null())
                .output()
                .expect("ssh");
            drop(run);
            output
        };
        let reached = ssh(&access);
        let changed = {
            access.host_key = other_host_key;
            ssh(&access)
        };
        let _ = server.kill();
        let _ = server.wait();
        assert_eq!(
            String::from_utf8_lossy(&reached.stdout),
            "ok\n",
            "{}",
            String::from_utf8_lossy(&reached.stderr)
        );
        assert!(!changed.status.success(), "a changed host key is refused");
        assert!(
            String::from_utf8_lossy(&changed.stderr).contains("IDENTIFICATION HAS CHANGED")
                || String::from_utf8_lossy(&changed.stderr).contains("verification failed"),
            "{}",
            String::from_utf8_lossy(&changed.stderr)
        );
        assert_eq!(
            std::fs::read_dir(state.join("ssh")).expect("ssh").count(),
            0,
            "each run leaves nothing"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn igris_ssh_refuses_a_server_its_place_s_policy_denies() {
        let dir = std::env::temp_dir().join(format!("igris-ssh-policy-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(
            dir.join("acme.toml"),
            "schema_version = 1\n[ssh]\nask = [\"*\"]\ndeny = [\"stalwart\"]\n",
        )
        .expect("policy");
        let place = igris::domain::registry::Project {
            id: "billing".into(),
            organization: "acme".into(),
            remote: "r".into(),
            revision: "main".into(),
            path: "/work/billing".into(),
            active: true,
        };
        let error = denied(&dir, Some(&place), "stalwart").expect_err("denied");
        assert!(error.contains("ssh.stalwart"), "{error}");
        denied(&dir, Some(&place), "coolify").expect("asking is the hook's");
        denied(&dir, None, "stalwart").expect("no policy outside a place");
        let elsewhere = igris::domain::registry::Project {
            organization: "other".into(),
            ..place
        };
        denied(&dir, Some(&elsewhere), "stalwart").expect("another context's policy");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_id_follows_the_options() {
        let args: Vec<String> = ["--context", "gurren", "--project=billing", "stalwart"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(positional(&args).as_deref(), Some("stalwart"));
    }
}
