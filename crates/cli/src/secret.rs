//! `igris secret set|list|remove`: secrets a person gives Igris on this
//! machine (spec 0012). A value is read without being shown and never
//! printed.

use igris::adapters::keystore;
use igris::application::{registry, secrets};
use std::io::{IsTerminal, Read};

use super::{option_value, parse_path};

const USAGE: &str = "usage: igris secret set ID [--scope SCOPE] [--env NAME] [--description TEXT] [--stdin] | secret set ID --kind ssh-key [--scope SCOPE] [--description TEXT] [--stdin | --generate] | secret list [--json] | secret remove ID [--description] | secret run [--project ID | --context ID] -- COMMAND ARGS...";

pub(super) fn run(command: &str, args: &[String]) -> Result<(), String> {
    // What follows `--` is the command `secret run` launches.
    let split = args.iter().position(|arg| arg == "--");
    let (args, launched) = match split {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &args[args.len()..]),
    };
    let registry_path = parse_path(args)?;
    let root = super::space::root(&registry_path, args)?;
    let state = super::locations(args)?.state;
    check_state(&state, &registry_path)?;
    let os = keystore::Os::for_registry(&registry_path);
    let machine = registry::load_if_exists(&registry_path)
        .ok()
        .flatten()
        .map(|registry| registry.machine.id)
        .unwrap_or_else(|| "machine".to_owned());
    match command {
        "set" => {
            let id = positional(args).ok_or(USAGE)?;
            let wanted = secrets::Description {
                id: id.clone(),
                scope: option_value(args, "--scope"),
                env: option_value(args, "--env"),
                description: option_value(args, "--description"),
                kind: option_value(args, "--kind"),
            };
            let generate = args.iter().any(|arg| arg == "--generate");
            let value = if generate {
                if wanted.kind.as_deref() != Some(secrets::SSH_KEY) {
                    return Err("--generate makes an ssh key: add --kind ssh-key".to_owned());
                }
                generate_key(&state, &id, std::slice::from_ref(&root))?
            } else {
                read_value(args.iter().any(|arg| arg == "--stdin"), &id)?
            };
            let set = secrets::set(&root, &state, &os, &wanted, &value, &machine)?;
            match set.store {
                secrets::Kept::Os => println!("`{id}` is kept by this system's credential store"),
                secrets::Kept::File => println!(
                    "`{id}` is kept in a file of this machine's state, readable only by you: this system offers no credential store here"
                ),
            }
            if let Some(path) = set.described {
                println!("described in the workspace (no value): {path}");
            }
            if let Some(public) = secrets::public_key(&state, &id)? {
                let fingerprint = igris::domain::ssh::fingerprint(&public)?;
                println!(
                    "public key ({fingerprint}); add it to the server's ~/.ssh/authorized_keys:"
                );
                println!("{public} igris:{id}");
            }
            Ok(())
        }
        "list" => {
            let listed = secrets::list(&root, &state, &os)?;
            if args.iter().any(|arg| arg == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&listed).map_err(|error| error.to_string())?
                );
                return Ok(());
            }
            if listed.is_empty() {
                println!(
                    "the workspace describes no secret yet: `igris secret set ID --scope SCOPE --env NAME`"
                );
            }
            for secret in &listed {
                let state = match secret.state {
                    secrets::State::Present => "present",
                    secrets::State::Missing => "missing on this machine",
                    secrets::State::FileStore => "present, in the file store",
                };
                let given = match (&secret.kind, &secret.env) {
                    (Some(kind), _) => match &secret.fingerprint {
                        Some(fingerprint) => format!("{kind} {fingerprint}"),
                        None => kind.clone(),
                    },
                    (None, Some(env)) => env.clone(),
                    (None, None) => "(no variable)".to_owned(),
                };
                println!("{}  {}  {given}  {state}", secret.id, secret.scope);
            }
            Ok(())
        }
        "remove" => {
            let id = positional(args).ok_or(USAGE)?;
            let description = args.iter().any(|arg| arg == "--description");
            secrets::remove(&root, &state, &os, &id, description, &machine)?;
            println!("the value of `{id}` is deleted on this machine");
            if description {
                println!("its description is removed from the workspace");
            }
            Ok(())
        }
        "run" => {
            let program = launched.first().ok_or(USAGE)?;
            let project = project(&registry_path, args)?;
            let gift = secrets::for_project(&root, &state, &os, &project)?;
            for note in &gift.notes {
                eprintln!("igris: not given: {note}");
            }
            let code = launch(program, &launched[1..], &gift.given, &[], true)?;
            if code != 0 {
                std::process::exit(code);
            }
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    }
}

/// The place `secret run` works for: `--project`, `--context` (spec 0027
/// C2), the project of the Igris task this runs in (`IGRIS_PROJECT`), or
/// the project or context folder containing the current folder. Never a
/// guess.
fn project(
    registry_path: &std::path::Path,
    args: &[String],
) -> Result<igris::domain::registry::Project, String> {
    project_here(registry_path, args)?.ok_or_else(|| {
        "this folder is in no registered project and no context folder of the workspace: name one with --project ID or --context ID".to_owned()
    })
}

