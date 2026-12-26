//! `igris org`: organization sharing (spec 0008 §9). On the organization's
//! node: `init`, `invite`, `requests`, `approve`, `refuse`, `revoke`. On a
//! contributor's machine: `join`, `request`, `shares`, and `accept-mcp`.

use ::daemon::peer::{self, Identity};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use igris::adapters::clock;
use igris::application::project_files::{self, Node};
use igris::application::{node, org, registry};
use igris::domain::peer::{Capability, Peer, expiry_seconds, is_fingerprint, is_plain_name};
use igris::domain::task::printable;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

use super::{option_value, parse_path};

const CODE_PREFIX: &str = "igris-invite:";

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let state = org::state_dir(&registry_path);
    match command {
        "init" => {
            let id = option_value(args, "--id").ok_or("org init needs --id ORGANIZATION")?;
            let registry = registry::load(&registry_path)?;
            registry
                .workspace
                .as_ref()
                .ok_or("attach the organization workspace first: `igris space init --kind organization` or `igris space attach DIR`")?;
            let listen = registry
                .node
                .as_ref()
                .and_then(|node| node.listen.clone())
                .ok_or("this node needs a listener: `igris node init --listen HOST:PORT`")?;
            org::open(&state, &id)?;
            println!("this node serves organization `{id}` on {listen} and accepts join requests");
            println!("invite a contributor with `igris org invite --project ID`");
            Ok(())
        }
        "invite" => invite(&registry_path, &state, args),
        "requests" => {
            let waiting = org::requests(&state)?;
            if waiting.is_empty() {
                println!("no join request waiting");
            }
            for request in &waiting {
                println!(
                    "{} ({}) for project {} — {} at {}, verification code {}",
                    request.node,
                    request.person,
                    request.project,
                    request.time,
                    if request.address.is_empty() {
                        "no listener"
                    } else {
                        &request.address
                    },
                    own_fingerprint(&registry_path)
                        .map(|mine| peer::verification_code(&mine, &request.fingerprint))
                        .unwrap_or_else(|_| "?".to_owned())
                );
            }
            if !waiting.is_empty() {
                println!(
                    "approve one with `igris org approve NODE [--share IDS] [--grant-expires 90d]`, or `igris org refuse NODE`"
                );
            }
            Ok(())
        }
        "approve" => {
            let node_id = positional(args).ok_or("org approve needs the requesting node's id")?;
            let request = org::take_request(&state, &node_id)?;
            let shares = list(args, "--share");
            let expires = expiry(args, "--grant-expires")?;
            if let Err(message) = org::admit(
                &registry_path,
                &request,
                &shares,
                expires.as_deref(),
                &clock::now(),
            ) {
                org::record_request(&state, request)?;
                return Err(message);
            }
            println!(
                "{} may now receive {} of `{}` for {}",
                request.node,
                if shares.is_empty() {
                    "every share".to_owned()
                } else {
                    format!("the shares {}", shares.join(", "))
                },
                request.organization,
                request.project
            );
            Ok(())
        }
        "refuse" => {
            let node_id = positional(args).ok_or("org refuse needs the requesting node's id")?;
            let request = org::take_request(&state, &node_id)?;
            println!("request from {} refused", request.node);
            Ok(())
        }
        "revoke" => {
            let node_id = positional(args).ok_or("org revoke needs the contributor's node id")?;
            let organization = org::serving(&state).ok_or("this node serves no organization")?;
            node::revoke(
                &registry_path,
                &node_id,
                Some(&organization),
                &[Capability::Shares],
            )?;
            println!(
                "{node_id} no longer receives shares of `{organization}`; it applies at its next request"
            );
            Ok(())
        }
        "join" => join(&registry_path, args),
        "request" => request(&registry_path, args),
        "accept-mcp" => accept_mcp(&registry_path, args),
        "shares" => {
            let dir = match positional(args) {
                Some(dir) => PathBuf::from(dir),
                None => std::env::current_dir().map_err(|error| error.to_string())?,
            };
            match peer::organization_shares(&registry_path, &dir) {
                None => println!(
                    "this checkout names no organization node you accepted (see `igris project check`)"
                ),
                Some(shares) => {
                    // The organization's node wrote these: no control
                    // characters reach the terminal.
                    if let Some(note) = &shares.note {
                        println!("{}", printable(&format!("{}: {note}", shares.organization)));
                    }
                    for item in &shares.items {
                        println!(
                            "{}",
                            printable(&format!(
                                "{} — {} ({} bytes)",
                                item.label,
                                item.path,
                                item.text.len()
                            ))
                        );
                    }
                }
            }
            Ok(())
        }
        _ => Err(format!(
            "unknown org command `{command}`; use init, invite, requests, approve, refuse, revoke, join, request, shares, or accept-mcp"
        )),
    }
}

