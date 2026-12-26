//! `igris node`: this node's identity, its peers, and their grants.

use ::daemon::peer;
use ::daemon::peer::Identity;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use igris::adapters::clock;
use igris::application::{node, pending_grants, registry};
use igris::domain::peer::{Capability, Peer, expiry_seconds, is_fingerprint, is_plain_name};
use serde_json::{Value, json};

use crate::{option_value, parse_path};

const CODE_PREFIX: &str = "igris-pair:";
/// How long a session grant lasts when the peer never reports the session's end.
const SESSION_GRANT: &str = "12h";
/// Options that take no value.
const FLAGS: [&str; 5] = ["--replace", "--yes", "--refuse", "--secrets", "--context"];
/// Audit lines `igris node audit` prints by default.
const AUDIT_LINES: usize = 50;

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let identity_dir = Identity::dir(&registry_path)?;
    if let Some(target) = option_value(args, "--on") {
        return on_peer(command, args, &registry_path, &target);
    }
    match command {
        "executors" => {
            for known in &super::harnesses::ALL {
                if let Some(executor) = known.executor.map(|executor| executor()) {
                    let found = igris::adapters::program::find(&executor.program).is_some();
                    println!(
                        "{} ({}): {}",
                        executor.harness,
                        executor.program,
                        if found { "found" } else { "missing" }
                    );
                }
            }
            Ok(())
        }
        "init" => {
            let listen = option_value(args, "--listen");
            let id = option_value(args, "--id");
            if Identity::exists(&identity_dir) {
                println!("identity already exists in {}", identity_dir.display());
            }
            let (id, identity) = initialize(&registry_path, id.as_deref(), listen.as_deref())?;
            println!("node {id}\nfingerprint {}", identity.fingerprint());
            if listen.is_none() {
                println!("no peer listener; set one with `igris node init --listen HOST:PORT`");
            }
            Ok(())
        }
        "show" => {
            let registry = registry::load(&registry_path)?;
            let node = registry
                .node
                .as_ref()
                .ok_or("no node yet; run `igris node init`")?;
            let identity = Identity::load(&identity_dir)?;
            println!("node {}", node.id);
            println!("fingerprint {}", identity.fingerprint());
            println!("listen {}", node.listen.as_deref().unwrap_or("(none)"));
            println!("peers {}", registry.peers.len());
            Ok(())
        }
        "pair" => pair(args, &registry_path, &identity_dir),
        "peers" => {
            let registry = registry::load(&registry_path)?;
            if registry.peers.is_empty() {
                println!("no peers; pair one with `igris node pair`");
            }
            let identity = Identity::load(&identity_dir).ok();
            let now = clock::now();
            for peer in &registry.peers {
                let reach = match &identity {
                    Some(identity) => reachability(identity, peer),
                    None => "unknown (no node identity)".to_owned(),
                };
                println!("{} {} — {reach}", peer.id, peer.address);
                if let Some(identity) = &identity {
                    println!(
                        "  verification code {}",
                        peer::verification_code(&identity.fingerprint(), &peer.fingerprint)
                    );
                }
                if peer.grants.is_empty() {
                    println!("  no grants");
                }
                for grant in &peer.grants {
                    let names: Vec<_> = grant.capabilities.iter().map(|c| c.name()).collect();
                    let until = match &grant.expires {
                        Some(expires) if !grant.active(&now) => format!(" (expired {expires})"),
                        Some(expires) => format!(" (until {expires})"),
                        None => String::new(),
                    };
                    let mut scope = if grant.projects.is_empty() {
                        String::new()
                    } else {
                        format!(" (projects {})", grant.projects.join(", "))
                    };
                    if let Some(session) = &grant.session {
                        scope.push_str(&format!(" (session {session} only)"));
                    }
                    println!(
                        "  {}: {}{scope}{until}",
                        grant.organization,
                        names.join(", ")
                    );
                }
            }
            Ok(())
        }
        "grant" | "revoke" if args.iter().any(|arg| arg == "--secrets") => {
            let state = super::locations(args)?.state;
            super::secret::check_state(&state, &registry_path)?;
            println!("{}", peer_secrets_change(command, args, &state)?);
            Ok(())
        }
        "grant" => {
            let peer = positional(args).ok_or(
                "usage: igris node grant PEER --organization ORG --capability NAME[,NAME] | all [--project ID[,ID]] [--session ID] [--expires 7d]",
            )?;
            let organization =
                option_value(args, "--organization").ok_or("--organization is required")?;
            let capabilities = capabilities(args)?;
            let context = args.iter().any(|arg| arg == "--context");
            if capabilities.is_empty() && context {
                node::set_context(&registry_path, &peer, &organization, true)?;
                println!("{peer} may start tasks for contexts of {organization}");
                return Ok(());
            }
            if capabilities.is_empty() {
                return Err(
                    "--capability is required (context, workspace, tasks, control, shares, all, or admin)"
                        .to_owned(),
                );
            }
            let session = option_value(args, "--session");
            let projects: Vec<String> = option_value(args, "--project")
                .map(|list| list.split(',').map(|name| name.trim().to_owned()).collect())
                .unwrap_or_default();
            admin_rules(&organization, &capabilities, session.as_deref(), &projects)?;
            // A session grant ends with the session; if the peer never
            // says so, after 12 hours unless the person says otherwise.
            let expires = option_value(args, "--expires")
                .or_else(|| session.as_ref().map(|_| SESSION_GRANT.to_owned()))
                .map(|spec| expiry_seconds(&spec, unix_now()).map(clock::format_utc))
                .transpose()?;
            let ends = node::grant(
                &registry_path,
                &peer,
                &node::GrantChange {
                    organization: &organization,
                    capabilities: &capabilities,
                    expires: expires.as_deref(),
                    projects: &projects,
                    shares: &[],
                    session: session.as_deref(),
                },
                &clock::now(),
            )?;
            if context {
                node::set_context(&registry_path, &peer, &organization, true)?;
            }
            let until = ends
                .map(|ends| format!(" (the grant ends {ends})"))
                .unwrap_or_default();
            let only = session
                .map(|session| format!(", for its session {session} only"))
                .unwrap_or_default();
            println!(
                "granted {} to {peer} for {organization}{only}{until}",
                names(&capabilities)
            );
            Ok(())
        }
        "revoke" => {
            let peer = positional(args).ok_or(
                "usage: igris node revoke PEER [--organization ORG] [--capability NAME[,NAME]] | --session ID",
            )?;
            if let Some(session) = option_value(args, "--session") {
                let removed = node::end_session(&registry_path, &peer, &session)?;
                println!("revoked {removed} grant(s) of {peer} for its session {session}");
                return Ok(());
            }
            let organization = option_value(args, "--organization");
            if args.iter().any(|arg| arg == "--context") {
                let organization = organization.ok_or("--organization is required")?;
                node::set_context(&registry_path, &peer, &organization, false)?;
                println!("{peer} no longer starts tasks for contexts of {organization}");
                return Ok(());
            }
            let capabilities = capabilities(args)?;
            node::revoke(
                &registry_path,
                &peer,
                organization.as_deref(),
                &capabilities,
            )?;
            println!("revoked from {peer}");
            Ok(())
        }
        "pending" => {
            let pending = pending_grants::list(&registry_path)?;
            if pending.is_empty() {
                println!("no pending grants");
            }
            for grant in pending {
                let session = grant
                    .session
                    .as_deref()
                    .map(|session| format!(" session={session}"))
                    .unwrap_or_default();
                println!(
                    "{} {} {} {} requested_by={} expires={}{session}",
                    grant.id,
                    grant.peer,
                    grant.organization,
                    names(&grant.capabilities),
                    grant.requested_by,
                    grant.expires
                );
            }
            Ok(())
        }
        "confirm" => {
            let id = positional(args).ok_or("usage: igris node confirm ID [--refuse]")?;
            if args.iter().any(|arg| arg == "--refuse") {
                let pending = pending_grants::refuse(&registry_path, &id)?;
                println!("refused pending grant {id} from {}", pending.requested_by);
                return Ok(());
            }
            confirm_in_terminal(&registry_path, &id)?;
            match pending_grants::confirm(&registry_path, &id)? {
                pending_grants::Decision::Applied(pending) => {
                    let request = format!(
                        "grant {}: {}{}",
                        pending.organization,
                        names(&pending.capabilities),
                        pending
                            .session
                            .as_deref()
                            .map(|session| format!(" (session {session})"))
                            .unwrap_or_default()
                    );
                    peer::audit_change(
                        &identity_dir.join("audit.log"),
                        &pending.peer,
                        &request,
                        &pending.requested_by,
                        "terminal",
                    );
                    println!(
                        "confirmed {id}: granted {} to {}",
                        names(&pending.capabilities),
                        pending.peer
                    );
                }
                pending_grants::Decision::Expired(_) => {
                    return Err(format!("pending grant `{id}` expired; removed it"));
                }
            }
            Ok(())
        }
        "unpair" => {
            let peer = positional(args).ok_or("usage: igris node unpair PEER")?;
            node::unpair(&registry_path, &peer)?;
            println!("unpaired {peer}");
            Ok(())
        }
        "adopt" => {
            let name = option_value(args, "--name");
            let path = match positional(args) {
                Some(peer) => {
                    let registry = registry::load(&registry_path)?;
                    let found = registry
                        .peers
                        .iter()
                        .find(|known| known.id == peer)
                        .ok_or_else(|| {
                            format!("no peer `{peer}`: pair with it first (`igris node pair`)")
                        })?;
                    let root = super::space::root(&registry_path, &[])?;
                    igris::application::nodes::adopt(
                        &root,
                        &found.id,
                        &found.fingerprint,
                        name.as_deref(),
                        &registry.machine.id,
                    )?
                }
                None => list_self(&registry_path, name.as_deref())?,
            };
            println!("listed in the workspace: {path}");
            println!(
                "next: {} shares it with your other machines",
                super::style::current().act("`igris space sync`")
            );
            Ok(())
        }
        "disown" => {
            let peer = positional(args).ok_or("usage: igris node disown PEER")?;
            let registry = registry::load(&registry_path)?;
            let root = super::space::root(&registry_path, &[])?;
            let path = igris::application::nodes::disown(&root, &peer, &registry.machine.id)?;
            println!("removed from the workspace: {path}");
            Ok(())
        }
        "rotate" => rotate(args, &registry_path, &identity_dir),
        "audit" => audit(args, &identity_dir),
        _ => Err(format!(
            "unknown node command `{command}`; use init, show, pair, peers, grant, revoke, pending, confirm, unpair, adopt, disown, rotate, or audit"
        )),
    }
}

