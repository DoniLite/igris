//! `igris setup`: adds the Igris MCP server and hooks to each harness's
//! user configuration, and installs the workspace's skills. Preview by default; `--apply` writes; `--remove`
//! takes out what Igris added.

use harness::setup::{self, RegistrationAction, Setup};
use std::env;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::{autostart, harnesses, locations, option_value};
use igris::application::registry;

/// Everything `igris setup` sets up: the harnesses, then the daemon's
/// start at logon.
pub(super) fn targets() -> Vec<&'static str> {
    let mut targets = harnesses::names();
    targets.push(autostart::TARGET);
    targets
}

pub(super) fn run(args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--headless") {
        return run_headless(args);
    }
    if args.iter().any(|arg| arg == "--reconcile") {
        return super::reconcile::run(args);
    }
    let apply = args.iter().any(|arg| arg == "--apply");
    let remove = args.iter().any(|arg| arg == "--remove");
    let verbose = args.iter().any(|arg| arg == "--verbose");
    let places = locations(args)?;
    let places_policies = places.policies.clone();
    let (registry_path, state_dir) = (places.registry, places.state);
    let exe = match option_value(args, "--exe") {
        Some(path) => PathBuf::from(path),
        None => env::current_exe()
            .map_err(|error| format!("cannot find the igris executable: {error}"))?,
    };
    let exe = exe.display().to_string().replace('\\', "/");
    let home_option = option_value(args, "--home").map(PathBuf::from);
    let chosen = chosen_harnesses(args)?;
    let explicit = !chosen.is_empty();
    let harnesses = if explicit {
        chosen
    } else {
        targets().into_iter().map(str::to_owned).collect()
    };

    if !remove {
        let found = existing(&places_copy(&registry_path, &places_policies, &state_dir));
        if !found.is_empty() {
            println!("== existing install");
            for line in &found {
                println!("   {line}");
            }
        }
    }

    let servers = super::mcp_install::user_servers(args)?;
    let mut failed = false;
    for harness in &harnesses {
        if harness == autostart::TARGET {
            let setup = daemon_setup(&exe, &registry_path, home_option.as_deref())?;
            println!("== {} (start at logon)", autostart::TARGET);
            let registrations = if home_option.is_some() {
                Registrations::Shown
            } else {
                Registrations::Run
            };
            if let Err(error) = report(&setup, &state_dir, (apply, remove, verbose), registrations)
            {
                println!("   error: {error}");
                failed = true;
            }
            continue;
        }
        let known = harnesses::find(harness).expect("chosen harnesses are known");
        let dir = known.config_dir(home_option.as_deref(), &|name| env::var(name).ok())?;
        println!("== {harness} ({})", dir.display());
        if !explicit && !dir.exists() {
            println!("   not found; skipped (pass --harness {harness} to set it up anyway)");
            continue;
        }
        let mut setup = (known.setup)(&exe, &dir);
        if let Some(format) = &known.mcp {
            harness::mcp::extend_setup(&mut setup, format, &dir, &exe, &servers, &state_dir);
        }
        let registrations = if home_option.is_some() {
            Registrations::Shown
        } else {
            Registrations::Run
        };
        if let Err(error) = report(&setup, &state_dir, (apply, remove, verbose), registrations) {
            println!("   error: {error}");
            failed = true;
        }
    }
    if let Err(error) = super::skill_install::report(args, apply, remove) {
        println!("   error: {error}");
        failed = true;
    }
    if let Err(error) = super::mcp_install::report_projects(args, &exe, apply, remove) {
        println!("   error: {error}");
        failed = true;
    }
    match node_report(args, apply, remove) {
        Ok(text) => print!("{text}"),
        Err(error) => {
            println!("== node\n   error: {error}");
            failed = true;
        }
    }
    if !remove {
        match workspace_report(args, apply) {
            Ok(text) => print!("{text}"),
            Err(error) => {
                println!("== workspace\n   error: {error}");
                failed = true;
            }
        }
    }
    if !apply {
        let style = super::style::current();
        let again = if remove {
            "igris setup --remove --apply"
        } else {
            "igris setup --apply"
        };
        println!(
            "\nPreview only{}. Run {} to write this.",
            if verbose {
                ""
            } else {
                " (--verbose shows each entry)"
            },
            style.act(&format!("`{again}`"))
        );
    }
    if failed {
        Err("setup did not complete for every harness".to_owned())
    } else {
        Ok(())
    }
}

