//! Running a kit's function on this machine (spec 0009 K2): the kit is
//! copied into its environment in the machine's cache, `kits/<name>/<digest start>`,
//! set up once per version, and the function runs in the caller's folder
//! with a cleared environment, its process tree contained, a time limit,
//! and its output bounded.

use crate::tasks::tree;
use igris::adapters::program;
use igris::domain::kit::{self, Manifest, RuntimeKind};
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Most standard output given back to the caller.
pub const OUTPUT_LIMIT: usize = 32 * 1024;
/// Most standard error kept in the environment's call log, per call.
const ERROR_LIMIT: usize = 256 * 1024;
/// Longest a setup step may take.
const SETUP_LIMIT: Duration = Duration::from_secs(1800);
/// Variables of the user's environment a kit's process keeps; every other
/// one is removed unless the kit declares it in `uses.env`.
const KEPT: &[&str] = &[
    "PATH",
    "PATHEXT",
    "SYSTEMROOT",
    "SYSTEMDRIVE",
    "WINDIR",
    "COMSPEC",
    "TEMP",
    "TMP",
    "TMPDIR",
    "HOME",
    "USERPROFILE",
    "LOCALAPPDATA",
    "APPDATA",
    "LANG",
    "LC_ALL",
    "TERM",
];

/// One call of a kit's function.
pub struct Call<'a> {
    pub name: &'a str,
    pub kit_dir: &'a Path,
    pub manifest: &'a Manifest,
    pub digest: &'a str,
    pub function: &'a str,
    pub arguments: &'a serde_json::Value,
    /// The caller's working folder.
    pub cwd: &'a Path,
    /// `kits/` in the machine's cache.
    pub cache: &'a Path,
    /// This Igris executable, for kits that call back.
    pub igris_exe: &'a str,
    /// The kits already in the call chain, `IGRIS_CALL`.
    pub chain: &'a str,
    /// Folders a program may never come from: the workspace and the
    /// registered checkouts.
    pub untrusted: &'a [PathBuf],
    /// The caller's organization, when it works in a registered project:
    /// the Igris features the kit calls stay in it (`IGRIS_ORGANIZATION`).
    pub organization: Option<&'a str>,
    /// The registry the caller used: an Igris the kit runs uses it too
    /// (`IGRIS_REGISTRY`).
    pub registry: Option<&'a Path>,
}

/// What a call gave back.
#[derive(Debug, serde::Serialize)]
pub struct Answer {
    pub exit_code: Option<i32>,
    pub output: String,
    pub truncated: bool,
    pub timed_out: bool,
}

/// The environment folder of one version of a kit, named by the start of
/// its digest so paths stay short on Windows; its `ready` marker holds the
/// whole digest.
pub fn environment(cache: &Path, name: &str, digest: &str) -> PathBuf {
    let hex = digest.trim_start_matches("sha256:");
    cache.join(name).join(&hex[..hex.len().min(16)])
}

/// Removes the environment of one version of a kit, such as a revoked one.
pub fn clean_version(cache: &Path, name: &str, digest: &str) -> Result<(), String> {
    let env = environment(cache, name, digest);
    if env.exists() {
        fs::remove_dir_all(&env)
            .map_err(|error| format!("cannot remove {}: {error}", env.display()))?;
    }
    Ok(())
}

/// The mise tools and downloads every kit shares: versions are pinned, so
/// one install serves each kit that names it.
fn shared_mise(cache: &Path) -> PathBuf {
    cache.join(".mise")
}