/// A node identity for the registry at `registry_path`, in tests.
#[cfg(test)]
pub(crate) fn create_identity_for_tests(registry_path: &std::path::Path) {
    Identity::create(&Identity::dir(registry_path).expect("dir"), "m").expect("identity");
}

/// Whether this machine has a node identity and is listed in the
/// workspace; `None` without an identity or a workspace.
pub(crate) fn self_listed(
    registry_path: &std::path::Path,
) -> Result<Option<(String, bool)>, String> {
    let identity_dir = Identity::dir(registry_path)?;
    if !Identity::exists(&identity_dir) {
        return Ok(None);
    }
    let Ok(root) = super::space::root(registry_path, &[]) else {
        return Ok(None);
    };
    let registry = registry::load(registry_path)?;
    let id = registry
        .node
        .as_ref()
        .map(|node| node.id.clone())
        .unwrap_or_else(|| plain(&registry.machine.id));
    let fingerprint = Identity::load(&identity_dir)?.fingerprint();
    let listed = igris::application::nodes::members(&root)?
        .iter()
        .any(|member| member.fingerprint == fingerprint);
    Ok(Some((id, listed)))
}

/// Lists this node in the workspace's `nodes/` (spec 0022): its id from
/// the registry (else the machine name) and its identity's fingerprint.
pub(crate) fn list_self(
    registry_path: &std::path::Path,
    name: Option<&str>,
) -> Result<String, String> {
    let identity_dir = Identity::dir(registry_path)?;
    if !Identity::exists(&identity_dir) {
        return Err("this machine has no node identity yet: run `igris node init`".to_owned());
    }
    let identity = Identity::load(&identity_dir)?;
    let registry = registry::load(registry_path)?;
    let id = registry
        .node
        .as_ref()
        .map(|node| node.id.clone())
        .unwrap_or_else(|| plain(&registry.machine.id));
    let root = super::space::root(registry_path, &[])?;
    igris::application::nodes::adopt(
        &root,
        &id,
        &identity.fingerprint(),
        name,
        &registry.machine.id,
    )
}