fn run_headless(args: &[String]) -> Result<(), String> {
    if args.iter().any(|arg| arg == "--remove") {
        return Err("--remove cannot be combined with --headless".to_owned());
    }
    if args.iter().any(|arg| arg == "--harness") {
        return Err("--headless never configures harnesses; omit --harness".to_owned());
    }
    let listen = headless_listen(args, existing_listener(args).as_deref())?;
    let apply = args.iter().any(|arg| arg == "--apply");
    if !apply {
        print!("{}", plan_headless(args, autostart::current_os())?);
        let registry_path = super::parse_path(args)?;
        if registry_path.is_file() {
            super::doctor::headless_report(&registry_path)?;
        } else {
            println!("\nHeadless doctor will run after the registry is created by --apply.");
        }
        println!("\nPreview only. Run again with --apply to write these changes.");
        return Ok(());
    }

    let places = locations(args)?;
    let exe = match option_value(args, "--exe") {
        Some(path) => path,
        None => env::current_exe()
            .map_err(|error| format!("cannot find the igris executable: {error}"))?
            .display()
            .to_string()
            .replace('\\', "/"),
    };
    let home = option_value(args, "--home").map(PathBuf::from);
    let daemon = daemon_setup(&exe, &places.registry, home.as_deref())?;
    if !places.registry.exists() {
        let mut init_args = args.to_vec();
        if !init_args.iter().any(|arg| arg == "--apply") {
            init_args.push("--apply".to_owned());
        }
        super::registry::init(&init_args)?;
    }
    super::node::initialize_for_headless(
        &places.registry,
        option_value(args, "--id").as_deref(),
        &listen,
    )?;
    let attached = registry::load(&places.registry)?.workspace.is_some();
    if let (false, Some(url)) = (attached, option_value(args, "--workspace")) {
        let dir = places
            .registry
            .parent()
            .ok_or("the registry path has no folder")?
            .join("workspace");
        igris::application::space_sync::clone(&url, &dir)?;
        registry::attach_workspace(&places.registry, &dir, Some(&url))?;
        println!("== workspace\n   joined {url}: {}", dir.display());
    }
    if registry::load(&places.registry)?.workspace.is_some() {
        print!("{}", node_report(args, true, false)?);
    }

    println!("== daemon (headless service)");
    let registrations = if home.is_some() {
        Registrations::Shown
    } else {
        Registrations::Run
    };
    report(&daemon, &places.state, (true, false, false), registrations)?;
    if autostart::current_os() == "linux" {
        println!(
            "   to do by hand: loginctl enable-linger $USER (keeps the user service running after logout)"
        );
    }
    let (node_id, code) = super::node::pairing_details(&places.registry)?;
    println!("\nPairing code for {node_id} (give it to the other machine over a trusted channel):");
    println!("  {code}");
    println!(
        "On the other machine, run `igris node pair <code>`; it prints its own code: run `igris node pair <that code>` here, then compare the verification codes on both machines. Pairing grants nothing until you run `igris node grant`."
    );
    if is_loopback(&listen) {
        println!(
            "The listener {listen} is reachable from this machine only: reach it through a tunnel (for example `ssh -L 7843:{listen} server`) and pair with `--address 127.0.0.1:7843` on the other machine, or run `igris setup --headless --listen HOST:PORT --apply` with an address it can reach (a VPN or private network)."
        );
    }
    super::doctor::headless_report(&places.registry)?;
    Ok(())
}

/// A dry-run description of the headless setup, built without creating any
/// directories, registry files, identities, or service entries.
fn plan_headless(args: &[String], os: &str) -> Result<String, String> {
    let listen = headless_listen(args, existing_listener(args).as_deref())?;
    plan_headless_with_listen(args, &listen, os)
}

/// The peer listener the node of the registry in `args` already has.
fn existing_listener(args: &[String]) -> Option<String> {
    let path = super::parse_path(args).ok()?;
    igris::application::registry::load_if_exists(&path)
        .ok()
        .flatten()?
        .node?
        .listen
}

