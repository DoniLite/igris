//! `igris node`: this node's identity, its peers, and their grants.

use ::daemon::identity::Identity;
use ::daemon::peer;
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use igris::application::{node, registry};
use igris::domain::peer::{Capability, Peer, is_fingerprint, is_plain_name};
use serde_json::{Value, json};

use crate::{option_value, parse_path};

const CODE_PREFIX: &str = "igris-pair:";

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let identity_dir = Identity::dir(&registry_path)?;
    match command {
        "init" => {
            let registry = registry::load(&registry_path)?;
            let id = option_value(args, "--id")
                .or_else(|| registry.node.as_ref().map(|node| node.id.clone()))
                .unwrap_or_else(|| plain(&registry.machine.id));
            if !is_plain_name(&id) {
                return Err(format!("node id `{id}` must be a plain name; pass --id"));
            }
            let identity = if Identity::exists(&identity_dir) {
                println!("identity already exists in {}", identity_dir.display());
                Identity::load(&identity_dir)?
            } else {
                Identity::create(&identity_dir, &id)?
            };
            let listen = option_value(args, "--listen");
            node::set_node(&registry_path, &id, listen.as_deref())?;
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
            for peer in &registry.peers {
                let reach = match &identity {
                    Some(identity) => reachability(identity, peer),
                    None => "unknown (no node identity)".to_owned(),
                };
                println!("{} {} — {reach}", peer.id, peer.address);
                if peer.grants.is_empty() {
                    println!("  no grants");
                }
                for grant in &peer.grants {
                    let names: Vec<_> = grant.capabilities.iter().map(|c| c.name()).collect();
                    println!("  {}: {}", grant.organization, names.join(", "));
                }
            }
            Ok(())
        }
        "grant" => {
            let peer = positional(args).ok_or(
                "usage: igris node grant PEER --organization ORG --capability NAME[,NAME] | all",
            )?;
            let organization =
                option_value(args, "--organization").ok_or("--organization is required")?;
            let capabilities = capabilities(args)?;
            if capabilities.is_empty() {
                return Err(
                    "--capability is required (context, workspace, tasks, control, or all)"
                        .to_owned(),
                );
            }
            node::grant(&registry_path, &peer, &organization, &capabilities)?;
            println!(
                "granted {} to {peer} for {organization}",
                names(&capabilities)
            );
            Ok(())
        }
        "revoke" => {
            let peer = positional(args).ok_or(
                "usage: igris node revoke PEER [--organization ORG] [--capability NAME[,NAME]]",
            )?;
            let organization = option_value(args, "--organization");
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
        "unpair" => {
            let peer = positional(args).ok_or("usage: igris node unpair PEER")?;
            node::unpair(&registry_path, &peer)?;
            println!("unpaired {peer}");
            Ok(())
        }
        _ => Err(format!(
            "unknown node command `{command}`; use init, show, pair, peers, grant, revoke, or unpair"
        )),
    }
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
    let identity = Identity::load(identity_dir)?;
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
        node::add_peer(registry_path, &peer)?;
        println!(
            "paired with {} at {} ({})",
            peer.id, peer.address, peer.fingerprint
        );
        println!(
            "it has no grants yet: `igris node grant {} --organization ORG --capability ...`",
            peer.id
        );
        println!(
            "\nOn {}, if not done yet, run:\n  igris node pair {}",
            peer.id,
            encode(&node.id, &address, &identity.fingerprint())
        );
    } else {
        println!(
            "Pairing code of {} (give it to the other node, by a channel you trust):",
            node.id
        );
        println!("  {}", encode(&node.id, &address, &identity.fingerprint()));
        println!("Then run `igris node pair <its code>` here with the code it prints.");
    }
    Ok(())
}

fn encode(id: &str, address: &str, fingerprint: &str) -> String {
    let payload = json!({"id": id, "address": address, "fingerprint": fingerprint});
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

fn reachability(identity: &Identity, peer: &Peer) -> String {
    match peer::request(identity, peer, "GET", "/peer/v1/health", None) {
        Ok((200, body)) => {
            let value: Value = serde_json::from_str(&body).unwrap_or_default();
            let granted = value["grants"].as_array().map(Vec::len).unwrap_or(0);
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
    fn a_pairing_code_round_trips_and_rejects_garbage() {
        let fingerprint = format!("sha256:{}", "ab".repeat(32));
        let code = encode("cloud-1", "100.64.0.9:7843", &fingerprint);
        let peer = decode(&code).expect("decode");
        assert_eq!(
            (peer.id.as_str(), peer.address.as_str()),
            ("cloud-1", "100.64.0.9:7843")
        );
        assert_eq!(peer.fingerprint, fingerprint);
        assert!(peer.grants.is_empty());
        assert!(decode("igris-pair:%%%").is_err());
        assert!(decode(&encode("../x", "a:1", &fingerprint)).is_err());
        assert!(decode(&encode("x", "a:1", "sha256:short")).is_err());
    }

    #[test]
    fn machine_names_become_node_ids() {
        assert_eq!(plain("DESKTOP-ABC 1"), "desktop-abc-1");
    }
}