/// The place `mcp run` starts a server for, as for `secret run`, or none
/// when the current folder is in no project or context folder and none is
/// named.
pub(super) fn project_here(
    registry_path: &std::path::Path,
    args: &[String],
) -> Result<Option<igris::domain::registry::Project>, String> {
    let variable = |name: &str| std::env::var(name).ok().filter(|value| !value.is_empty());
    if let Some(place) = kit_place(variable) {
        // A kit works in its caller's place, which the daemon names; the
        // kit guard refuses `--project` and `--context`.
        let Some((named, context)) = place else {
            return Ok(None);
        };
        let registry = registry::load(registry_path)?;
        let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
        return place_for(&registry, named, context, &cwd);
    }
    if let Some(own) = super::context::task_context(variable) {
        // A context task receives only its context's secrets and servers.
        let flag = option_value(args, "--context");
        if option_value(args, "--project").is_some() || flag.as_ref().is_some_and(|id| *id != own) {
            return Err(format!(
                "this task works for context `{own}`: it receives only that context's secrets and servers"
            ));
        }
        let registry = registry::load(registry_path)?;
        let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
        return place_for(&registry, None, Some(own), &cwd);
    }
    let named = chosen(
        option_value(args, "--project"),
        std::env::var("IGRIS_TASK_ID")
            .ok()
            .filter(|id| !id.is_empty()),
        std::env::var("IGRIS_PROJECT")
            .ok()
            .filter(|id| !id.is_empty()),
    )?;
    let context = option_value(args, "--context");
    let Some(registry) = registry::load_if_exists(registry_path)? else {
        return match (named, context) {
            (Some(id), _) => Err(format!("no project `{id}`: there is no registry")),
            (None, Some(id)) => Err(format!("no context `{id}`: there is no registry")),
            (None, None) => Ok(None),
        };
    };
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    place_for(&registry, named, context, &cwd)
}

/// Inside a kit (`IGRIS_KIT`), the place its call works in, as the daemon
/// names it in `IGRIS_KIT_PLACE`: a project or a context, or none. `None`
/// outside a kit.
#[allow(clippy::type_complexity)]
fn kit_place(
    variable: impl Fn(&str) -> Option<String>,
) -> Option<Option<(Option<String>, Option<String>)>> {
    variable("IGRIS_KIT")?;
    let place = variable("IGRIS_KIT_PLACE");
    Some(
        match place.as_deref().and_then(|place| place.split_once(':')) {
            Some(("project", id)) => Some((Some(id.to_owned()), None)),
            Some(("context", id)) => Some((None, Some(id.to_owned()))),
            _ => None,
        },
    )
}

/// The place for a named project, a named context, or else the folder
/// `cwd`: a registered checkout first, then a context folder of the
/// workspace.
fn place_for(
    registry: &igris::domain::registry::Registry,
    project: Option<String>,
    context: Option<String>,
    cwd: &std::path::Path,
) -> Result<Option<igris::domain::registry::Project>, String> {
    use igris::application::context::{context_place, context_place_named};
    match (project, context) {
        (Some(_), Some(_)) => Err("name a project or a context, not both".to_owned()),
        (Some(id), None) => registry
            .projects
            .iter()
            .find(|project| project.id == id)
            .cloned()
            .map(Some)
            .ok_or_else(|| format!("no project `{id}` in the registry")),
        (None, Some(id)) => registry
            .space_root()
            .map(|space| context_place_named(space, &id))
            .transpose()?
            .flatten()
            .map(Some)
            .ok_or_else(|| {
                format!("no context `{id}` with its own folder under contexts/ or organizations/ in the workspace")
            }),
        (None, None) => {
            if let Some(project) = registry.project_containing(&cwd.display().to_string()) {
                return Ok(Some(project.clone()));
            }
            match registry.space_root() {
                Some(space) => context_place(space, cwd),
                None => Ok(None),
            }
        }
    }
}

/// Starts `program` with the standard streams inherited and `env` added,
/// contained so it ends with Igris; returns its exit code. Igris is not in
/// its data path.
pub(super) fn launch_inherited(
    program: &str,
    args: &[String],
    env: &[(String, String)],
) -> Result<i32, String> {
    use std::process::{Command, Stdio};
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    for (name, value) in env {
        command.env(name, value);
    }
    process_tree::prepare(&mut command);
    let mut signals = process_tree::Signals::install()?;
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start `{program}`: {error}"))?;
    let tree = process_tree::ProcessTree::contain(&mut child)?;
    signals.activate(&tree);
    let status = child
        .wait()
        .map_err(|error| format!("`{program}` did not finish: {error}"))?;
    drop(tree);
    drop(signals);
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return Ok(128 + signal);
        }
    }
    Ok(status.code().unwrap_or(1))
}