fn plan_headless_with_listen(args: &[String], listen: &str, os: &str) -> Result<String, String> {
    let places = locations(args)?;
    let home = option_value(args, "--home").map(PathBuf::from);
    let home_path = match &home {
        Some(home) => home.clone(),
        None => env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(PathBuf::from)
            .ok_or("cannot find the home directory; pass --home DIR")?,
    };
    let exe = match option_value(args, "--exe") {
        Some(path) => path,
        None => env::current_exe()
            .map_err(|error| format!("cannot find the igris executable: {error}"))?
            .display()
            .to_string(),
    };
    let daemon = daemon_setup_for_os(os, &exe, &places.registry, Some(&home_path))?;
    let identity_dir = ::daemon::peer::Identity::dir(&places.registry)?;
    let mut plan = String::from("Headless node setup plan\n");
    if places.registry.is_file() {
        plan.push_str(&format!("  registry: keep {}\n", places.registry.display()));
    } else {
        plan.push_str(&format!(
            "  registry: create {} (igris registry init)\n",
            places.registry.display()
        ));
    }
    if ::daemon::peer::Identity::exists(&identity_dir) {
        plan.push_str(&format!(
            "  node identity: keep {}\n",
            identity_dir.display()
        ));
    } else {
        plan.push_str(&format!(
            "  node identity: create {} (igris node init)\n",
            identity_dir.display()
        ));
    }
    let existing_id = registry::load_if_exists(&places.registry)?.map(|registry| {
        registry
            .node
            .map(|node| node.id)
            .unwrap_or(registry.machine.id)
    });
    let node_id = option_value(args, "--id")
        .or(existing_id)
        .unwrap_or_else(registry::machine_name);
    plan.push_str(&format!("  node id: {node_id}\n"));
    plan.push_str(&format!("  peer listener: {listen}\n"));
    let attached = registry::load_if_exists(&places.registry)?
        .and_then(|registry| registry.workspace)
        .map(|workspace| workspace.path);
    match (attached, option_value(args, "--workspace")) {
        (Some(path), _) => plan.push_str(&format!(
            "  workspace: keep {path}, and list this node in its nodes/ so the owner's machines know it\n"
        )),
        (None, Some(url)) => plan.push_str(&format!(
            "  workspace: join {url}, and list this node in its nodes/ so the owner's machines know it\n"
        )),
        (None, None) => plan.push_str(
            "  workspace: none; this node has no owner and every peer is foreign to it (pass --workspace URL to follow the owner's workspace)\n",
        ),
    }
    plan.push_str("  daemon API: loopback only\n");
    plan.push_str("  daemon service:\n");
    for file in &daemon.files {
        plan.push_str(&format!("    write {}\n", file.path.display()));
    }
    for registration in &daemon.registrations {
        if home.is_some() {
            plan.push_str(&format!(
                "    show {} registration only with --home (not applied): {} {}\n",
                registration.name,
                registration.program,
                registration.add.join(" ")
            ));
        } else {
            plan.push_str(&format!(
                "    register {} with {} {}\n",
                registration.name,
                registration.program,
                registration.add.join(" ")
            ));
        }
    }
    plan.push_str(
        "  pairing: print a fresh pairing code after the identity and listener are ready\n",
    );
    plan.push_str("  harnesses: none configured; no harness login is attempted\n");
    if os == "linux" {
        plan.push_str(
            "  manual: loginctl enable-linger $USER keeps a user service running after logout\n",
        );
    }
    plan.push_str("  after apply: run doctor checks for available harness commands and missing project checkouts\n");
    Ok(plan)
}

/// The peer listener a headless setup records: `--listen`, else the one
/// the node already has, else loopback, reached through a tunnel.
fn headless_listen(args: &[String], existing: Option<&str>) -> Result<String, String> {
    let listen = match option_value(args, "--listen") {
        Some(listen) => listen,
        None if args.iter().any(|arg| arg == "--listen") => {
            return Err("--listen needs HOST:PORT".to_owned());
        }
        None => existing.unwrap_or(DEFAULT_LISTEN).to_owned(),
    };
    validate_peer_listener(&listen)?;
    Ok(listen)
}

const DEFAULT_LISTEN: &str = "127.0.0.1:7843";

/// Whether only this machine can dial `listen`.
fn is_loopback(listen: &str) -> bool {
    let host = listen
        .rsplit_once(':')
        .map_or(listen, |(host, _)| host)
        .trim_matches(['[', ']']);
    host == "localhost"
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
}

fn validate_peer_listener(listen: &str) -> Result<(), String> {
    let Some((host, port)) = listen.rsplit_once(':') else {
        return Err("--listen must be HOST:PORT".to_owned());
    };
    let host = host.trim_matches(['[', ']']);
    if port.parse::<u16>().ok().filter(|port| *port != 0).is_none() {
        return Err("--listen must use a port from 1 to 65535".to_owned());
    }
    if host.is_empty() || host.contains(char::is_whitespace) {
        return Err("--listen must name a host and port".to_owned());
    }
    if matches!(host, "0.0.0.0" | "::") {
        return Err("--listen must be a peer-reachable host, not a wildcard address".to_owned());
    }
    Ok(())
}