/// Creates the node identity if absent and records its peer listener. The
/// headless setup supplies its loopback default; `node init` leaves it unset
/// unless the owner supplied `--listen`.
fn initialize(
    registry_path: &std::path::Path,
    id_override: Option<&str>,
    listen: Option<&str>,
) -> Result<(String, Identity), String> {
    let identity_dir = Identity::dir(registry_path)?;
    let registry = registry::load(registry_path)?;
    let id = id_override
        .map(str::to_owned)
        .or_else(|| registry.node.as_ref().map(|node| node.id.clone()))
        .unwrap_or_else(|| plain(&registry.machine.id));
    if !is_plain_name(&id) {
        return Err(format!("node id `{id}` must be a plain name; pass --id"));
    }
    let identity = if Identity::exists(&identity_dir) {
        Identity::load(&identity_dir)?
    } else {
        Identity::create(&identity_dir, &id)?
    };
    node::set_node(registry_path, &id, listen)?;
    Ok((id, identity))
}

pub(super) fn initialize_for_headless(
    registry_path: &std::path::Path,
    id: Option<&str>,
    listen: &str,
) -> Result<(String, Identity), String> {
    initialize(registry_path, id, Some(listen))
}

/// The node id and code a new peer should use to pair with this machine.
pub(super) fn pairing_details(registry_path: &std::path::Path) -> Result<(String, String), String> {
    let registry = registry::load(registry_path)?;
    let node = registry
        .node
        .as_ref()
        .ok_or("no node yet; run `igris node init`")?;
    let address = node
        .listen
        .as_deref()
        .ok_or("this node has no listener; run `igris node init --listen HOST:PORT`")?;
    if address.starts_with("0.0.0.0") || address.starts_with("[::]") {
        return Err(format!("{address} is not an address peers can dial"));
    }
    let identity = Identity::of_registry(registry_path)?;
    Ok((
        node.id.clone(),
        encode(
            &node.id,
            address,
            &identity.fingerprint(),
            identity.workspace.as_deref(),
        ),
    ))
}

/// Without a code, prints this node's pairing code. With the other node's
/// code, records it as a peer without grants and prints this node's code
/// for the other side.
fn pair(
    args: &[String],
    registry_path: &std::path::Path,
    identity_dir: &std::path::Path,
) -> Result<(), String> {
    let registry = registry::load(registry_path)?;
    let node = registry
        .node
        .as_ref()
        .ok_or("no node yet; run `igris node init --listen HOST:PORT`")?;
    let _ = identity_dir;
    let identity = Identity::of_registry(registry_path)?;
    let address = option_value(args, "--address")
        .or_else(|| node.listen.clone())
        .ok_or(
            "this node has no listener; run `igris node init --listen HOST:PORT` or pass --address",
        )?;
    if address.starts_with("0.0.0.0") || address.starts_with("[::]") {
        return Err(format!(
            "{address} is not an address peers can dial; pass --address with this machine's address on your network"
        ));
    }
    if let Some(code) = positional(args) {
        let peer = decode(&code)?;
        if peer.fingerprint == identity.fingerprint() {
            return Err("this is this node's own code".to_owned());
        }
        let replace = args.iter().any(|arg| arg == "--replace");
        node::add_peer(registry_path, &peer, replace)?;
        println!(
            "paired with {} at {} ({})",
            peer.id, peer.address, peer.fingerprint
        );
        println!(
            "verification code {} — check that {} shows the same code; if not, run `igris node unpair {}`",
            peer::verification_code(&identity.fingerprint(), &peer.fingerprint),
            peer.id,
            peer.id
        );
        let listed = super::space::root(registry_path, &[])
            .ok()
            .and_then(|root| igris::application::nodes::members(&root).ok())
            .is_some_and(|members| members.iter().any(|m| m.fingerprint == peer.fingerprint));
        let theirs = code_workspace(&code);
        println!(
            "{}",
            pairing_relation(
                &peer.id,
                identity.workspace.as_deref(),
                theirs.as_deref(),
                listed
            )
        );
        let mine = listed && identity.workspace.is_some() && theirs == identity.workspace;
        let granted = registry::load(registry_path)?
            .peer(&peer.id)
            .is_some_and(|known| !known.grants.is_empty());
        if !granted && !mine {
            println!(
                "it has no grants yet: `igris node grant {} --organization ORG --capability ...`",
                peer.id
            );
        }
        println!(
            "\nOn {}, if not done yet, run:\n  igris node pair {}",
            peer.id,
            encode(
                &node.id,
                &address,
                &identity.fingerprint(),
                identity.workspace.as_deref()
            )
        );
    } else {
        println!(
            "Pairing code of {} (give it to the other node, by a channel you trust):",
            node.id
        );
        println!(
            "  {}",
            encode(
                &node.id,
                &address,
                &identity.fingerprint(),
                identity.workspace.as_deref()
            )
        );
        println!("Then run `igris node pair <its code>` here with the code it prints.");
    }
    Ok(())
}