/// Calls `function` of the kit `name` for a caller working in `cwd`: the
/// workspace's kit, else the kit of the registered project holding `cwd`,
/// which runs only once the person accepted this version.
pub fn invoke(
    registry_path: &Path,
    name: &str,
    function: &str,
    arguments: &serde_json::Value,
    cwd: &Path,
    chain: &str,
) -> Result<Answer, String> {
    use igris::application::{kit_versions, kits, registry, space_sync};
    if chain.split(',').any(|called| called == name) {
        return Err(format!(
            "kit `{name}` is already in this call chain ({chain})"
        ));
    }
    if !chain.is_empty() && chain.split(',').count() >= CHAIN_LIMIT {
        return Err(format!("kit calls go at most {CHAIN_LIMIT} deep"));
    }
    let registry =
        registry::load_if_exists(registry_path)?.ok_or("no registry: run `igris setup` first")?;
    let cwd = std::path::absolute(cwd).map_err(|error| error.to_string())?;
    let workspace = registry.space_root().map(Path::to_path_buf);
    let project = registry
        .project_containing(&cwd.display().to_string())
        .cloned();
    let checkout = project.as_ref().map(|project| PathBuf::from(&project.path));
    if workspace.is_none() && checkout.is_none() {
        return Err("kits run inside a registered project or with a workspace".to_owned());
    }
    // A workspace kit left on the remote comes here first (spec 0009 K3).
    if let Some(root) = &workspace
        && root.join("kits").join(name).join("kit.toml").is_file()
    {
        let prefix = format!("kits/{name}/");
        if space_sync::lazy_paths(root)
            .iter()
            .any(|path| path.starts_with(&prefix))
        {
            space_sync::fetch(root, &[format!("kits/{name}")])
                .map_err(|error| format!("cannot fetch kit `{name}`: {error}"))?;
        }
    }
    let detail = kits::show(name, workspace.as_deref(), checkout.as_deref())?;
    let manifest = match (&detail.manifest, detail.problems.is_empty()) {
        (Some(manifest), true) => manifest,
        _ => {
            return Err(format!(
                "kit `{name}` has problems: {}",
                detail.problems.join("; ")
            ));
        }
    };
    if let Some(project) = &project
        && !manifest.organizations.is_empty()
        && !manifest
            .organizations
            .iter()
            .any(|organization| organization == "*" || *organization == project.organization)
    {
        return Err(format!(
            "kit `{name}` is not offered to organization {}",
            project.organization
        ));
    }
    if let Some(caller) = chain.rsplit(',').next().filter(|caller| !caller.is_empty()) {
        let declared = kits::show(caller, workspace.as_deref(), checkout.as_deref())
            .ok()
            .and_then(|detail| detail.manifest)
            .is_some_and(|manifest| manifest.uses.kits.iter().any(|kit| kit == name));
        if !declared {
            return Err(format!(
                "kit `{caller}` does not declare `{name}` in uses.kits"
            ));
        }
    }
    let digest = detail.digest.clone().ok_or_else(|| {
        format!("kit `{name}` has no digest: a file in it is a link or unreadable")
    })?;
    let cache = registry_path
        .parent()
        .unwrap_or(Path::new("."))
        .join("cache")
        .join("kits");
    if detail.origin == kits::WORKSPACE
        && let Some(root) = &workspace
    {
        // The files must be a published, unrevoked version; a draft runs
        // only on the machine where it was written.
        match kit_versions::load(root, name)?.standing(&digest) {
            kit_versions::Standing::Published => {}
            kit_versions::Standing::Revoked => {
                let _ = clean_version(&cache, name, &digest);
                return Err(format!(
                    "this version of kit `{name}` ({digest}) is revoked"
                ));
            }
            kit_versions::Standing::Draft => {
                if !space_sync::written_here(root, &format!("kits/{name}"), &registry.machine.id) {
                    return Err(format!(
                        "this version of kit `{name}` is not published: it runs only on the machine where it was written until `igris kit publish {name}` there"
                    ));
                }
            }
        }
    }
    if detail.origin == kits::PROJECT {
        let checkout = checkout.as_deref().unwrap_or(Path::new(""));
        if !kits::is_accepted(&kits::accepted_path(registry_path), checkout, name, &digest) {
            return Err(format!(
                "kit `{name}` comes from this project ({digest}); a person accepts each version of a project kit first: `igris kit accept {name}` in a terminal"
            ));
        }
    }
    let mut untrusted: Vec<PathBuf> = registry
        .projects
        .iter()
        .map(|project| PathBuf::from(&project.path))
        .collect();
    untrusted.extend(workspace);
    let igris_exe = std::env::current_exe()
        .map(|exe| exe.display().to_string())
        .unwrap_or_else(|_| "igris".to_owned());
    call(&Call {
        name,
        kit_dir: &detail.path,
        manifest,
        digest: &digest,
        function,
        arguments,
        cwd: &cwd,
        cache: &cache,
        igris_exe: &igris_exe,
        chain,
        untrusted: &untrusted,
        organization: project
            .as_ref()
            .map(|project| project.organization.as_str()),
        registry: Some(registry_path),
    })
}