/// The project named for `secret run`. Inside an Igris task it is the
/// task's own project: another one is refused, so a task's agent does not
/// reach the secrets of a scope it was not launched for by mistake. (Igris
/// is no sandbox: a process of the same user can still read the store.)
fn chosen(
    flag: Option<String>,
    task: Option<String>,
    task_project: Option<String>,
) -> Result<Option<String>, String> {
    match (task, task_project, flag) {
        (Some(task), Some(own), Some(other)) if other != own => Err(format!(
            "task {task} works for project `{own}`: it receives only that project's secrets, not `{other}`'s"
        )),
        (Some(_), Some(own), _) => Ok(Some(own)),
        (_, own, flag) => Ok(flag.or(own)),
    }
}

/// Runs `program` with the secrets' variables, passing its output on with
/// every value replaced by `[secret ID]`; answers its exit code.
/// Runs `program` with `given` as variables, its output relayed with
/// those values and `hidden` ones redacted; with `piped` false (a person's
/// terminal session) its output goes straight to the terminal.
pub(super) fn launch(
    program: &str,
    args: &[String],
    given: &[secrets::Given],
    hidden: &[(String, String)],
    piped: bool,
) -> Result<i32, String> {
    use std::process::{Command, Stdio};
    let output = || {
        if piped {
            Stdio::piped()
        } else {
            Stdio::inherit()
        }
    };
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::inherit())
        .stdout(output())
        .stderr(output());
    for secret in given {
        command.env(&secret.env, &secret.value);
    }
    process_tree::prepare(&mut command);
    let mut signals = process_tree::Signals::install()?;
    let mut child = command
        .spawn()
        .map_err(|error| format!("cannot start `{program}`: {error}"))?;
    let mut tree = process_tree::ProcessTree::contain(&mut child)?;
    signals.activate(&tree);

    let pairs = redacted(given, hidden);
    let redactor = std::sync::Arc::new(igris::domain::redact::Redactor::new(&pairs));
    let (relay_tx, relay_rx) = std::sync::mpsc::channel();
    let out = child.stdout.take().map(|pipe| {
        let redactor = redactor.clone();
        let relay_tx = relay_tx.clone();
        std::thread::spawn(move || {
            let result = relay(pipe, std::io::stdout(), &redactor);
            if let Err(error) = &result {
                let _ = relay_tx.send(error.to_string());
            }
            result
        })
    });
    let err = child.stderr.take().map(|pipe| {
        let redactor = redactor.clone();
        let relay_tx = relay_tx.clone();
        std::thread::spawn(move || {
            let result = relay(pipe, std::io::stderr(), &redactor);
            if let Err(error) = &result {
                let _ = relay_tx.send(error.to_string());
            }
            result
        })
    });
    drop(relay_tx);

    let mut relay_error = None;
    let status = loop {
        while let Ok(error) = relay_rx.try_recv() {
            relay_error.get_or_insert(error);
            tree.terminate();
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(std::time::Duration::from_millis(10)),
            Err(error) => return Err(format!("`{program}` did not finish: {error}")),
        }
    };
    drop(tree);
    for handle in [out, err].into_iter().flatten() {
        match handle.join() {
            Ok(Ok(())) => {}
            Ok(Err(error)) => {
                relay_error.get_or_insert_with(|| error.to_string());
            }
            Err(_) => {
                relay_error.get_or_insert_with(|| "output relay thread panicked".to_owned());
            }
        }
    }
    drop(signals);
    if let Some(error) = relay_error {
        return Err(format!("cannot relay `{program}` output: {error}"));
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        if let Some(signal) = status.signal() {
            return Ok(128 + signal);
        }
    }
    Ok(status.code().unwrap_or(1))
}

/// The values `launch` redacts: the secrets given and the hidden ones.
fn redacted(given: &[secrets::Given], hidden: &[(String, String)]) -> Vec<(String, String)> {
    given
        .iter()
        .map(|secret| (secret.id.clone(), secret.value.clone()))
        .chain(hidden.iter().cloned())
        .collect()
}

/// Copies `from` to `to` through the redactor, chunk by chunk, keeping
/// UTF-8 characters whole; bytes that are not UTF-8 are shown replaced.
fn relay(
    mut from: impl Read,
    mut to: impl std::io::Write,
    redactor: &igris::domain::redact::Redactor,
) -> std::io::Result<()> {
    let mut stream = redactor.stream();
    let mut pending: Vec<u8> = Vec::new();
    let mut buffer = [0u8; 8192];
    loop {
        let read = match from.read(&mut buffer) {
            Ok(0) => break,
            Ok(read) => read,
            Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(error) => return Err(error),
        };
        pending.extend_from_slice(&buffer[..read]);
        let text = igris::domain::redact::take_utf8(&mut pending);
        to.write_all(stream.push(&text).as_bytes())?;
        to.flush()?;
    }
    let rest = String::from_utf8_lossy(&pending).into_owned();
    let mut tail = stream.push(&rest);
    tail.push_str(&stream.finish());
    to.write_all(tail.as_bytes())?;
    to.flush()
}