/// Replaces this node's key and certificate. Every peer must pair again.
fn rotate(
    args: &[String],
    registry_path: &std::path::Path,
    identity_dir: &std::path::Path,
) -> Result<(), String> {
    let registry = registry::load(registry_path)?;
    let node = registry
        .node
        .as_ref()
        .ok_or("no node yet; run `igris node init`")?;
    if !args.iter().any(|arg| arg == "--yes") {
        return Err(format!(
            "rotating replaces this node's key: its {} peer(s) refuse it until each pairs again; run `igris node rotate --yes` to go on",
            registry.peers.len()
        ));
    }
    let identity = Identity::rotate(identity_dir, &node.id)?;
    println!(
        "node {} has a new key
fingerprint {}",
        node.id,
        identity.fingerprint()
    );
    println!("restart the daemon if it runs: `igris daemon stop` then `igris daemon start`");
    let Some(address) = option_value(args, "--address").or_else(|| node.listen.clone()) else {
        return Ok(());
    };
    let code = encode(
        &node.id,
        &address,
        &identity.fingerprint(),
        identity.workspace.as_deref(),
    );
    for peer in &registry.peers {
        println!(
            "\nOn {}, run:\n  igris node pair --replace {code}\nverification code {}",
            peer.id,
            peer::verification_code(&identity.fingerprint(), &peer.fingerprint)
        );
    }
    Ok(())
}

/// Prints the last peer requests from the audit log, oldest first.
fn audit(args: &[String], identity_dir: &std::path::Path) -> Result<(), String> {
    let limit = match option_value(args, "--limit") {
        Some(text) => text
            .parse::<usize>()
            .ok()
            .filter(|limit| *limit > 0)
            .ok_or("--limit takes a positive number")?,
        None => AUDIT_LINES,
    };
    let peer_filter = option_value(args, "--peer");
    let mut lines = Vec::new();
    for name in ["audit.log.1", "audit.log"] {
        if let Ok(text) = std::fs::read_to_string(identity_dir.join(name)) {
            lines.extend(text.lines().map(str::to_owned));
        }
    }
    let entries: Vec<String> = lines
        .iter()
        .filter_map(|line| serde_json::from_str::<Value>(line).ok())
        .filter(|entry| {
            peer_filter
                .as_deref()
                .is_none_or(|peer| entry["peer"].as_str() == Some(peer))
        })
        .map(|entry| audit_line(&entry))
        .collect();
    if entries.is_empty() {
        println!("no peer requests recorded");
    }
    for line in &entries[entries.len().saturating_sub(limit)..] {
        println!("{line}");
    }
    Ok(())
}

/// Shows a pending grant and asks the person at the terminal: an agent's
/// shell has no terminal, so it cannot confirm the grant it asked for.
fn confirm_in_terminal(registry_path: &std::path::Path, id: &str) -> Result<(), String> {
    use std::io::IsTerminal;
    let pending = pending_grants::load(registry_path, id)?
        .ok_or_else(|| format!("no pending grant `{id}`"))?;
    if pending.expired(&clock::now()) {
        return Ok(()); // confirm removes it and says so
    }
    if !std::io::stdin().is_terminal() {
        return Err(
            "a person confirms a grant in a terminal: run `igris node confirm` there".to_owned(),
        );
    }
    println!(
        "{} asks to grant {} on {} for {}{}, until {}",
        pending.requested_by,
        names(&pending.capabilities),
        pending.peer,
        pending.organization,
        pending
            .session
            .as_deref()
            .map(|session| format!(" (session {session})"))
            .unwrap_or_default(),
        pending.grant_expires
    );
    if super::prompt::confirm("Grant it?", false)? {
        Ok(())
    } else {
        Err(format!(
            "not granted; `igris node confirm {id} --refuse` removes the request"
        ))
    }
}

fn audit_line(entry: &Value) -> String {
    let mut line = format!(
        "{} {} {} {}",
        entry["time"].as_str().unwrap_or("?"),
        entry["peer"].as_str().unwrap_or("?"),
        entry["status"].as_u64().unwrap_or(0),
        entry["request"].as_str().unwrap_or("?")
    );
    if let Some(by) = entry["requested_by"].as_str() {
        line.push_str(&format!(
            " requested_by={by} confirmed={}",
            entry["confirmed"].as_str().unwrap_or("?")
        ));
    }
    line
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

/// A pairing code: the node's id, address, and key, and the identity of
/// the workspace it follows when it has one (spec 0022; older readers
/// ignore it).
fn encode(id: &str, address: &str, fingerprint: &str, workspace: Option<&str>) -> String {
    let mut payload = json!({"id": id, "address": address, "fingerprint": fingerprint});
    if let Some(workspace) = workspace {
        payload["workspace"] = json!(workspace);
    }
    format!(
        "{CODE_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(payload.to_string())
    )
}

fn decode(code: &str) -> Result<Peer, String> {
    let invalid = || "not an Igris pairing code".to_owned();
    let payload = code.trim().strip_prefix(CODE_PREFIX).ok_or_else(invalid)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).map_err(|_| invalid())?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let field = |name: &str| value[name].as_str().map(str::to_owned).ok_or_else(invalid);
    let peer = Peer {
        id: field("id")?,
        address: field("address")?,
        fingerprint: field("fingerprint")?,
        grants: Vec::new(),
    };
    if !is_plain_name(&peer.id) || !is_fingerprint(&peer.fingerprint) {
        return Err(invalid());
    }
    Ok(peer)
}