/// Deepest chain of kits calling kits.
const CHAIN_LIMIT: usize = 4;

/// Runs the call, preparing the kit's environment first if this version
/// has none.
pub fn call(call: &Call<'_>) -> Result<Answer, String> {
    let function = call
        .manifest
        .functions
        .iter()
        .find(|function| function.name == call.function)
        .ok_or_else(|| {
            let names: Vec<&str> = call
                .manifest
                .functions
                .iter()
                .map(|function| function.name.as_str())
                .collect();
            format!(
                "kit `{}` has no function `{}`; it has {}",
                call.name,
                call.function,
                names.join(", ")
            )
        })?;
    kit::check_arguments(function.parameters.as_ref(), call.arguments)?;
    let env = environment(call.cache, call.name, call.digest);
    let copy = prepare(call, &env)?;
    let (argv, stdin) = kit::command(function, &copy.display().to_string(), call.arguments);
    let mut command = launcher(call, &env, &argv)?;
    command
        .current_dir(call.cwd)
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let log = env.join("calls.log");
    run(
        command,
        stdin,
        Duration::from_secs(function.time_limit),
        &log,
    )
}

/// Removes the environments of `name`, or of every kit; what was removed.
pub fn clean(cache: &Path, name: Option<&str>) -> Result<Vec<String>, String> {
    let mut removed = Vec::new();
    let Ok(entries) = fs::read_dir(cache) else {
        return Ok(removed);
    };
    for entry in entries.flatten() {
        let kit = entry.file_name().to_string_lossy().into_owned();
        if name.is_some_and(|name| name != kit) {
            continue;
        }
        let path = entry.path();
        // A link is removed, never followed.
        let result = if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
            fs::remove_dir_all(&path)
        } else {
            fs::remove_file(&path)
        };
        result.map_err(|error| format!("cannot remove {}: {error}", path.display()))?;
        removed.push(kit);
    }
    Ok(removed)
}

/// The kit's copy in its environment, made and set up once per version.
fn prepare(call: &Call<'_>, env: &Path) -> Result<PathBuf, String> {
    let copy = env.join("kit");
    let ready = env.join("ready");
    if fs::read_to_string(&ready).is_ok_and(|text| text == call.digest) {
        return Ok(copy);
    }
    // A failed earlier setup starts over.
    if env.exists() {
        fs::remove_dir_all(env)
            .map_err(|error| format!("cannot reset {}: {error}", env.display()))?;
    }
    fs::create_dir_all(env).map_err(|error| format!("cannot create {}: {error}", env.display()))?;
    copy_dir(call.kit_dir, &copy)?;
    if call.manifest.runtime.kind == RuntimeKind::Mise {
        let tools = tools(call.manifest);
        if !tools.is_empty() {
            let mut install = mise(call, env)?;
            install.arg("install").args(&tools);
            setup_step(install, env, "mise install")?;
        }
        for step in &call.manifest.runtime.setup {
            let argv: Vec<String> = step
                .iter()
                .map(|part| part.replace("{kit}", &copy.display().to_string()))
                .collect();
            let mut command = launcher(call, env, &argv)?;
            command.current_dir(&copy);
            setup_step(command, env, &argv.join(" "))?;
        }
    } else if call.manifest.runtime.kind == RuntimeKind::Docker {
        return Err("the docker runtime comes with spec 0009 K5".to_owned());
    }
    fs::write(&ready, call.digest).map_err(|error| error.to_string())?;
    Ok(copy)
}

fn setup_step(mut command: Command, env: &Path, what: &str) -> Result<(), String> {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let answer = run(command, None, SETUP_LIMIT, &env.join("setup.log"))?;
    if answer.exit_code == Some(0) {
        Ok(())
    } else {
        Err(format!(
            "setting up the kit failed at `{what}` ({}); see {}",
            if answer.timed_out {
                "time limit".to_owned()
            } else {
                format!("exit code {:?}", answer.exit_code)
            },
            env.join("setup.log").display()
        ))
    }
}

/// `tool@version` for each tool the manifest names.
fn tools(manifest: &Manifest) -> Vec<String> {
    manifest
        .runtime
        .tools
        .iter()
        .map(|(tool, version)| format!("{tool}@{version}"))
        .collect()
}