#[cfg(windows)]
mod process_tree {
    use std::os::windows::io::AsRawHandle;
    use std::os::windows::process::CommandExt;
    use std::process::{Child, Command};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Console::{
        CTRL_BREAK_EVENT, CTRL_C_EVENT, SetConsoleCtrlHandler,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, TH32CS_SNAPTHREAD, THREADENTRY32, Thread32First, Thread32Next,
    };
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };
    use windows_sys::Win32::System::Threading::{
        CREATE_SUSPENDED, OpenThread, ResumeThread, THREAD_SUSPEND_RESUME,
    };

    pub fn prepare(command: &mut Command) {
        command.creation_flags(CREATE_SUSPENDED);
    }

    pub struct Signals;

    impl Signals {
        pub fn install() -> Result<Self, String> {
            // SAFETY: a static handler that ignores console Ctrl+C and Ctrl+Break
            // for this process while the launched child remains in the console.
            let installed = unsafe { SetConsoleCtrlHandler(Some(control_handler), 1) };
            if installed == 0 {
                return Err(format!(
                    "cannot handle console control events: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(Self)
        }

        pub fn activate(&mut self, _tree: &ProcessTree) {}
    }

    unsafe extern "system" fn control_handler(event: u32) -> i32 {
        i32::from(event == CTRL_C_EVENT || event == CTRL_BREAK_EVENT)
    }

    impl Drop for Signals {
        fn drop(&mut self) {
            // SAFETY: removes the same static handler installed above.
            unsafe {
                SetConsoleCtrlHandler(Some(control_handler), 0);
            }
        }
    }

    pub struct ProcessTree(HANDLE);

    impl ProcessTree {
        pub fn contain(child: &mut Child) -> Result<Self, String> {
            // SAFETY: Win32 calls operate on the newly-created job and child handles.
            unsafe {
                let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
                if job.is_null() {
                    let error = std::io::Error::last_os_error();
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("cannot create a job object: {error}"));
                }
                let tree = Self(job);
                let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
                limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let set = SetInformationJobObject(
                    job,
                    JobObjectExtendedLimitInformation,
                    (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
                if set == 0 || AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) == 0 {
                    let error = std::io::Error::last_os_error();
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("cannot contain the child process tree: {error}"));
                }
                if let Err(error) = resume_initial_thread(child.id()) {
                    TerminateJobObject(job, 1);
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(format!("cannot resume the contained child: {error}"));
                }
                Ok(tree)
            }
        }

        pub fn terminate(&mut self) {
            // SAFETY: the job handle remains open until this value is dropped.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    fn resume_initial_thread(process_id: u32) -> std::io::Result<()> {
        // The child was created suspended, so its primary thread is the only
        // thread it can have. Assigning the process to the job before resuming
        // closes the otherwise-uncontained child-spawn race.
        unsafe {
            let snapshot = CreateToolhelp32Snapshot(TH32CS_SNAPTHREAD, 0);
            if snapshot == INVALID_HANDLE_VALUE {
                return Err(std::io::Error::last_os_error());
            }
            let mut entry: THREADENTRY32 = std::mem::zeroed();
            entry.dwSize = std::mem::size_of::<THREADENTRY32>() as u32;
            let mut found = false;
            let mut failure = None;
            if Thread32First(snapshot, &mut entry) != 0 {
                loop {
                    if entry.th32OwnerProcessID == process_id {
                        found = true;
                        let thread = OpenThread(THREAD_SUSPEND_RESUME, 0, entry.th32ThreadID);
                        if thread.is_null() {
                            failure = Some(std::io::Error::last_os_error());
                            break;
                        }
                        loop {
                            let previous = ResumeThread(thread);
                            if previous == u32::MAX {
                                failure = Some(std::io::Error::last_os_error());
                                break;
                            }
                            if previous <= 1 {
                                break;
                            }
                        }
                        CloseHandle(thread);
                        break;
                    }
                    if Thread32Next(snapshot, &mut entry) == 0 {
                        break;
                    }
                }
            }
            CloseHandle(snapshot);
            if let Some(error) = failure {
                return Err(error);
            }
            if !found {
                return Err(std::io::Error::other(
                    "the suspended child thread was not found",
                ));
            }
            Ok(())
        }
    }

    impl Drop for ProcessTree {
        fn drop(&mut self) {
            // Closing the job kills every process it contains.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(unix)]
mod process_tree {
    use std::process::{Child, Command};
    use std::sync::atomic::{AtomicI32, AtomicUsize, Ordering};

    static ACTIVE_GROUP: AtomicI32 = AtomicI32::new(0);
    static PENDING_SIGNALS: AtomicUsize = AtomicUsize::new(0);
    const SIGNALS: [libc::c_int; 4] = [libc::SIGINT, libc::SIGTERM, libc::SIGHUP, libc::SIGQUIT];

    pub fn prepare(command: &mut Command) {
        use std::os::unix::process::CommandExt;
        command.process_group(0);
    }

    pub struct Signals(Vec<(libc::c_int, libc::sigaction)>);

    impl Signals {
        pub fn install() -> Result<Self, String> {
            ACTIVE_GROUP.store(0, Ordering::SeqCst);
            PENDING_SIGNALS.store(0, Ordering::SeqCst);
            let mut old = Vec::new();
            for signal in SIGNALS {
                // SAFETY: sigaction is initialized before registration and each old
                // handler is retained so it can be restored when launch finishes.
                unsafe {
                    let mut action: libc::sigaction = std::mem::zeroed();
                    action.sa_sigaction =
                        forward_signal as extern "C" fn(libc::c_int) as libc::sighandler_t;
                    action.sa_flags = 0;
                    libc::sigemptyset(&mut action.sa_mask);
                    let mut previous: libc::sigaction = std::mem::zeroed();
                    if libc::sigaction(signal, &action, &mut previous) != 0 {
                        for (installed, previous) in old.drain(..) {
                            libc::sigaction(installed, &previous, std::ptr::null_mut());
                        }
                        return Err(format!(
                            "cannot forward signals: {}",
                            std::io::Error::last_os_error()
                        ));
                    }
                    old.push((signal, previous));
                }
            }
            Ok(Self(old))
        }

        pub fn activate(&mut self, tree: &ProcessTree) {
            ACTIVE_GROUP.store(tree.pgid, Ordering::SeqCst);
            let pending = PENDING_SIGNALS.swap(0, Ordering::SeqCst);
            for signal in SIGNALS {
                if pending & signal_bit(signal) != 0 {
                    // SAFETY: forwards a queued signal to this launch's process group.
                    unsafe {
                        libc::kill(-tree.pgid, signal);
                    }
                }
            }
        }
    }

    impl Drop for Signals {
        fn drop(&mut self) {
            ACTIVE_GROUP.store(0, Ordering::SeqCst);
            for (signal, previous) in self.0.drain(..) {
                // SAFETY: restores the disposition saved when the launch began.
                unsafe {
                    libc::sigaction(signal, &previous, std::ptr::null_mut());
                }
            }
        }
    }

    fn signal_bit(signal: libc::c_int) -> usize {
        1usize << signal as usize
    }

    extern "C" fn forward_signal(signal: libc::c_int) {
        let group = ACTIVE_GROUP.load(Ordering::SeqCst);
        if group != 0 {
            // SAFETY: kill is async-signal-safe and targets only this child group.
            unsafe {
                libc::kill(-group, signal);
            }
            return;
        }
        let bit = signal_bit(signal);
        PENDING_SIGNALS.fetch_or(bit, Ordering::SeqCst);
        let group = ACTIVE_GROUP.load(Ordering::SeqCst);
        if group != 0 && PENDING_SIGNALS.fetch_and(!bit, Ordering::SeqCst) & bit != 0 {
            // SAFETY: closes the race where activation overlaps signal delivery.
            unsafe {
                libc::kill(-group, signal);
            }
        }
    }

    pub struct ProcessTree {
        pgid: libc::pid_t,
        terminated: bool,
    }

    impl ProcessTree {
        pub fn contain(child: &mut Child) -> Result<Self, String> {
            let pgid = match libc::pid_t::try_from(child.id()) {
                Ok(pgid) => pgid,
                Err(error) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Err(error.to_string());
                }
            };
            Ok(Self {
                pgid,
                terminated: false,
            })
        }

        pub fn terminate(&mut self) {
            if self.terminated {
                return;
            }
            self.terminated = true;
            // SAFETY: signals the process group created for this launch.
            let term_sent = unsafe { libc::kill(-self.pgid, libc::SIGTERM) } == 0;
            if term_sent {
                std::thread::sleep(std::time::Duration::from_millis(100));
                // Do not signal a group that has already disappeared.
                // SAFETY: probes and then kills only this launch's process group.
                let remains = unsafe { libc::kill(-self.pgid, 0) } == 0
                    || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
                if remains {
                    unsafe {
                        libc::kill(-self.pgid, libc::SIGKILL);
                    }
                }
            }
        }
    }

    impl Drop for ProcessTree {
        fn drop(&mut self) {
            self.terminate();
        }
    }
}

/// The value, typed without being shown or read from standard input; never
/// from an argument, which shells keep in their history.
/// A new ed25519 key from the system's `ssh-keygen`, made in a folder of
/// this machine's state only the user reads, which is removed at once.
fn generate_key(
    state: &std::path::Path,
    id: &str,
    untrusted: &[std::path::PathBuf],
) -> Result<String, String> {
    let program = igris::adapters::program::find_trusted("ssh-keygen", untrusted)
        .ok_or("--generate uses the system's ssh-keygen, which is not on PATH (outside the workspace and your projects)")?;
    let dir = state
        .join("secrets")
        .join(format!(".generate-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)
        .map_err(|error| format!("cannot create {}: {error}", dir.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|error| error.to_string())?;
    }
    let file = dir.join("key");
    let made = std::process::Command::new(program)
        .args(["-q", "-t", "ed25519", "-N", "", "-C"])
        .arg(format!("igris:{id}"))
        .arg("-f")
        .arg(&file)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .output();
    let private = std::fs::read_to_string(&file);
    let _ = std::fs::remove_dir_all(&dir);
    let made = made.map_err(|error| format!("cannot run ssh-keygen: {error}"))?;
    if !made.status.success() {
        return Err(format!(
            "ssh-keygen failed: {}",
            String::from_utf8_lossy(&made.stderr).trim()
        ));
    }
    private.map_err(|error| format!("ssh-keygen wrote no key: {error}"))
}

fn read_value(from_stdin: bool, id: &str) -> Result<String, String> {
    if from_stdin {
        let mut value = String::new();
        std::io::stdin()
            .take(secrets::VALUE_LIMIT as u64 + 3)
            .read_to_string(&mut value)
            .map_err(|error| format!("cannot read the value: {error}"))?;
        // One line ending closes the value; anything longer is refused,
        // never cut.
        let value = value
            .strip_suffix("\r\n")
            .or_else(|| value.strip_suffix('\n'))
            .unwrap_or(&value);
        if value.len() > secrets::VALUE_LIMIT {
            return Err(format!(
                "the value is longer than {} bytes",
                secrets::VALUE_LIMIT
            ));
        }
        return Ok(value.to_owned());
    }
    if !std::io::stdin().is_terminal() {
        return Err(
            "type the value in a terminal, or pass it on standard input with --stdin".to_owned(),
        );
    }
    rpassword::prompt_password(format!("value of {id} (not shown): "))
        .map_err(|error| format!("cannot read the value: {error}"))
}

/// Refuses a `--state` that does not reach the running daemon: a secret set
/// in another state folder would never be given to its tasks.
pub(super) fn check_state(
    state: &std::path::Path,
    registry_path: &std::path::Path,
) -> Result<(), String> {
    let paths = ::daemon::runtime::Paths::for_registry(registry_path)?;
    let ::daemon::lifecycle::Status::Running(info) = ::daemon::lifecycle::status(&paths)? else {
        return Ok(());
    };
    let Some(daemon_state) = info.state_dir else {
        return Ok(());
    };
    if !same_folder(state, &daemon_state) {
        return Err(format!(
            "the running daemon uses state folder {} (pid {}), but this command would use {}; pass --state {} or restart the daemon",
            daemon_state.display(),
            info.pid,
            state.display(),
            daemon_state.display()
        ));
    }
    Ok(())
}

fn same_folder(a: &std::path::Path, b: &std::path::Path) -> bool {
    if let (Ok(left), Ok(right)) = (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        return left == right;
    }
    std::path::absolute(a).ok() == std::path::absolute(b).ok()
}

/// The first argument that is neither an option nor an option's value.
fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        if matches!(
            arg.as_str(),
            "--scope"
                | "--env"
                | "--description"
                | "--kind"
                | "--path"
                | "--dir"
                | "--state"
                | "--policies"
        ) {
            skip = true;
            continue;
        }
        if !arg.starts_with("--") {
            return Some(arg.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{check_state, chosen, generate_key, place_for, positional};
    use ::daemon::runtime::{Info, Paths};

    #[test]
    fn a_generated_key_is_an_ed25519_key_left_nowhere_on_disk() {
        if igris::adapters::program::find_trusted("ssh-keygen", &[]).is_none() {
            eprintln!("no ssh-keygen here: skipped");
            return;
        }
        let state = std::env::temp_dir().join(format!("igris-cli-keygen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&state);
        let private = generate_key(&state, "mail.ssh", &[]).expect("generated");
        let public = igris::domain::ssh::public_key(&private).expect("an OpenSSH key");
        assert!(public.line.starts_with("ssh-ed25519 "), "{}", public.line);
        let left: Vec<_> = walk(&state);
        assert!(left.is_empty(), "files left behind: {left:?}");
        let _ = std::fs::remove_dir_all(&state);
    }

    fn walk(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        entries
            .flatten()
            .flat_map(|entry| {
                let path = entry.path();
                if path.is_dir() {
                    walk(&path)
                } else {
                    vec![path]
                }
            })
            .collect()
    }

    #[test]
    fn inside_a_task_only_its_own_project_is_served() {
        let some = |text: &str| Some(text.to_owned());
        assert!(chosen(some("acme-site"), some("t1"), some("billing")).is_err());
        assert_eq!(
            chosen(None, some("t1"), some("billing")),
            Ok(some("billing"))
        );
        assert_eq!(
            chosen(some("billing"), some("t1"), some("billing")),
            Ok(some("billing"))
        );
        assert_eq!(
            chosen(some("site"), None, some("billing")),
            Ok(some("site"))
        );
        assert_eq!(chosen(None, None, None), Ok(None));
    }

    #[test]
    fn the_id_is_never_an_option_s_value() {
        let args: Vec<String> = ["--scope", "organization:acme", "acme.coolify", "--env", "X"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(positional(&args).as_deref(), Some("acme.coolify"));
        let key: Vec<String> = ["--kind", "ssh-key", "--generate", "mail.ssh"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(positional(&key).as_deref(), Some("mail.ssh"));
    }

    #[test]
    fn a_kit_works_in_the_place_its_caller_names() {
        let env = |pairs: &'static [(&'static str, &'static str)]| {
            move |name: &str| {
                pairs
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.to_string())
            }
        };
        assert_eq!(
            super::kit_place(env(&[("IGRIS_KIT_PLACE", "project:app")])),
            None
        );
        assert_eq!(
            super::kit_place(env(&[
                ("IGRIS_KIT", "mailer"),
                ("IGRIS_KIT_PLACE", "project:app")
            ])),
            Some(Some((Some("app".to_owned()), None)))
        );
        assert_eq!(
            super::kit_place(env(&[
                ("IGRIS_KIT", "mailer"),
                ("IGRIS_KIT_PLACE", "context:acme")
            ])),
            Some(Some((None, Some("acme".to_owned()))))
        );
        assert_eq!(
            super::kit_place(env(&[("IGRIS_KIT", "mailer")])),
            Some(None),
            "no place named: none, never the folder's"
        );
    }

    #[test]
    fn a_hidden_value_is_redacted_like_a_given_one() {
        let given = [marker_secret("TOKEN", std::path::Path::new("t0ken-value"))];
        let hidden = [("mail.ssh".to_owned(), "private-key".to_owned())];
        assert_eq!(
            super::redacted(&given, &hidden),
            [
                ("TOKEN".to_owned(), "t0ken-value".to_owned()),
                ("mail.ssh".to_owned(), "private-key".to_owned())
            ]
        );
    }

    fn test_path(name: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!("igris-secret-run-{name}-{}", std::process::id()))
    }

    fn marker_secret(name: &str, path: &std::path::Path) -> igris::application::secrets::Given {
        igris::application::secrets::Given {
            id: name.to_owned(),
            env: name.to_owned(),
            value: path.display().to_string(),
        }
    }

    #[test]
    fn launch_kills_a_grandchild_before_returning() {
        let marker = test_path("grandchild-marker");
        let _ = std::fs::remove_file(&marker);
        let executable = std::env::current_exe().unwrap();
        let args = [
            "--exact".to_owned(),
            "secret::tests::tree_test_child".to_owned(),
            "--nocapture".to_owned(),
        ];
        let given = [marker_secret("IGRIS_TREE_MARKER", &marker)];

        assert_eq!(
            super::launch(executable.to_str().unwrap(), &args, &given, &[], true).unwrap(),
            0
        );
        std::thread::sleep(std::time::Duration::from_millis(900));
        assert!(!marker.exists(), "grandchild survived launch");
        let _ = std::fs::remove_file(marker);
    }

    // This test child must exit without waiting so the parent can verify cleanup.
    #[allow(clippy::zombie_processes)]
    #[test]
    fn tree_test_child() {
        let Ok(marker) = std::env::var("IGRIS_TREE_MARKER") else {
            return;
        };
        let executable = std::env::current_exe().unwrap();
        std::process::Command::new(executable)
            .args([
                "--exact",
                "secret::tests::tree_test_grandchild",
                "--nocapture",
            ])
            .env("IGRIS_TREE_MARKER", marker)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
    }

    #[test]
    fn tree_test_grandchild() {
        let Ok(marker) = std::env::var("IGRIS_TREE_MARKER") else {
            return;
        };
        std::thread::sleep(std::time::Duration::from_millis(600));
        std::fs::write(marker, "survived").unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn sigterm_ends_the_child_process_group() {
        let pid_file = test_path("sleep-pids");
        let _ = std::fs::remove_file(&pid_file);
        let executable = std::env::current_exe().unwrap();
        let mut parent = std::process::Command::new(executable)
            .args(["--exact", "secret::tests::signal_test_child", "--nocapture"])
            .env("IGRIS_SIGNAL_PIDS", &pid_file)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        let pids = loop {
            if let Ok(contents) = std::fs::read_to_string(&pid_file) {
                let pids: Vec<u32> = contents
                    .lines()
                    .filter_map(|line| line.parse().ok())
                    .collect();
                if pids.len() == 2 {
                    break pids;
                }
            }
            assert!(
                std::time::Instant::now() < deadline,
                "child sleeps did not start"
            );
            std::thread::sleep(std::time::Duration::from_millis(10));
        };
        assert!(
            std::process::Command::new("kill")
                .args(["-TERM", &parent.id().to_string()])
                .status()
                .unwrap()
                .success()
        );
        let status = parent.wait().unwrap();
        let survivors: Vec<u32> = pids
            .iter()
            .copied()
            .filter(|pid| {
                std::process::Command::new("kill")
                    .args(["-0", &pid.to_string()])
                    .status()
                    .is_ok_and(|status| status.success())
            })
            .collect();
        for pid in &survivors {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", &pid.to_string()])
                .status();
        }
        let _ = std::fs::remove_file(pid_file);
        assert_eq!(status.code(), Some(128 + 15));
        assert!(
            survivors.is_empty(),
            "sleep processes survived: {survivors:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn signal_test_child() {
        let Ok(pid_file) = std::env::var("IGRIS_SIGNAL_PIDS") else {
            return;
        };
        let shell =
            format!("sleep 30 & echo $! >> '{pid_file}'; sleep 30 & echo $! >> '{pid_file}'; wait");
        let code = super::launch("sh", &["-c".to_owned(), shell], &[], &[], true).unwrap();
        std::process::exit(code);
    }

    #[test]
    fn a_state_different_from_the_running_daemon_is_refused() {
        use std::io::{Read, Write};
        use std::net::TcpListener;
        use std::time::Duration;

        let dir = std::env::temp_dir().join(format!(
            "igris-secret-state-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
        let port = listener.local_addr().expect("addr").port();
        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let Ok((mut stream, _)) = listener.accept() else {
                    break;
                };
                let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request);
                let _ = stream.write_all(
                    b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\nConnection: close\r\n\r\n{\"status\":\"ok\"}",
                );
            }
        });
        let registry = dir.join("registry.toml");
        let paths = Paths::for_registry(&registry).expect("paths");
        let daemon_state = dir.join("daemon-state");
        ::daemon::runtime::write(
            &paths,
            &Info {
                pid: std::process::id(),
                port,
                version: "0.1.0".into(),
                started: "t".into(),
                peer_address: None,
                state_dir: Some(daemon_state.clone()),
                policies_dir: Some(dir.join("daemon-policies")),
            },
            "token",
        )
        .expect("runtime");
        let error = check_state(&dir.join("cli-state"), &registry).expect_err("different state");
        assert!(
            error.contains("running daemon uses state folder"),
            "{error}"
        );
        assert!(
            error.contains(&daemon_state.display().to_string()),
            "{error}"
        );
        check_state(&daemon_state, &registry).expect("matching state");
        server.join().expect("join");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_place_is_a_named_project_a_named_context_or_the_folder_s() {
        use igris::domain::space::WorkspaceKind;
        use std::fs;
        let dir =
            std::env::temp_dir().join(format!("igris-cli-secret-place-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let space = dir.join("space");
        igris::application::space::init(&space, WorkspaceKind::Personal, "Doni").expect("init");
        let folder = space.join("contexts/acme");
        fs::create_dir_all(folder.join("notes")).expect("folder");
        fs::write(
            folder.join("context.toml"),
            "type = \"context\"\nschema = 1\nid = \"acme\"\nkind = \"client\"\n",
        )
        .expect("context");
        igris::application::space::check(&space).expect("check");
        let checkout = dir.join("app");
        let registry_file = dir.join("registry.toml");
        fs::write(&registry_file, format!(
            "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n[control_plane]\nremote = \"r\"\nrevision = \"main\"\n[workspace]\npath = '{}'\n[[projects]]\nid = \"app\"\norganization = \"acme\"\nremote = \"r\"\nrevision = \"main\"\npath = '{}'\n",
            space.display(),
            checkout.display()
        ))
        .expect("registry file");
        let registry = igris::application::registry::load(&registry_file).expect("registry");
        let some = |id: &str| Some(id.to_owned());
        let at = |cwd: &std::path::Path| place_for(&registry, None, None, cwd).expect("place");
        assert_eq!(at(&checkout).expect("checkout").id, "app");
        let here = at(&folder.join("notes")).expect("context folder");
        assert!(igris::application::context::is_context_place(&here));
        assert_eq!(here.organization, "acme");
        assert!(at(&dir).is_none());
        let named = place_for(&registry, None, some("acme"), &dir)
            .expect("named")
            .expect("acme");
        assert_eq!(named.organization, "acme");
        assert!(place_for(&registry, None, some("nobody"), &dir).is_err());
        assert!(
            place_for(&registry, some("app"), some("acme"), &dir).is_err(),
            "exclusive"
        );
        assert_eq!(
            place_for(&registry, some("app"), None, &folder)
                .expect("project")
                .expect("app")
                .id,
            "app"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