pub(super) fn chosen_harnesses(args: &[String]) -> Result<Vec<String>, String> {
    let mut chosen = Vec::new();
    for pair in args.windows(2) {
        if pair[0] == "--harness" {
            // An alias stands for its harness.
            let name = harnesses::find(&pair[1]).map_or(pair[1].as_str(), |harness| harness.name);
            if !targets().contains(&name) {
                return Err(format!(
                    "unsupported harness `{}`; supported: {}",
                    pair[1],
                    targets().join(", ")
                ));
            }
            chosen.push(name.to_owned());
        }
    }
    Ok(chosen)
}

/// Starting the daemon at logon on this system. `home` replaces the user's
/// home, for disposable setups.
pub(super) fn daemon_setup(
    exe: &str,
    registry_path: &Path,
    home: Option<&Path>,
) -> Result<Setup, String> {
    daemon_setup_for_os(autostart::current_os(), exe, registry_path, home)
}

fn daemon_setup_for_os(
    os: &str,
    exe: &str,
    registry_path: &Path,
    home: Option<&Path>,
) -> Result<Setup, String> {
    let home = match home {
        Some(home) => home.to_path_buf(),
        None => env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(PathBuf::from)
            .ok_or("cannot find the home directory; pass --home DIR")?,
    };
    let registry = std::path::absolute(registry_path)
        .map_err(|error| format!("cannot resolve {}: {error}", registry_path.display()))?;
    let registry = registry.display().to_string().replace('\\', "/");
    let path = (os != "windows")
        .then(|| env::var("PATH").ok())
        .flatten()
        .map(|current| autostart::service_path(&current, &home, Path::is_dir));
    Ok(autostart::setup(os, exe, &registry, &home, path.as_deref()))
}

/// Whether registrations call the harness's CLI. With `--home` they are
/// only shown: the CLI writes the real user configuration whatever the
/// home directory given to Igris.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Registrations {
    Run,
    Shown,
}

fn report(
    setup: &Setup,
    state_dir: &Path,
    (apply, remove, verbose): (bool, bool, bool),
    registrations: Registrations,
) -> Result<(), String> {
    let style = super::style::current();
    let files = setup::prepare(setup, state_dir, remove)?;
    // Taking out: unregister first, while the files it names still exist.
    if remove {
        report_registrations(setup, state_dir, apply, remove, registrations)?;
    }
    for file in &files {
        let plan = &file.plan;
        let path = style.muted(&file.path.display().to_string());
        if plan.changes_nothing() {
            println!("   {} {path}: up to date", style.good(style.done()));
        } else if verbose {
            println!("   {path}:");
            for entry in &plan.added {
                println!("     + {entry}");
            }
            for entry in &plan.removed {
                println!("     - {entry}");
            }
        } else {
            println!("   {path}:");
            if !plan.added.is_empty() {
                println!(
                    "     {} adds {}",
                    style.act(style.arrow()),
                    describe(&plan.added)
                );
            }
            if !plan.removed.is_empty() {
                println!(
                    "     {} removes {}",
                    style.act(style.arrow()),
                    describe(&plan.removed)
                );
            }
        }
        for key in &plan.kept {
            println!("     = `{key}` is already set, not by Igris; left unchanged");
        }
        if apply {
            setup::write(file)?;
        }
    }
    if !remove {
        report_registrations(setup, state_dir, apply, remove, registrations)?;
    }
    if !remove {
        for step in &setup.manual {
            println!("   to do by hand: {}", step.replace('\n', "\n     "));
        }
        // Shown to the person: the reconcile reports them again only once
        // they change (spec 0025 R2).
        if apply && !setup.manual.is_empty() {
            let record = super::reconcile::manual_record(state_dir, setup.harness);
            if let Some(parent) = record.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
            }
            std::fs::write(&record, setup.manual.join("\n\n"))
                .map_err(|error| format!("cannot write {}: {error}", record.display()))?;
        }
        for note in &setup.notes {
            println!("   note: {note}");
        }
    }
    Ok(())
}

/// What a list of raw setup entries does, in words a person reads
/// (spec 0021 U3): hooks by role, Igris's MCP server, the tools that ask
/// first, and a count of anything else.
/// The setup step that lists this node in the workspace's `nodes/`, so
/// the owner's other machines know it is theirs (spec 0022). Silent
/// without a node identity or a workspace, and for `--remove`.
fn node_report(args: &[String], apply: bool, remove: bool) -> Result<String, String> {
    let registry_path = super::parse_path(args)?;
    if remove || !registry_path.is_file() {
        return Ok(String::new());
    }
    let Some((id, listed)) = super::node::self_listed(&registry_path)? else {
        return Ok(String::new());
    };
    let style = super::style::current();
    Ok(if listed {
        format!(
            "== node\n   {} {id} is listed in the workspace\n",
            style.good(style.done())
        )
    } else if apply {
        let path = super::node::list_self(&registry_path, None)?;
        format!(
            "== node\n   {} {id} listed in the workspace: {path}\n",
            style.good(style.done())
        )
    } else {
        format!(
            "== node\n   {} lists this node in the workspace (nodes/{id}.toml), so your other machines know it is yours\n",
            style.act(style.arrow())
        )
    })
}