/// The workspace identity a pairing code carries, when it is one.
fn code_workspace(code: &str) -> Option<String> {
    let payload = code.trim().strip_prefix(CODE_PREFIX)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).ok()?;
    let value: Value = serde_json::from_slice(&bytes).ok()?;
    let workspace = value["workspace"].as_str()?;
    (workspace.len() >= 40
        && workspace.len() <= 64
        && workspace.chars().all(|c| c.is_ascii_hexdigit()))
    .then(|| workspace.to_owned())
}

/// What pairing tells about whose node `id` is, from this node's
/// workspace identity, the one its code carries, and whether its key is
/// listed in this node's workspace.
fn pairing_relation(id: &str, own: Option<&str>, theirs: Option<&str>, listed: bool) -> String {
    match (own, theirs) {
        (None, _) => format!(
            "this node has no workspace, so {id} counts as another person's node; `igris space start` gives it one"
        ),
        (Some(_), None) => format!(
            "{id} has no workspace yet (or runs an older Igris): another person's node until it follows yours"
        ),
        (Some(own), Some(theirs)) if own != theirs => {
            format!("{id} follows another workspace: another person's node")
        }
        _ if listed => format!("{id} is one of your machines (same workspace): it needs no grant"),
        _ => format!(
            "{id} follows your workspace but is not listed in it: `igris node adopt {id}` makes it one of your machines"
        ),
    }
}

fn reachability(identity: &Identity, peer: &Peer) -> String {
    match peer::request(identity, peer, "GET", "/peer/v1/health", None) {
        Ok((200, body)) => {
            let value: Value = serde_json::from_str(&body).unwrap_or_default();
            let granted = value["grants"].as_array().map(Vec::len).unwrap_or(0);
            if value["relation"] == "mine" {
                return format!(
                    "reachable (node {}, version {}; one of your machines: it holds every capability)",
                    value["node"].as_str().unwrap_or("?"),
                    value["version"].as_str().unwrap_or("?")
                );
            }
            format!(
                "reachable (node {}, version {}; it grants this node {granted} organization(s))",
                value["node"].as_str().unwrap_or("?"),
                value["version"].as_str().unwrap_or("?")
            )
        }
        Ok((status, _)) => format!("answered {status}"),
        Err(error) => format!("unreachable: {error}"),
    }
}

/// `admin` is a node grant, and only admin covers every organization.
fn admin_rules(
    organization: &str,
    capabilities: &[Capability],
    session: Option<&str>,
    projects: &[String],
) -> Result<(), String> {
    let admin = capabilities.contains(&Capability::Admin);
    if admin && session.is_some() {
        return Err("admin is granted to a node, never to one of its sessions".to_owned());
    }
    if admin && !projects.is_empty() {
        return Err("admin covers whole organizations; grant it without --project".to_owned());
    }
    if organization == igris::domain::peer::ADMIN_ALL
        && capabilities
            .iter()
            .any(|capability| *capability != Capability::Admin)
    {
        return Err("--organization all is only for --capability admin".to_owned());
    }
    Ok(())
}

/// `igris node grant|revoke|peers|executors|audit --on PEER`: the same on
/// the peer, through its admin endpoints, when it gave this node `admin`.
fn on_peer(
    command: &str,
    args: &[String],
    registry_path: &std::path::Path,
    target: &str,
) -> Result<(), String> {
    let paths = ::daemon::runtime::Paths::for_registry(registry_path)?;
    let base = format!("/v1/peers/{target}/admin");
    let list = |key: &str| -> Vec<String> {
        option_value(args, key)
            .map(|list| list.split(',').map(|name| name.trim().to_owned()).collect())
            .unwrap_or_default()
    };
    let answer = match command {
        "grant" | "revoke" => {
            let peer = positional(args).ok_or(format!(
                "usage: igris node {command} PEER --organization ORG [--capability NAMES] --on {target}"
            ))?;
            if option_value(args, "--session").is_some() {
                return Err("--session acts on this node only".to_owned());
            }
            let organization =
                option_value(args, "--organization").ok_or("--organization is required")?;
            let mut body = json!({
                "peer": peer,
                "organization": organization,
                "capabilities": list("--capability"),
            });
            if command == "grant" {
                body["projects"] = json!(list("--project"));
                if let Some(expires) = option_value(args, "--expires") {
                    body["expires"] = json!(expires);
                }
            }
            let action = if command == "grant" {
                "grants"
            } else {
                "revoke"
            };
            super::task::send(
                &paths,
                "POST",
                &format!("{base}/{action}"),
                Some(&body.to_string()),
            )?
        }
        "peers" => super::task::send(&paths, "GET", &format!("{base}/grants"), None)?,
        "executors" => super::task::send(&paths, "GET", &format!("{base}/executors"), None)?,
        "secrets" => super::task::send(&paths, "GET", &format!("{base}/secrets"), None)?,
        "audit" => {
            let limit = option_value(args, "--limit").unwrap_or_else(|| AUDIT_LINES.to_string());
            super::task::send(&paths, "GET", &format!("{base}/audit?limit={limit}"), None)?
        }
        _ => {
            return Err(format!(
                "`igris node {command}` acts on this node only; --on works with grant, revoke, peers, executors, secrets, and audit"
            ));
        }
    };
    print!("{}", on_peer_text(command, target, &answer));
    Ok(())
}