/// `igris org accept-mcp ID`: a person accepts, in a terminal, this
/// version of an MCP server the organization shares with the checkout
/// here, after seeing what it runs and the secrets it needs (spec 0029
/// O2). Their own secrets are given to it, never the organization's.
fn accept_mcp(registry_path: &Path, args: &[String]) -> Result<(), String> {
    use std::io::IsTerminal;
    let id = positional(args).ok_or("org accept-mcp needs the server's id")?;
    let cwd = std::env::current_dir().map_err(|error| error.to_string())?;
    let checkout = super::context::locate(registry_path, &cwd)?
        .map(|(_, project, _)| PathBuf::from(project.path))
        .ok_or("run it in a checkout of a registered project")?;
    let offers = match peer::server_offers(registry_path, &checkout) {
        None => {
            return Err(
                "this checkout names no organization node you accepted (see `igris project check`)"
                    .to_owned(),
            );
        }
        Some(Err(note)) => return Err(note),
        Some(Ok(offers)) => offers,
    };
    let organization = offers.organization.clone();
    let server = offers
        .servers
        .iter()
        .find(|server| server.id == id)
        .ok_or_else(|| format!("{organization} shares no mcp server `{id}` with this checkout"))?;
    let held = match super::space::root(registry_path, args) {
        Ok(root) => {
            let state = super::locations(args)?.state;
            let os = igris::adapters::keystore::Os::for_registry(registry_path);
            igris::application::mcp::held_for(&root, &state, &os, &organization)?
        }
        Err(_) => Vec::new(),
    };
    let lines = igris::application::mcp::shared_lines(server, &organization, &held)?;
    if !std::io::stdin().is_terminal() {
        return Err(format!(
            "a person accepts a shared mcp server in a terminal: run `igris org accept-mcp {id}` there"
        ));
    }
    // The organization's node wrote the declaration: no control
    // characters reach the terminal.
    for line in &lines {
        println!("{}", printable(line));
    }
    if !offers.live {
        println!("the node did not answer: this is the last version it offered");
    }
    if !super::prompt::confirm(
        &format!("Run this version of `{id}` in this checkout?"),
        false,
    )? {
        println!("not accepted");
        return Ok(());
    }
    igris::application::kits::accept(
        &igris::application::mcp::accepted_path(registry_path),
        &checkout,
        &id,
        &server.digest,
    )?;
    println!("accepted: `igris setup --apply` adds it to this checkout's harness files");
    Ok(())
}

/// `igris org invite --project IDS [--share IDS] [--expires 7d] [--uses N] [--grant-expires 90d]`.
fn invite(registry_path: &Path, state: &Path, args: &[String]) -> Result<(), String> {
    let organization =
        org::serving(state).ok_or("this node serves no organization: `igris org init --id ORG`")?;
    let projects = list(args, "--project");
    if projects.is_empty() {
        return Err("org invite needs --project ID[,ID]".to_owned());
    }
    let uses = match option_value(args, "--uses") {
        Some(text) => text
            .parse::<u32>()
            .ok()
            .filter(|uses| *uses > 0)
            .ok_or("--uses takes a positive number")?,
        None => 1,
    };
    let expires =
        expiry(args, "--expires")?.or(Some(clock::format_utc(expiry_seconds("7d", unix_now())?)));
    let registry = registry::load(registry_path)?;
    let node = registry
        .node
        .as_ref()
        .ok_or("no node yet: `igris node init --listen HOST:PORT`")?;
    let address = option_value(args, "--address")
        .or_else(|| node.listen.clone())
        .ok_or("this node has no listener")?;
    if address.starts_with("0.0.0.0") || address.starts_with("[::]") {
        return Err(format!(
            "{address} is not an address contributors can dial; pass --address with the address they reach"
        ));
    }
    let token = ::daemon::runtime::new_token()?;
    let id = token[..8].to_owned();
    org::invite(
        state,
        org::Invitation {
            id: id.clone(),
            token_sha256: org::token_hash(&token),
            organization: organization.clone(),
            projects: projects.clone(),
            shares: list(args, "--share"),
            expires: expires.clone(),
            uses,
            grant_expires: expiry(args, "--grant-expires")?,
        },
    )?;
    let payload = json!({
        "organization": organization,
        "node": node.id,
        "address": address,
        "fingerprint": own_fingerprint(registry_path)?,
        "projects": projects,
        "token": token,
    });
    println!(
        "Invitation {id} to {organization} for {} ({uses} use(s), until {}). Give it by a channel you trust:",
        projects.join(", "),
        expires.as_deref().unwrap_or("no end")
    );
    println!(
        "  {CODE_PREFIX}{}",
        URL_SAFE_NO_PAD.encode(payload.to_string())
    );
    println!("The contributor runs `igris org join <code>`.");
    Ok(())
}