/// mise, with every folder it uses inside the kit's environment and no
/// configuration file read, so nothing leaves the environment.
fn mise(call: &Call<'_>, env: &Path) -> Result<Command, String> {
    let mise = program::find_trusted("mise", call.untrusted).ok_or(
        "this kit uses mise, which is not on PATH: install it from https://mise.jdx.dev (2026.10.2 or newer)",
    )?;
    let mut command = base(call);
    command.program_from(&mise);
    let dir = |name: &str| env.join("mise").join(name);
    let shared = shared_mise(call.cache);
    command
        .env("MISE_DATA_DIR", shared.join("data"))
        .env("MISE_CACHE_DIR", shared.join("cache"));
    for (variable, folder) in [
        ("MISE_CONFIG_DIR", "config"),
        ("MISE_STATE_DIR", "state"),
        ("MISE_TMP_DIR", "tmp"),
        ("MISE_SYSTEM_CONFIG_DIR", "system-config"),
        ("MISE_SYSTEM_DATA_DIR", "system-data"),
    ] {
        command.env(variable, dir(folder));
    }
    command
        .env("MISE_NO_CONFIG", "1")
        .env("MISE_YES", "1")
        .env("MISE_GLOBAL_CONFIG_FILE", dir("config").join("config.toml"));
    Ok(command)
}

/// The command running `argv` in the kit's runtime: through `mise exec`
/// with the kit's tools, or the program found on `PATH` outside the
/// workspace and the checkouts.
fn launcher(call: &Call<'_>, env: &Path, argv: &[String]) -> Result<Command, String> {
    let (program, args) = argv.split_first().ok_or("empty command")?;
    if call.manifest.runtime.kind == RuntimeKind::Mise {
        let mut command = mise(call, env)?;
        command
            .arg("exec")
            .args(tools(call.manifest))
            .arg("--")
            .arg(program)
            .args(args);
        return Ok(command);
    }
    let found = program::find_trusted(program, call.untrusted).ok_or_else(|| {
        format!("`{program}` is not on PATH outside the workspace and the projects; `igris kit doctor` says what is missing")
    })?;
    let mut command = base(call);
    command.program_from(&found);
    command.args(args);
    Ok(command)
}