/// The workspace part of setup (spec 0025 R0): a full workspace can keep
/// only its essential files here, once the person agrees with `--slim`.
fn workspace_report(args: &[String], apply: bool) -> Result<String, String> {
    use igris::application::space_sync;
    let registry_path = super::parse_path(args)?;
    if !registry_path.is_file() {
        return Ok(String::new());
    }
    let registry = igris::application::registry::load(&registry_path)?;
    let Some(root) = registry.space_root() else {
        return Ok(String::new());
    };
    if !root.join(".git").exists() {
        return Ok(String::new());
    }
    let style = super::style::current();
    let files = |count: usize| match count {
        1 => "1 file".to_owned(),
        n => format!("{n} files"),
    };
    if space_sync::is_partial(root) {
        return Ok(format!(
            "== workspace\n   {} this machine keeps only the essential files; the others come back when read\n",
            style.good(style.done())
        ));
    }
    let count = space_sync::slimmable(root)?;
    if count == 0 {
        return Ok(String::new());
    }
    if apply && args.iter().any(|arg| arg == "--slim") {
        let removed = space_sync::slim(root)?;
        return Ok(format!(
            "== workspace\n   {} {} left on the remote; they come back when read\n",
            style.good(style.done()),
            files(removed.len())
        ));
    }
    Ok(format!(
        "== workspace\n   {} {} could stay on the remote until read: keep only the essential files here with {}\n",
        style.act(style.arrow()),
        files(count),
        style.act("`igris setup --slim --apply`")
    ))
}

fn describe(entries: &[serde_json::Value]) -> String {
    let texts: Vec<String> = entries.iter().map(ToString::to_string).collect();
    describe_text(&texts)
}