/// `igris org join CODE [--project ID] [--name NAME] [--address HOST:PORT]`:
/// pins the organization's node, accepts it, and sends the join request.
fn join(registry_path: &Path, args: &[String]) -> Result<(), String> {
    let code = positional(args).ok_or("org join needs the invitation code")?;
    let invitation = decode(&code)?;
    let project = match option_value(args, "--project") {
        Some(project) => project,
        None if invitation.projects.len() == 1 => invitation.projects[0].clone(),
        None => {
            return Err(format!(
                "the invitation covers {}; choose one with --project",
                invitation.projects.join(", ")
            ));
        }
    };
    let registry = registry::load(registry_path)?;
    let node_id = registry
        .node
        .as_ref()
        .map(|node| node.id.clone())
        .ok_or("this machine has no node yet: `igris node init` (a listener is not needed)")?;
    let identity = Identity::of_registry(registry_path)?;
    let organization_node = Node {
        id: invitation.node.clone(),
        address: invitation.address.clone(),
        fingerprint: Some(invitation.fingerprint.clone()),
    };
    project_files::remember(
        &project_files::nodes_path(registry_path),
        &organization_node,
        true,
    )?;
    let person = option_value(args, "--name").unwrap_or_else(|| registry.machine.id.clone());
    let body = json!({
        "node": node_id,
        "address": option_value(args, "--address").unwrap_or_default(),
        "person": person,
        "project": project,
        "invitation": invitation.token,
    });
    let target = Peer {
        id: invitation.node.clone(),
        address: invitation.address.clone(),
        fingerprint: invitation.fingerprint.clone(),
        grants: Vec::new(),
    };
    let (status, answer) = peer::request(
        &identity,
        &target,
        "POST",
        "/peer/v1/join",
        Some(&body.to_string()),
    )?;
    let value: Value = serde_json::from_str(&answer).unwrap_or_default();
    match status {
        200 => println!(
            "joined `{}` for {project}; its shares reach the context package of a checkout whose .igris/ names node `{}`",
            invitation.organization, invitation.node
        ),
        202 => println!(
            "request sent to `{}`: {}",
            invitation.organization,
            printable(value["note"].as_str().unwrap_or("an admin approves it"))
        ),
        _ => {
            return Err(format!(
                "the organization's node answered {status}: {}",
                printable(value["error"].as_str().unwrap_or(&answer))
            ));
        }
    }
    println!(
        "verification code {} — the admin sees the same in `igris org requests`",
        peer::verification_code(&identity.fingerprint(), &invitation.fingerprint)
    );
    println!(
        "a checkout without it: `igris project init --organization {} --node {} --address {}`",
        invitation.organization, invitation.node, invitation.address
    );
    Ok(())
}