/// The cleared environment every kit process starts from: the kept system
/// variables, those the kit declares, and `IGRIS_KIT`, `IGRIS_EXE`,
/// `IGRIS_CALL`, set last so no declared variable stands in for them.
fn base(call: &Call<'_>) -> Command {
    let mut command = Command::new("igris-kit-placeholder");
    command.env_clear();
    for name in KEPT
        .iter()
        .copied()
        .chain(call.manifest.uses.env.iter().map(String::as_str))
    {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    let chain = if call.chain.is_empty() {
        call.name.to_owned()
    } else {
        format!("{},{}", call.chain, call.name)
    };
    command
        .env("IGRIS_KIT", call.name)
        .env("IGRIS_EXE", call.igris_exe)
        .env("IGRIS_CALL", chain)
        .env("IGRIS_USES", call.manifest.uses.igris.join(","));
    if let Some(organization) = call.organization {
        command.env("IGRIS_ORGANIZATION", organization);
    }
    if let Some(registry) = call.registry {
        command.env("IGRIS_REGISTRY", registry);
    }
    command
}

/// Sets a command's program after its environment was built.
trait ProgramFrom {
    fn program_from(&mut self, program: &Path);
}

impl ProgramFrom for Command {
    fn program_from(&mut self, program: &Path) {
        let mut replaced = Command::new(program);
        replaced.env_clear();
        for (key, value) in self.get_envs() {
            match value {
                Some(value) => replaced.env(key, value),
                None => replaced.env_remove(key),
            };
        }
        replaced.args(self.get_args());
        if let Some(dir) = self.get_current_dir() {
            replaced.current_dir(dir);
        }
        *self = replaced;
    }
}

/// Runs `command` to its end or its time limit, whole tree included:
/// standard output bounded, standard error appended to `log`.
fn run(
    mut command: Command,
    stdin: Option<String>,
    limit: Duration,
    log: &Path,
) -> Result<Answer, String> {
    tree::prepare(&mut command);
    let program = command.get_program().to_string_lossy().into_owned();
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start {program}: {error}"))?;
    let group = tree::contain(&child)?;
    if let (Some(mut pipe), Some(text)) = (child.stdin.take(), stdin) {
        std::thread::spawn(move || {
            let _ = pipe.write_all(text.as_bytes());
        });
    }
    let out = child
        .stdout
        .take()
        .map(|pipe| std::thread::spawn(move || bounded(pipe, OUTPUT_LIMIT)));
    let err = child
        .stderr
        .take()
        .map(|pipe| std::thread::spawn(move || bounded(pipe, ERROR_LIMIT)));
    let deadline = Instant::now() + limit;
    let mut timed_out = false;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(|error| error.to_string())? {
            break status;
        }
        if Instant::now() >= deadline {
            timed_out = true;
            group.terminate();
            break child.wait().map_err(|error| error.to_string())?;
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    // Whatever the program left running goes with it.
    group.terminate();
    let (output, truncated) = out
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    let (errors, _) = err
        .and_then(|handle| handle.join().ok())
        .unwrap_or_default();
    if !errors.is_empty()
        && let Ok(mut file) = fs::OpenOptions::new().create(true).append(true).open(log)
    {
        let _ = writeln!(file, "--- {}\n{errors}", igris::adapters::clock::now());
    }
    Ok(Answer {
        exit_code: if timed_out { None } else { status.code() },
        output,
        truncated,
        timed_out,
    })
}

/// Reads `pipe` to its end, keeping at most `limit` bytes (whole UTF-8
/// characters); whether some were left out.
fn bounded(mut pipe: impl Read, limit: usize) -> (String, bool) {
    let mut kept = Vec::new();
    let mut buffer = [0u8; 8192];
    let mut truncated = false;
    loop {
        match pipe.read(&mut buffer) {
            Ok(0) | Err(_) => break,
            Ok(read) => {
                let room = limit.saturating_sub(kept.len());
                kept.extend_from_slice(&buffer[..read.min(room)]);
                truncated |= read > room;
            }
        }
    }
    let mut text = String::from_utf8_lossy(&kept).into_owned();
    if truncated {
        // A character cut at the limit shows as a replacement: drop it.
        while text.ends_with('\u{FFFD}') {
            text.pop();
        }
    }
    (text, truncated)
}

/// Copies a kit folder, files only; links and `.git` are left out.
fn copy_dir(from: &Path, to: &Path) -> Result<(), String> {
    fs::create_dir_all(to).map_err(|error| format!("cannot create {}: {error}", to.display()))?;
    let entries =
        fs::read_dir(from).map_err(|error| format!("cannot read {}: {error}", from.display()))?;
    for entry in entries.flatten() {
        let kind = entry.file_type().map_err(|error| error.to_string())?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            if entry.file_name() != ".git" {
                copy_dir(&entry.path(), &target)?;
            }
        } else if kind.is_file() {
            fs::copy(entry.path(), &target)
                .map_err(|error| format!("cannot copy {}: {error}", entry.path().display()))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Scratch(PathBuf);

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn scratch(name: &str) -> Scratch {
        let dir = std::env::temp_dir().join(format!("igris-kit-run-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("scratch");
        Scratch(dir)
    }

    /// A `none` kit whose function runs a small script: a cmd batch file on
    /// Windows (PowerShell starts too slowly on CI runners for these time
    /// limits), sh elsewhere.
    fn kit(dir: &Path, windows: &str, unix: &str, time_limit: u64) -> Manifest {
        let windows = format!("@echo off\r\n{}\r\n", windows.replace('\n', "\r\n"));
        let (run, file, text) = if cfg!(windows) {
            (
                r#"["cmd", "/d", "/c", "{kit}\\main.cmd"]"#,
                "main.cmd",
                windows.as_str(),
            )
        } else {
            (r#"["sh", "{kit}/main.sh"]"#, "main.sh", unix)
        };
        fs::create_dir_all(dir).expect("kit");
        fs::write(dir.join(file), text).expect("script");
        let manifest = format!(
            "type = \"kit\"\nschema = 1\nname = \"k\"\nversion = \"0.1.0\"\n[runtime]\nkind = \"none\"\n[[functions]]\nname = \"f\"\nrun = {run}\nparameters = {{ type = \"object\", properties = {{ text = {{ type = \"string\" }} }} }}\ntime_limit = {time_limit}\n[uses]\nenv = [\"KIT_TEST_DECLARED\"]\n"
        );
        fs::write(dir.join("kit.toml"), &manifest).expect("manifest");
        kit::validate(&manifest).expect("valid")
    }

    fn call_kit(
        scratch: &Scratch,
        manifest: &Manifest,
        arguments: serde_json::Value,
    ) -> Result<Answer, String> {
        let digest = igris::application::kits::digest(&scratch.0.join("kit")).expect("digest");
        call(&Call {
            name: "k",
            kit_dir: &scratch.0.join("kit"),
            manifest,
            digest: &digest,
            function: "f",
            arguments: &arguments,
            cwd: &scratch.0,
            cache: &scratch.0.join("cache"),
            igris_exe: "igris",
            chain: "",
            untrusted: &[],
            organization: Some("Gurren"),
            registry: None,
        })
    }

    #[test]
    fn a_function_reads_its_input_in_a_cleared_environment() {
        let scratch = scratch("env");
        let manifest = kit(
            &scratch.0.join("kit"),
            "set /p in=\necho in=%in% kit=%IGRIS_KIT% org=%IGRIS_ORGANIZATION% declared=%KIT_TEST_DECLARED% other=%KIT_TEST_OTHER%",
            "read -r line\necho \"in=$line kit=$IGRIS_KIT org=$IGRIS_ORGANIZATION declared=$KIT_TEST_DECLARED other=$KIT_TEST_OTHER\"",
            30,
        );
        // SAFETY: tests in this module do not read these variables otherwise.
        unsafe {
            std::env::set_var("KIT_TEST_DECLARED", "yes");
            std::env::set_var("KIT_TEST_OTHER", "leaked");
        }
        let answer =
            call_kit(&scratch, &manifest, serde_json::json!({"text": "hi"})).expect("call");
        assert_eq!(answer.exit_code, Some(0), "{answer:?}");
        let output = answer.output.trim();
        assert!(output.contains(r#"in={"text":"hi"}"#), "{output}");
        assert!(output.contains("kit=k"), "{output}");
        assert!(output.contains("org=Gurren"), "{output}");
        assert!(output.contains("declared=yes"), "{output}");
        assert!(
            !output.contains("leaked"),
            "an undeclared variable reached the kit: {output}"
        );
        assert!(
            scratch.0.join("cache/k").is_dir(),
            "no environment in the cache"
        );
        assert!(
            call_kit(&scratch, &manifest, serde_json::json!({"text": 3})).is_err(),
            "arguments were not checked"
        );
    }

    #[test]
    fn output_is_bounded_and_a_slow_function_is_ended() {
        let scratch = scratch("bounds");
        let manifest = kit(
            &scratch.0.join("kit"),
            "for /L %%i in (1,1,500) do @echo xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx\nping -n 30 127.0.0.1 >nul",
            "head -c 40000 /dev/zero | tr '\\0' x\nsleep 30",
            2,
        );
        let started = Instant::now();
        let answer = call_kit(&scratch, &manifest, serde_json::json!({})).expect("call");
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{:?}",
            started.elapsed()
        );
        assert!(answer.timed_out, "{answer:?}");
        assert!(answer.truncated);
        assert!(answer.output.len() <= OUTPUT_LIMIT);
    }

    #[test]
    fn an_environment_is_rebuilt_unless_its_marker_holds_the_whole_digest() {
        let scratch = scratch("marker");
        let manifest = kit(&scratch.0.join("kit"), "echo ok", "echo ok", 30);
        call_kit(&scratch, &manifest, serde_json::json!({})).expect("first");
        let digest = igris::application::kits::digest(&scratch.0.join("kit")).expect("digest");
        let env = environment(&scratch.0.join("cache"), "k", &digest);
        assert_eq!(env.file_name().map(|name| name.len()), Some(16));
        assert_eq!(
            fs::read_to_string(env.join("ready")).expect("ready"),
            digest
        );
        // Another version sharing the folder name is not taken for this one.
        fs::write(env.join("ready"), "sha256:other").expect("marker");
        fs::write(env.join("kit/stale"), "x").expect("stale");
        call_kit(&scratch, &manifest, serde_json::json!({})).expect("again");
        assert!(!env.join("kit/stale").exists(), "the copy was not rebuilt");
    }

    /// A registry for machine `id` whose workspace is `space`.
    fn machine(dir: &Path, id: &str, space: &Path) -> PathBuf {
        let registry = dir.join(format!("{id}.toml"));
        fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"{id}\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = \"{}\"\n",
                space.display().to_string().replace('\\', "/")
            ),
        )
        .expect("registry");
        registry
    }

    /// Makes the workspace kit `hi` print `hi <text>`.
    fn hi_kit(space: &Path, version: &str) {
        let dir = space.join("kits/hi");
        fs::create_dir_all(&dir).expect("kit");
        let run = if cfg!(windows) {
            fs::write(dir.join("main.cmd"), "@echo off\r\necho hi\r\n").expect("script");
            r#"["cmd", "/d", "/c", "{kit}\\main.cmd"]"#
        } else {
            fs::write(dir.join("main.sh"), "echo hi\n").expect("script");
            r#"["sh", "{kit}/main.sh"]"#
        };
        fs::write(
            dir.join("kit.toml"),
            format!("type = \"kit\"\nschema = 1\nname = \"hi\"\nversion = \"{version}\"\n[runtime]\nkind = \"none\"\n[[functions]]\nname = \"say\"\nrun = {run}\n"),
        )
        .expect("manifest");
    }

    #[test]
    fn a_published_kit_runs_on_another_machine_and_a_revoked_one_is_refused() {
        use igris::application::{kit_versions, space, space_sync};
        let scratch = scratch("two-machines");
        let remote = scratch.0.join("remote.git");
        let status = std::process::Command::new("git")
            .args(["init", "-q", "--bare", "-b", "trunk"])
            .arg(&remote)
            .status()
            .expect("git");
        assert!(status.success());
        let url = remote.display().to_string().replace('\\', "/");
        let a = scratch.0.join("a-space");
        space::init(&a, igris::domain::space::WorkspaceKind::Personal, "Doni").expect("init");
        space_sync::init_repo(&a).expect("git");
        space_sync::set_remote(&a, &url).expect("remote");
        hi_kit(&a, "0.1.0");
        space_sync::sync(&a, "a").expect("sync");
        let a_registry = machine(&scratch.0, "a", &a);
        let call = |registry: &Path| {
            invoke(
                registry,
                "hi",
                "say",
                &serde_json::json!({}),
                &scratch.0,
                "",
            )
        };
        // A draft runs where it was written, not elsewhere.
        assert_eq!(call(&a_registry).expect("draft here").output.trim(), "hi");
        let b = scratch.0.join("b-space");
        space_sync::clone(&url, &b).expect("clone");
        let b_registry = machine(&scratch.0, "b", &b);
        assert!(
            b.join("kits/hi/kit.toml").is_file(),
            "the manifest is listed"
        );
        let lazy = space_sync::lazy_paths(&b);
        assert!(
            lazy.iter().any(|path| path.starts_with("kits/hi/main")),
            "{lazy:?}"
        );
        let refused = call(&b_registry).expect_err("draft elsewhere");
        assert!(refused.contains("not published"), "{refused}");

        kit_versions::publish(&a, "hi", "a", None).expect("publish");
        space_sync::sync(&b, "b").expect("b takes it");
        let answer = call(&b_registry).expect("published, fetched, run");
        assert_eq!(answer.output.trim(), "hi");

        kit_versions::revoke(&a, "hi", None, "a").expect("revoke");
        space_sync::sync(&b, "b").expect("b takes the revocation");
        let refused = call(&b_registry).expect_err("revoked");
        assert!(refused.contains("revoked"), "{refused}");
        assert!(call(&a_registry).is_err(), "revoked on the publisher too");
    }

    #[test]
    fn clean_removes_environments_and_the_next_call_rebuilds() {
        let scratch = scratch("clean");
        let manifest = kit(&scratch.0.join("kit"), "echo ok", "echo ok", 30);
        call_kit(&scratch, &manifest, serde_json::json!({})).expect("first");
        assert_eq!(
            clean(&scratch.0.join("cache"), Some("other")).expect("clean"),
            Vec::<String>::new()
        );
        assert_eq!(
            clean(&scratch.0.join("cache"), Some("k")).expect("clean"),
            ["k"]
        );
        assert!(!scratch.0.join("cache/k").exists());
        let again = call_kit(&scratch, &manifest, serde_json::json!({})).expect("again");
        assert_eq!(again.output.trim(), "ok");
    }
}