/// What a peer's admin endpoint answered, for the terminal.
fn on_peer_text(command: &str, target: &str, answer: &Value) -> String {
    let clean = |value: &Value| igris::domain::task::printable(value.as_str().unwrap_or("?"));
    let mut text = String::new();
    match command {
        "grant" => text.push_str(&format!(
            "on {target}: granted {} to {} for {}\n",
            answer["capabilities"]
                .as_array()
                .map(|names| names.iter().map(&clean).collect::<Vec<_>>().join(", "))
                .unwrap_or_default(),
            clean(&answer["peer"]),
            clean(&answer["organization"])
        )),
        "revoke" => text.push_str(&format!(
            "on {target}: revoked from {} for {}\n",
            clean(&answer["peer"]),
            clean(&answer["organization"])
        )),
        "peers" => {
            for peer in answer["peers"].as_array().into_iter().flatten() {
                text.push_str(&format!(
                    "{} {}\n",
                    clean(&peer["id"]),
                    clean(&peer["address"])
                ));
                for grant in peer["grants"].as_array().into_iter().flatten() {
                    let names: Vec<String> = grant["capabilities"]
                        .as_array()
                        .into_iter()
                        .flatten()
                        .map(&clean)
                        .collect();
                    text.push_str(&format!(
                        "  {}: {}\n",
                        clean(&grant["organization"]),
                        names.join(", ")
                    ));
                }
            }
        }
        "secrets" => {
            let missing = answer["missing"].as_array().cloned().unwrap_or_default();
            if missing.is_empty() {
                text.push_str(&format!("{target} lacks no secret you administer\n"));
            }
            for secret in &missing {
                text.push_str(&format!(
                    "{target} lacks {} ({}): set it there with `igris secret set {}`\n",
                    clean(&secret["id"]),
                    clean(&secret["scope"]),
                    clean(&secret["id"])
                ));
            }
        }
        "executors" => {
            for executor in answer["executors"].as_array().into_iter().flatten() {
                text.push_str(&format!(
                    "{} ({}): {}\n",
                    clean(&executor["harness"]),
                    clean(&executor["program"]),
                    if executor["found"] == true {
                        "found"
                    } else {
                        "missing"
                    }
                ));
            }
        }
        _ => {
            for entry in answer["entries"].as_array().into_iter().flatten() {
                text.push_str(&igris::domain::task::printable(&audit_line(entry)));
                text.push('\n');
            }
        }
    }
    text
}

fn capabilities(args: &[String]) -> Result<Vec<Capability>, String> {
    let Some(list) = option_value(args, "--capability") else {
        return Ok(Vec::new());
    };
    if list == "all" {
        return Ok(Capability::ALL.to_vec());
    }
    list.split(',')
        .map(|name| Capability::parse(name.trim()))
        .collect()
}

fn names(capabilities: &[Capability]) -> String {
    capabilities
        .iter()
        .map(|c| c.name())
        .collect::<Vec<_>>()
        .join(", ")
}

/// The first argument that is neither an option nor an option's value.
/// `node grant PEER --secrets --project ID[,ID]` and `node revoke PEER
/// --secrets`: whether tasks another person's node asks for here receive
/// this node's secrets (spec 0022). One of your machines always does.
fn peer_secrets_change(
    command: &str,
    args: &[String],
    state: &std::path::Path,
) -> Result<String, String> {
    let peer = positional(args).ok_or(
        "usage: igris node grant PEER --secrets --project ID[,ID] | igris node revoke PEER --secrets",
    )?;
    if command == "revoke" {
        return Ok(if igris::application::peer_secrets::revoke(state, &peer)? {
            format!("tasks {peer} asks for here no longer receive this node's secrets")
        } else {
            format!("{peer} had no secrets allowed here")
        });
    }
    let projects: Vec<String> = option_value(args, "--project")
        .map(|list| {
            list.split(',')
                .map(|name| name.trim().to_owned())
                .filter(|name| !name.is_empty())
                .collect()
        })
        .unwrap_or_default();
    igris::application::peer_secrets::allow(state, &peer, &projects)?;
    Ok(format!(
        "tasks {peer} asks for here on {} now receive this node's secrets for them (it still needs the tasks grant)",
        projects.join(", ")
    ))
}

fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
        } else if FLAGS.contains(&arg.as_str()) {
            continue;
        } else if arg.starts_with("--") {
            skip = true;
        } else {
            return Some(arg.clone());
        }
    }
    None
}