/// `igris org request [DIR] [--name NAME] [--address HOST:PORT]`: asks the
/// organization node a checkout names, once accepted, to let this machine
/// in; an admin approves it.
fn request(registry_path: &Path, args: &[String]) -> Result<(), String> {
    let dir = match positional(args) {
        Some(dir) => PathBuf::from(dir),
        None => std::env::current_dir().map_err(|error| error.to_string())?,
    };
    let found = project_files::read(&dir)?.ok_or("this checkout has no .igris/project.toml")?;
    let node = found
        .node
        .ok_or("this checkout's .igris/ names no organization node")?;
    let nodes = project_files::nodes_path(registry_path);
    if !project_files::may_contact(&nodes, &node) {
        return Err(
            "accept the node first: `igris project check` asks, or `igris project node accept`"
                .to_owned(),
        );
    }
    let fingerprint = node
        .fingerprint
        .clone()
        .or_else(|| project_files::pinned(&nodes, &node))
        .ok_or("the node's fingerprint is not known here: ask the organization for an invitation (`igris org join`) or to publish it in .igris/project.toml")?;
    let registry = registry::load(registry_path)?;
    let node_id = registry
        .node
        .as_ref()
        .map(|node| node.id.clone())
        .ok_or("this machine has no node yet: `igris node init` (a listener is not needed)")?;
    let identity = Identity::of_registry(registry_path)?;
    let body = json!({
        "node": node_id,
        "address": option_value(args, "--address").unwrap_or_default(),
        "person": option_value(args, "--name").unwrap_or_else(|| registry.machine.id.clone()),
        "project": found.id,
    });
    let target = Peer {
        id: node.id.clone(),
        address: node.address.clone(),
        fingerprint: fingerprint.clone(),
        grants: Vec::new(),
    };
    let (status, answer) = peer::request(
        &identity,
        &target,
        "POST",
        "/peer/v1/join",
        Some(&body.to_string()),
    )?;
    if status != 202 && status != 200 {
        let value: Value = serde_json::from_str(&answer).unwrap_or_default();
        return Err(format!(
            "the organization's node answered {status}: {}",
            value["error"].as_str().unwrap_or(&answer)
        ));
    }
    println!(
        "join request sent to node `{}` for {}; an admin approves it with `igris org approve {node_id}`",
        node.id, found.id
    );
    println!(
        "verification code {} — the admin sees the same in `igris org requests`",
        peer::verification_code(&identity.fingerprint(), &fingerprint)
    );
    Ok(())
}

struct Invitation {
    organization: String,
    node: String,
    address: String,
    fingerprint: String,
    projects: Vec<String>,
    token: String,
}

fn decode(code: &str) -> Result<Invitation, String> {
    let invalid = || "not an Igris invitation code".to_owned();
    let payload = code.trim().strip_prefix(CODE_PREFIX).ok_or_else(invalid)?;
    let bytes = URL_SAFE_NO_PAD.decode(payload).map_err(|_| invalid())?;
    let value: Value = serde_json::from_slice(&bytes).map_err(|_| invalid())?;
    let field = |name: &str| value[name].as_str().map(str::to_owned).ok_or_else(invalid);
    let invitation = Invitation {
        organization: field("organization")?,
        node: field("node")?,
        address: field("address")?,
        fingerprint: field("fingerprint")?,
        projects: value["projects"]
            .as_array()
            .map(|projects| {
                projects
                    .iter()
                    .filter_map(|project| project.as_str().map(str::to_owned))
                    .collect()
            })
            .unwrap_or_default(),
        token: field("token")?,
    };
    if !is_plain_name(&invitation.organization)
        || !is_plain_name(&invitation.node)
        || !is_fingerprint(&invitation.fingerprint)
        || invitation.projects.is_empty()
        || !invitation
            .projects
            .iter()
            .all(|project| is_plain_name(project))
    {
        return Err(invalid());
    }
    Ok(invitation)
}

fn own_fingerprint(registry_path: &Path) -> Result<String, String> {
    Ok(Identity::of_registry(registry_path)?.fingerprint())
}

fn list(args: &[String], option: &str) -> Vec<String> {
    option_value(args, option)
        .map(|text| {
            text.split(',')
                .map(|item| item.trim().to_owned())
                .filter(|item| !item.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

fn expiry(args: &[String], option: &str) -> Result<Option<String>, String> {
    option_value(args, option)
        .map(|spec| expiry_seconds(&spec, unix_now()).map(clock::format_utc))
        .transpose()
}

fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_secs())
        .unwrap_or_default()
}

/// The first argument that is neither an option nor an option's value.
fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
        } else if arg.starts_with("--") {
            skip = true;
        } else {
            return Some(arg.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_invitation_code_round_trips_and_rejects_tampering() {
        let payload = json!({
            "organization": "acme",
            "node": "acme-hq",
            "address": "10.0.0.5:7443",
            "fingerprint": format!("sha256:{}", "ab".repeat(32)),
            "projects": ["billing"],
            "token": "t",
        });
        let code = format!(
            "{CODE_PREFIX}{}",
            URL_SAFE_NO_PAD.encode(payload.to_string())
        );
        let invitation = decode(&code).expect("decode");
        assert_eq!(invitation.projects, ["billing"]);
        assert_eq!(invitation.node, "acme-hq");
        let mut bad = payload.clone();
        bad["fingerprint"] = json!("sha256:short");
        assert!(
            decode(&format!(
                "{CODE_PREFIX}{}",
                URL_SAFE_NO_PAD.encode(bad.to_string())
            ))
            .is_err()
        );
        assert!(decode("igris-pair:abc").is_err());
    }
}