fn describe_text(entries: &[String]) -> String {
    let mut parts = Vec::new();
    let count = |needle: &str| entries.iter().filter(|e| e.contains(needle)).count();
    if count("hook pre-tool-use") + count(r#""pre-tool-use""#) > 0 {
        parts.push("policy before each tool".to_owned());
    }
    if count("hook session-start") + count(r#""session-start""#) > 0 {
        parts.push("context at session start".to_owned());
    }
    let observed = count("hook observe") + count(r#""observe""#);
    if observed > 0 {
        parts.push(format!(
            "session tracking ({observed} event{})",
            if observed == 1 { "" } else { "s" }
        ));
    }
    if entries.iter().any(|e| {
        e.contains(r#""mcp","serve""#) || e.contains(r#""mcp", "serve""#) || e.contains("mcp serve")
    }) {
        parts.push("Igris's MCP server".to_owned());
    }
    let asking: Vec<&str> = ["node_grant", "trust_session", "evolve_activate"]
        .into_iter()
        .filter(|tool| {
            entries
                .iter()
                .any(|e| e.contains(tool) && !e.contains("hook "))
        })
        .collect();
    if !asking.is_empty() {
        parts.push(format!(
            "{} ask{} first",
            asking.join(", "),
            if asking.len() == 1 { "s" } else { "" }
        ));
    }
    let known = |e: &&String| {
        e.contains("hook ")
            || e.contains(r#""hook""#)
            || e.contains("mcp serve")
            || e.contains(r#""mcp","serve""#)
            || ["node_grant", "trust_session", "evolve_activate"]
                .iter()
                .any(|t| e.contains(t))
    };
    let other = entries.iter().filter(|e| !known(e)).count();
    if other > 0 {
        parts.push(format!(
            "{other} other entr{}",
            if other == 1 { "y" } else { "ies" }
        ));
    }
    parts.join(", ")
}

fn report_registrations(
    setup: &Setup,
    state_dir: &Path,
    apply: bool,
    remove: bool,
    registrations: Registrations,
) -> Result<(), String> {
    if setup.registrations.is_empty() {
        return Ok(());
    }
    if registrations == Registrations::Shown {
        for registration in &setup.registrations {
            println!(
                "   {} not registered with --home (`{}` would change your real configuration): {} {}",
                registration.name,
                registration.program,
                registration.program,
                registration.add.join(" ")
            );
        }
        return Ok(());
    }
    let run = cli_runner();
    let prepared = match setup::prepare_registrations(setup, state_dir, remove, &run) {
        Ok(prepared) => prepared,
        Err(error) => {
            for registration in &setup.registrations {
                println!(
                    "   {}: {error}; to do by hand: {} {}",
                    registration.name,
                    registration.program,
                    registration.add.join(" ")
                );
            }
            return Ok(());
        }
    };
    for item in &prepared {
        let name = &item.registration.name;
        let program = item.registration.program;
        let text = match item.action {
            RegistrationAction::UpToDate => format!("{name}: up to date"),
            RegistrationAction::Add => format!("{name}: + {}", item.registration.value),
            RegistrationAction::Replace => {
                format!("{name}: replaced by {}", item.registration.value)
            }
            RegistrationAction::Remove => format!("{name}: - removed through `{program}`"),
            RegistrationAction::Forget => format!("{name}: already removed; forgotten"),
            RegistrationAction::Kept => {
                format!("{name}: = already registered, not by Igris; left unchanged")
            }
            RegistrationAction::Nothing => continue,
        };
        println!("   {text}");
        if apply {
            setup::write_registration(item, &run)?;
        }
    }
    Ok(())
}

/// Runs harness CLIs found on the process `PATH`.
pub(super) fn cli_runner() -> impl Fn(&str, &[String]) -> Result<bool, String> {
    let path = env::var_os("PATH").unwrap_or_default();
    let extensions = env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT".to_owned());
    move |program: &str, args: &[String]| run_program(program, args, &path, &extensions)
}

/// Runs a harness CLI found on `path`, with its output captured.
fn run_program(
    program: &str,
    args: &[String],
    path: &OsStr,
    extensions: &str,
) -> Result<bool, String> {
    let executable =
        igris::adapters::program::find_in(program, path, extensions).ok_or("not found on PATH")?;
    let output = Command::new(&executable)
        .args(args)
        .output()
        .map_err(|error| format!("cannot run {}: {error}", executable.display()))?;
    // A failing check only means the entry is absent: nothing to print.
    let check = args
        .iter()
        .take(2)
        .any(|word| ["get", "query", "is-enabled"].contains(&word.as_str()));
    if !output.status.success() && !check {
        let stderr = String::from_utf8_lossy(&output.stderr);
        println!("     {program}: {}", stderr.trim());
    }
    Ok(output.status.success())
}

fn places_copy(registry: &Path, policies: &Path, state: &Path) -> super::Locations {
    super::Locations {
        registry: registry.to_path_buf(),
        policies: policies.to_path_buf(),
        state: state.to_path_buf(),
    }
}

/// What a previous install left on this machine. Setup keeps all of it and
/// deletes nothing; another folder comes in through an import plan.
fn existing(places: &super::Locations) -> Vec<String> {
    let mut found = Vec::new();
    if !places.registry.is_file() {
        return found;
    }
    found.push(format!("registry {}: kept", places.registry.display()));
    if let Ok(registry) = igris::application::registry::load(&places.registry) {
        if let Some(workspace) = &registry.workspace {
            let root = Path::new(&workspace.path);
            if root.join(igris::domain::space::MARKER).is_file() {
                found.push(format!(
                    "workspace {}: kept; bring another folder in with `igris space import DIR` (a plan first, nothing deleted)",
                    workspace.path
                ));
            }
        }
        if let Some(path) = registry
            .memory
            .as_ref()
            .and_then(|memory| memory.path.as_ref())
            && Path::new(path).is_dir()
        {
            found.push(format!("memory folder {path}: kept"));
        }
    }
    if places.policies.is_dir() {
        found.push(format!("policies {}: kept", places.policies.display()));
    }
    found
}

#[cfg(test)]
mod tests {
    #[test]
    fn setup_lists_this_node_in_the_workspace_once() {
        let dir = std::env::temp_dir().join(format!("igris-setup-node-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let registry = dir.join("registry.toml");
        let root = dir.join("space");
        igris::application::space::init(
            &root,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        igris::application::space_sync::init_repo(&root).expect("repo");
        for args in [
            &["add", "-A"][..],
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-q",
                "-m",
                "s",
            ],
        ] {
            assert!(
                std::process::Command::new("git")
                    .arg("-C")
                    .arg(&root)
                    .args(args)
                    .status()
                    .expect("git")
                    .success()
            );
        }
        std::fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = \"{}\"\n",
                root.display().to_string().replace('\\', "/")
            ),
        )
        .expect("registry");
        let args = vec!["--path".to_owned(), registry.display().to_string()];
        assert_eq!(
            super::node_report(&args, false, false).expect("no identity"),
            "",
            "nothing without a node"
        );
        super::super::node::list_self(&registry, None).unwrap_err();
        crate::node::create_identity_for_tests(&registry);
        let preview = super::node_report(&args, false, false).expect("preview");
        assert!(
            preview.contains("lists this node") && preview.contains("nodes/m.toml"),
            "{preview}"
        );
        assert!(
            !root.join("nodes/m.toml").exists(),
            "a preview writes nothing"
        );
        let applied = super::node_report(&args, true, false).expect("apply");
        assert!(applied.contains("listed"), "{applied}");
        assert!(root.join("nodes/m.toml").exists());
        let again = super::node_report(&args, false, false).expect("again");
        assert!(again.contains("is listed"), "{again}");
        assert_eq!(
            super::node_report(&args, true, true).expect("remove"),
            "",
            "setup --remove leaves the list alone"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn setup_entries_are_described_by_role() {
        let entries: Vec<String> = [
            r#"{"matcher":"*","hooks":[{"type":"command","command":"igris","args":["hook","pre-tool-use","--harness","claude-code"]}]}"#,
            r#"{"hooks":[{"type":"command","command":"igris hook session-start --harness codex"}]}"#,
            r#"{"hooks":[{"type":"command","command":"igris hook observe --harness codex"}]}"#,
            r#"{"hooks":[{"type":"command","command":"igris hook observe --harness codex"}]}"#,
            r#""mcp__igris__igris_node_grant""#,
            r#"{"action":"igris_igris_trust_session","resource":"*","effect":"ask"}"#,
            r#"{"command":"igris","args":["mcp","serve"]}"#,
            r#"{"command":"db-mcp","args":[]}"#,
        ]
        .map(str::to_owned)
        .to_vec();
        assert_eq!(
            describe_text(&entries),
            "policy before each tool, context at session start, session tracking (2 events), Igris's MCP server, node_grant, trust_session ask first, 1 other entry"
        );
        assert_eq!(describe(&[]), "");
        assert_eq!(
            describe(&[serde_json::json!("mcp__igris__igris_node_grant")]),
            "node_grant asks first"
        );
    }

    use super::*;

    #[test]
    fn an_existing_install_is_found_and_kept() {
        let dir = std::env::temp_dir().join(format!("igris-setup-existing-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let space = dir.join("workspace");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        std::fs::create_dir_all(dir.join("policies")).expect("policies");
        let registry = dir.join("registry.toml");
        std::fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"a\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
                space.display()
            ),
        )
        .expect("registry");
        let places = super::super::Locations {
            registry: registry.clone(),
            policies: dir.join("policies"),
            state: dir.join("state"),
        };
        let found = existing(&places);
        let text = found.join("\n");
        assert!(
            text.contains("registry") && text.contains("workspace") && text.contains("policies"),
            "{text}"
        );
        assert!(found.iter().all(|line| line.contains("kept")), "{text}");
        assert!(text.contains("igris space import"), "{text}");
        let fresh = super::super::Locations {
            registry: dir.join("none/registry.toml"),
            policies: dir.join("none/policies"),
            state: dir.join("none/state"),
        };
        assert!(existing(&fresh).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unknown_harnesses_are_refused() {
        let args = ["--harness".to_owned(), "cursor".to_owned()];
        assert!(chosen_harnesses(&args).is_err());
        let alias = ["--harness".to_owned(), "agy".to_owned()];
        assert_eq!(chosen_harnesses(&alias), Ok(vec!["antigravity".to_owned()]));
    }

    #[test]
    fn setup_offers_to_keep_only_the_essential_workspace_files() {
        let fixture = HeadlessFixture::new("slim");
        let space = fixture.0.join("space");
        igris::application::space::init(
            &space,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        let note = space.join("me/notes/plan.md");
        std::fs::create_dir_all(note.parent().expect("parent")).expect("folder");
        std::fs::write(&note, "---\ntype: document\nschema: 1\n---\n# Plan\n").expect("note");
        igris::application::space_sync::sync(&space, "laptop").expect("commit");
        let registry = fixture.0.join("config/registry.toml");
        std::fs::create_dir_all(registry.parent().expect("parent")).expect("folder");
        std::fs::write(
            &registry,
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n",
                space.display()
            ),
        )
        .expect("registry");
        let preview = workspace_report(&fixture.args(&[]), true).expect("preview");
        assert!(
            preview.contains("1 file could stay on the remote until read")
                && preview.contains("igris setup --slim --apply"),
            "{preview}"
        );
        assert!(note.is_file(), "nothing taken out without --slim");
        let slimmed = workspace_report(&fixture.args(&["--slim"]), true).expect("slim");
        assert!(slimmed.contains("1 file left on the remote"), "{slimmed}");
        assert!(!note.exists());
        let after = workspace_report(&fixture.args(&[]), true).expect("after");
        assert!(after.contains("keeps only the essential files"), "{after}");
        // A preview of `--slim` takes nothing out.
        std::fs::remove_dir_all(&space).ok();
    }

    struct HeadlessFixture(PathBuf);

    impl HeadlessFixture {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("igris-headless-plan-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("fixture");
            Self(dir)
        }

        fn args(&self, extra: &[&str]) -> Vec<String> {
            let mut args = vec![
                "--home".to_owned(),
                self.0.join("home").display().to_string(),
                "--path".to_owned(),
                self.0.join("config/registry.toml").display().to_string(),
            ];
            args.extend(extra.iter().map(|arg| (*arg).to_owned()));
            args
        }
    }

    impl Drop for HeadlessFixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn headless_dry_run_plans_registry_node_service_and_pairing_without_harnesses() {
        let fixture = HeadlessFixture::new("default");
        let plan = plan_headless(&fixture.args(&[]), "linux").expect("plan");
        for required in [
            "registry",
            "node identity",
            "127.0.0.1:7843",
            "igris.service",
            "pairing code",
            "loginctl enable-linger $USER",
        ] {
            assert!(plan.contains(required), "missing {required}: {plan}");
        }
        for harness in ["claude-code", "codex", "opencode", "hermes", "antigravity"] {
            assert!(
                !plan.contains(harness),
                "unexpected harness {harness}: {plan}"
            );
        }
        assert!(!fixture.0.join("config/registry.toml").exists());
        assert!(!fixture.0.join("home").exists());
    }

    #[test]
    fn headless_dry_run_names_the_node_after_an_explicit_id() {
        let fixture = HeadlessFixture::new("id");
        let plan = plan_headless(&fixture.args(&["--id", "mini-pc"]), "linux").expect("plan");
        assert!(plan.contains("  node id: mini-pc\n"), "{plan}");
    }

    #[test]
    fn headless_dry_run_says_whose_node_it_becomes() {
        let fixture = HeadlessFixture::new("workspace");
        let plan = plan_headless(
            &fixture.args(&["--workspace", "https://example.com/me/space.git"]),
            "linux",
        )
        .expect("plan");
        assert!(
            plan.contains("workspace: join https://example.com/me/space.git"),
            "{plan}"
        );
        assert!(plan.contains("nodes/"), "{plan}");
        let bare = plan_headless(&fixture.args(&[]), "linux").expect("plan");
        assert!(
            bare.contains("workspace: none") && bare.contains("--workspace URL"),
            "{bare}"
        );
    }

    #[test]
    fn headless_setup_keeps_a_listener_the_node_already_has() {
        let args = |line: &str| line.split(' ').map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(
            headless_listen(&args("--apply"), Some("100.64.0.5:7843")),
            Ok("100.64.0.5:7843".to_owned())
        );
        assert_eq!(
            headless_listen(&args("--listen 10.0.0.2:9000"), Some("100.64.0.5:7843")),
            Ok("10.0.0.2:9000".to_owned())
        );
        assert_eq!(
            headless_listen(&args("--apply"), None),
            Ok("127.0.0.1:7843".to_owned())
        );
        assert!(headless_listen(&args("--listen"), None).is_err());
        assert!(headless_listen(&args("--listen 0.0.0.0:7843"), None).is_err());
        assert!(
            is_loopback("127.0.0.1:7843")
                && is_loopback("[::1]:7843")
                && is_loopback("localhost:1")
        );
        assert!(!is_loopback("100.64.0.5:7843"));
    }

    #[test]
    fn headless_dry_run_honors_an_explicit_peer_listener() {
        let fixture = HeadlessFixture::new("listen");
        let plan =
            plan_headless(&fixture.args(&["--listen", "10.20.30.40:9000"]), "macos").expect("plan");
        assert!(plan.contains("10.20.30.40:9000"), "{plan}");
        assert!(!plan.contains("127.0.0.1:7843"), "{plan}");
        assert!(plan.contains("dev.igris.daemon.plist"), "{plan}");
        assert!(!plan.contains("loginctl enable-linger"), "{plan}");
    }
}