/// A machine name made usable as a node id.
fn plain(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn admin_is_a_node_grant_and_alone_covers_every_organization() {
        let admin = [Capability::Admin];
        assert!(admin_rules("all", &admin, None, &[]).is_ok());
        assert!(admin_rules("acme", &admin, None, &["billing".to_owned()]).is_err());
        assert!(admin_rules("acme", &[Capability::Admin, Capability::Tasks], None, &[]).is_ok());
        assert!(admin_rules("all", &[Capability::Admin, Capability::Tasks], None, &[]).is_err());
        assert!(admin_rules("acme", &admin, Some("t-20261224-100000-codex-3f2a"), &[]).is_err());
        assert!(
            admin_rules(
                "acme",
                &[Capability::Tasks],
                Some("t-20261224-100000-codex-3f2a"),
                &[]
            )
            .is_ok()
        );
    }

    #[test]
    fn a_peers_answer_reaches_the_terminal_without_control_characters() {
        let answer =
            json!({"executors":[{"harness":"codex\u{1b}[2J","program":"codex","found":true}]});
        let text = on_peer_text("executors", "cloud", &answer);
        assert!(!text.contains('\u{1b}'), "{text:?}");
        assert!(text.contains("found"), "{text}");
    }

    #[test]
    fn a_pairing_code_round_trips_and_rejects_garbage() {
        let fingerprint = format!("sha256:{}", "ab".repeat(32));
        let code = encode("cloud-1", "100.64.0.9:7843", &fingerprint, None);
        let peer = decode(&code).expect("decode");
        assert_eq!(
            (peer.id.as_str(), peer.address.as_str()),
            ("cloud-1", "100.64.0.9:7843")
        );
        assert_eq!(peer.fingerprint, fingerprint);
        assert!(peer.grants.is_empty());
        assert!(decode("igris-pair:%%%").is_err());
        assert!(decode(&encode("../x", "a:1", &fingerprint, None)).is_err());
        assert!(decode(&encode("x", "a:1", "sha256:short", None)).is_err());
    }

    #[test]
    fn a_pairing_code_carries_the_workspace_identity_when_there_is_one() {
        let fingerprint = format!("sha256:{}", "ab".repeat(32));
        let root = "c".repeat(40);
        let code = encode("cloud-1", "a:1", &fingerprint, Some(&root));
        assert_eq!(
            decode(&code).expect("decode").id,
            "cloud-1",
            "older readers ignore it"
        );
        assert_eq!(code_workspace(&code).as_deref(), Some(root.as_str()));
        assert_eq!(
            code_workspace(&encode("x", "a:1", &fingerprint, None)),
            None
        );
        assert_eq!(
            code_workspace(&encode("x", "a:1", &fingerprint, Some("not hex!"))),
            None
        );
    }

    #[test]
    fn pairing_says_whose_node_it_is() {
        let (own, other) = ("a".repeat(40), "b".repeat(40));
        assert!(
            pairing_relation("vps", Some(&own), Some(&own), true).contains("one of your machines")
        );
        let unlisted = pairing_relation("vps", Some(&own), Some(&own), false);
        assert!(unlisted.contains("igris node adopt vps"), "{unlisted}");
        assert!(
            pairing_relation("vps", Some(&own), Some(&other), true)
                .contains("another person's node")
        );
        assert!(pairing_relation("vps", Some(&own), None, false).contains("has no workspace"));
        assert!(
            pairing_relation("vps", None, Some(&other), false)
                .contains("this node has no workspace")
        );
    }

    #[test]
    fn flags_take_no_value() {
        let args: Vec<String> = ["--replace", "igris-pair:x", "--address", "a:1"]
            .map(str::to_owned)
            .to_vec();
        assert_eq!(positional(&args).as_deref(), Some("igris-pair:x"));
    }

    #[test]
    fn secrets_for_a_foreign_node_are_allowed_per_project_and_revoked_whole() {
        let state = scratch_node("peer-secrets").join("state");
        let words = |list: &[&str]| {
            list.iter()
                .map(|word| (*word).to_owned())
                .collect::<Vec<_>>()
        };
        let refused = peer_secrets_change("grant", &words(&["--secrets", "vps"]), &state)
            .expect_err("projects required");
        assert!(refused.contains("--project"), "{refused}");
        let said = peer_secrets_change(
            "grant",
            &words(&["--secrets", "vps", "--project", "app, web"]),
            &state,
        )
        .expect("allowed");
        assert!(said.contains("vps") && said.contains("app, web"), "{said}");
        assert!(igris::application::peer_secrets::allows(
            &state, "vps", "web"
        ));
        let said =
            peer_secrets_change("revoke", &words(&["vps", "--secrets"]), &state).expect("revoked");
        assert!(said.contains("no longer"), "{said}");
        assert!(!igris::application::peer_secrets::allows(
            &state, "vps", "app"
        ));
        let said =
            peer_secrets_change("revoke", &words(&["vps", "--secrets"]), &state).expect("nothing");
        assert!(said.contains("had no"), "{said}");
    }

    #[test]
    fn machine_names_become_node_ids() {
        assert_eq!(plain("DESKTOP-ABC 1"), "desktop-abc-1");
    }

    fn scratch_node(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("igris-cli-pending-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        std::fs::write(
            dir.join("registry.toml"),
            format!(
                "schema_version = 1\n[machine]\nid = \"m\"\nos = \"windows\"\n\
                 [control_plane]\nremote = \"r\"\nrevision = \"main\"\n\
                 [[peers]]\nid = \"cloud-1\"\naddress = \"127.0.0.1:7843\"\n\
                 fingerprint = \"sha256:{}\"\n",
                "ab".repeat(32)
            ),
        )
        .expect("registry");
        dir
    }

    fn write_pending(dir: &std::path::Path, id: &str, expires: &str) {
        let folder = dir.join("pending-grants");
        std::fs::create_dir_all(&folder).expect("pending folder");
        std::fs::write(
            folder.join(format!("{id}.json")),
            json!({
                "id": id,
                "peer": "cloud-1",
                "organization": "Gurren",
                "capabilities": ["context", "workspace"],
                "projects": [],
                "session": null,
                "grant_expires": "2027-01-01T00:00:00Z",
                "requested_by": "mcp:codex",
                "created": "2026-12-24T10:00:00Z",
                "expires": expires
            })
            .to_string(),
        )
        .expect("pending grant");
    }

    fn with_workspace(dir: &std::path::Path) -> std::path::PathBuf {
        let root = dir.join("space");
        igris::application::space::init(
            &root,
            igris::domain::space::WorkspaceKind::Personal,
            "Doni",
        )
        .expect("init");
        igris::application::space_sync::init_repo(&root).expect("repo");
        let git = |args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(&root)
                .args(args)
                .status()
                .expect("git");
            assert!(status.success(), "{args:?}");
        };
        git(&["add", "-A"]);
        git(&[
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit",
            "-q",
            "-m",
            "start",
        ]);
        let registry = dir.join("registry.toml");
        let text = std::fs::read_to_string(&registry).expect("registry");
        std::fs::write(
            &registry,
            format!(
                "{text}\n[workspace]\npath = \"{}\"\n",
                root.display().to_string().replace('\\', "/")
            ),
        )
        .expect("registry");
        root
    }

    #[test]
    fn adopt_lists_a_paired_peer_or_this_node_and_disown_takes_it_out() {
        let dir = scratch_node("adopt");
        let root = with_workspace(&dir);
        let path = |more: &[&str]| {
            let mut args: Vec<String> = more.iter().map(|arg| arg.to_string()).collect();
            args.extend([
                "--path".to_owned(),
                dir.join("registry.toml").display().to_string(),
            ]);
            args
        };
        run("adopt", &path(&["cloud-1", "--name", "Cloud"])).expect("adopt peer");
        let listed = std::fs::read_to_string(root.join("nodes/cloud-1.toml")).expect("listed");
        assert!(
            listed.contains(&"ab".repeat(32)) && listed.contains("Cloud"),
            "{listed}"
        );
        assert!(
            run("adopt", &path(&["nobody"]))
                .unwrap_err()
                .contains("pair")
        );
        assert!(
            run("adopt", &path(&[])).unwrap_err().contains("node init"),
            "no identity yet"
        );
        let identity = Identity::create(
            &Identity::dir(&dir.join("registry.toml")).expect("dir"),
            "m",
        )
        .expect("identity");
        run("adopt", &path(&[])).expect("adopt this node");
        let own = std::fs::read_to_string(root.join("nodes/m.toml")).expect("own entry");
        assert!(own.contains(&identity.fingerprint()), "{own}");
        run("disown", &path(&["cloud-1"])).expect("disown");
        assert!(!root.join("nodes/cloud-1.toml").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn context_tasks_are_granted_and_revoked_on_their_own() {
        let dir = scratch_node("context");
        let path = dir.join("registry.toml").display().to_string();
        let run = |words: &[&str]| {
            let mut args: Vec<String> = std::iter::once("node")
                .chain(words.iter().copied())
                .map(str::to_owned)
                .collect();
            args.extend(["--path".to_owned(), path.clone()]);
            crate::dispatch(&args)
        };
        let context = |dir: &std::path::Path| {
            registry::load(&dir.join("registry.toml"))
                .expect("registry")
                .peer("cloud-1")
                .expect("peer")
                .grants
                .iter()
                .any(|grant| grant.context)
        };
        run(&[
            "grant",
            "cloud-1",
            "--organization",
            "acme",
            "--capability",
            "context",
        ])
        .expect("grant");
        let refused = run(&["grant", "cloud-1", "--organization", "acme", "--context"])
            .expect_err("no tasks grant");
        assert!(refused.contains("grant `tasks` first"), "{refused}");
        assert!(
            run(&["grant", "cloud-1", "--context"]).is_err(),
            "--organization is required"
        );
        run(&[
            "grant",
            "cloud-1",
            "--organization",
            "acme",
            "--capability",
            "tasks",
            "--context",
        ])
        .expect("tasks with context");
        assert!(context(&dir));
        run(&["revoke", "cloud-1", "--organization", "acme", "--context"]).expect("revoke");
        assert!(!context(&dir));
        let registry = registry::load(&dir.join("registry.toml")).expect("registry");
        assert!(
            !registry.peer("cloud-1").expect("peer").grants.is_empty(),
            "the grant stays, without its context tasks"
        );
        run(&["grant", "cloud-1", "--organization", "acme", "--context"]).expect("on its own");
        assert!(context(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn confirm_without_a_terminal_grants_nothing() {
        let dir = scratch_node("confirm");
        let path = dir.join("registry.toml").display().to_string();
        let future = clock::format_utc(unix_now() + 600);
        write_pending(&dir, "a1b2c3d4", &future);

        crate::dispatch(&[
            "node".into(),
            "pending".into(),
            "--path".into(),
            path.clone(),
        ])
        .expect("pending");
        let refused = crate::dispatch(&[
            "node".into(),
            "confirm".into(),
            "a1b2c3d4".into(),
            "--path".into(),
            path.clone(),
        ])
        .expect_err("tests have no terminal, like an agent's shell");
        assert!(refused.contains("in a terminal"), "{refused}");

        let registry = registry::load(&dir.join("registry.toml")).expect("registry");
        assert!(registry.peer("cloud-1").expect("peer").grants.is_empty());
        assert!(
            dir.join("pending-grants/a1b2c3d4.json").exists(),
            "still pending"
        );
        let entry = json!({"time": "t", "peer": "cloud-1", "request": "grant", "requested_by": "mcp:codex", "confirmed": "terminal"});
        let line = audit_line(&entry);
        assert!(
            line.contains("requested_by=mcp:codex confirmed=terminal"),
            "{line}"
        );
    }

    #[test]
    fn an_expired_pending_grant_is_refused_and_deleted() {
        let dir = scratch_node("expired");
        let path = dir.join("registry.toml").display().to_string();
        write_pending(&dir, "a1b2c3d4", "2020-01-01T00:00:00Z");

        let result = crate::dispatch(&[
            "node".into(),
            "confirm".into(),
            "a1b2c3d4".into(),
            "--path".into(),
            path,
        ]);
        assert!(result.is_err(), "an expired pending grant was applied");
        assert!(!dir.join("pending-grants/a1b2c3d4.json").exists());
        let registry = registry::load(&dir.join("registry.toml")).expect("registry");
        assert!(registry.peer("cloud-1").expect("peer").grants.is_empty());
    }

    #[test]
    fn confirm_refuse_deletes_without_granting() {
        let dir = scratch_node("refuse");
        let path = dir.join("registry.toml").display().to_string();
        let future = clock::format_utc(unix_now() + 600);
        write_pending(&dir, "a1b2c3d4", &future);

        crate::dispatch(&[
            "node".into(),
            "confirm".into(),
            "a1b2c3d4".into(),
            "--refuse".into(),
            "--path".into(),
            path,
        ])
        .expect("refuse");
        assert!(!dir.join("pending-grants/a1b2c3d4.json").exists());
        let registry = registry::load(&dir.join("registry.toml")).expect("registry");
        assert!(registry.peer("cloud-1").expect("peer").grants.is_empty());
    }
}
