//! `igris mcp add|list|remove|run`: MCP servers kept in the workspace
//! (spec 0018 S3). `run` starts a server with its secrets and the standard
//! streams inherited: Igris is not in its data path.

use igris::adapters::keystore;
use igris::application::mcp::{self, Server};
use igris::domain::mcp::McpFile;
use std::collections::BTreeMap;

use super::{option_value, parse_path};

const USAGE: &str = "usage: igris mcp add ID [--scope SCOPE] [--secret ID]... [--env NAME=VALUE]... -- COMMAND ARGS... | mcp add ID --url URL [--header NAME=VALUE]... [--scope SCOPE] | mcp list [--json] | mcp remove ID | mcp run ID [--project ID | --context ID]";

pub(super) fn run(command: &str, args: &[String]) -> Result<(), String> {
    if command == "run" {
        let code = start(args)?;
        if code != 0 {
            std::process::exit(code);
        }
        return Ok(());
    }
    let (args, launched) = split(args);
    let registry_path = parse_path(args)?;
    let root = super::space::root(&registry_path, args)?;
    let machine = super::space::machine(&registry_path);
    let id = positional(args);
    match command {
        "add" => {
            let id = id.ok_or(USAGE)?;
            let url = option_value(args, "--url");
            if url.is_none() && launched.is_empty() {
                return Err(format!(
                    "mcp add needs the server's command after `--`, or --url URL\n{USAGE}"
                ));
            }
            let mut env = BTreeMap::new();
            for pair in values(args, "--env") {
                let (name, value) = pair
                    .split_once('=')
                    .ok_or_else(|| format!("--env takes NAME=VALUE, not `{pair}`"))?;
                env.insert(name.to_owned(), value.to_owned());
            }
            let mut headers = BTreeMap::new();
            for pair in values(args, "--header") {
                let (name, value) = pair.split_once('=').ok_or_else(|| {
                    format!("--header takes NAME=VALUE, such as Authorization='Bearer {{secret:ID}}', not `{pair}`")
                })?;
                headers.insert(name.trim().to_owned(), value.to_owned());
            }
            let server = McpFile {
                id: id.clone(),
                command: (!launched.is_empty()).then(|| launched.to_vec()),
                url,
                secrets: values(args, "--secret"),
                env,
                scope: option_value(args, "--scope"),
                headers,
            };
            let path = mcp::add(&root, &server, &machine)?;
            println!("mcp server {id} added: {path}");
            println!(
                "next: register it in your harnesses with {}",
                super::style::current().act("`igris setup --apply`")
            );
            Ok(())
        }
        "list" => {
            let state = super::locations(args)?.state;
            let os = keystore::Os::for_registry(&registry_path);
            let listed = mcp::list(&root, &state, &os)?;
            if args.iter().any(|arg| arg == "--json") {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&listed).map_err(|error| error.to_string())?
                );
            } else {
                print!("{}", list_text(&listed));
            }
            Ok(())
        }
        "remove" => {
            let id = id.ok_or(USAGE)?;
            let path = mcp::remove(&root, &id, &machine)?;
            println!("mcp server {id} removed: {path}");
            println!("take it out of your harnesses with `igris setup --apply`");
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    }
}

/// Starts server `ID` for the project here; returns its exit code.
/// Messages go to stderr: stdout belongs to the MCP protocol.
fn start(args: &[String]) -> Result<i32, String> {
    let registry_path = parse_path(args)?;
    let root = super::space::root(&registry_path, args)?;
    let state = super::locations(args)?.state;
    let id = positional(args).ok_or(USAGE)?;
    let project = super::secret::project_here(&registry_path, args)?;
    let os = keystore::Os::for_registry(&registry_path);
    // A server the project's organization shares (spec 0029 O2), when
    // none of the person's own servers with that id applies here.
    let shared = match &project {
        Some(place) if !mcp::covers(&root, &id, Some(place)) => {
            let checkout = std::path::Path::new(&place.path);
            let accepted_file = mcp::accepted_path(&registry_path);
            shared_offer(
                ::daemon::peer::server_offers(&registry_path, checkout),
                &id,
                &|id, digest| {
                    igris::application::kits::is_accepted(&accepted_file, checkout, id, digest)
                },
            )?
            .map(|found| (found, place))
        }
        _ => None,
    };
    let started = match shared {
        Some(((server, organization), place)) => {
            mcp::start_shared(&root, &state, &os, &server, &organization, place)?
        }
        None => mcp::start(&root, &state, &os, &id, project.as_ref())?,
    };
    match started {
        mcp::Start::Command(launch) => {
            super::secret::launch_inherited(&launch.program, &launch.args, &launch.env)
        }
        mcp::Start::Relay(relay) => {
            super::mcp_relay::run(
                &relay,
                std::io::stdin().lock(),
                std::sync::Arc::new(std::sync::Mutex::new(std::io::stdout())),
                std::sync::Arc::new(std::sync::Mutex::new(std::io::stderr())),
            );
            Ok(0)
        }
    }
}

/// The server `id` among an organization's `offers`, with the
/// organization, when it offers one; refused when the person has not
/// accepted its current version.
fn shared_offer(
    offers: Option<Result<::daemon::peer::ServerOffers, String>>,
    id: &str,
    accepted: &dyn Fn(&str, &str) -> bool,
) -> Result<Option<(igris::application::org::SharedServer, String)>, String> {
    let Some(Ok(offers)) = offers else {
        return Ok(None);
    };
    let Some(server) = offers.servers.into_iter().find(|server| server.id == id) else {
        return Ok(None);
    };
    if !accepted(id, &server.digest) {
        return Err(format!(
            "mcp server `{id}` is shared by {} and this version is not accepted here: run `igris org accept-mcp {id}` in a terminal in this checkout",
            offers.organization
        ));
    }
    Ok(Some((server, offers.organization)))
}

/// The arguments before `--`, and the command after it.
fn split(args: &[String]) -> (&[String], &[String]) {
    match args.iter().position(|arg| arg == "--") {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &args[args.len()..]),
    }
}

/// Every value given to a repeatable option.
fn values(args: &[String], option: &str) -> Vec<String> {
    args.windows(2)
        .filter(|pair| pair[0] == option)
        .map(|pair| pair[1].clone())
        .collect()
}

/// The first argument that is neither an option nor an option's value.
fn positional(args: &[String]) -> Option<String> {
    let mut skip = false;
    for arg in args {
        if skip {
            skip = false;
            continue;
        }
        if arg == "--json" {
            continue;
        }
        if arg.starts_with("--") {
            skip = true;
            continue;
        }
        return Some(arg.clone());
    }
    None
}

fn list_text(servers: &[Server]) -> String {
    if servers.is_empty() {
        return "no mcp server in the workspace; declare one with `igris mcp add ID -- COMMAND ARGS...`\n"
            .to_owned();
    }
    let mut text = String::new();
    for server in servers {
        text.push_str(&format!(
            "{}  {}  {}  ({})\n",
            server.id, server.scope, server.target, server.path
        ));
        for (id, present) in &server.secrets {
            let state = if *present { "present" } else { "missing here" };
            text.push_str(&format!("    secret {id} ({state})\n"));
        }
    }
    text
}

#[cfg(test)]
mod tests;
