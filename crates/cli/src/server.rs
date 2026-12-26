//! `igris server`: the servers of the workspace (spec 0028 A3), and
//! pinning a server's host key once a person has checked it.

use igris::application::servers;
use std::io::IsTerminal;

use super::{option_value, parse_path};

const USAGE: &str = "usage: igris server list [--json] | server pin ID";

pub(crate) fn run(command: &str, args: &[String]) -> Result<(), String> {
    let registry_path = parse_path(args)?;
    let root = super::space::root(&registry_path, args)?;
    match command {
        "list" => {
            let listed = servers::servers(&root)?;
            if args.iter().any(|arg| arg == "--json") {
                let rows: Vec<serde_json::Value> = listed
                    .iter()
                    .map(|(entry, file)| {
                        serde_json::json!({
                            "id": file.id,
                            "host": file.host,
                            "port": file.port,
                            "user": file.user,
                            "key": file.key,
                            "scope": file.scope.clone().unwrap_or_else(|| "all".to_owned()),
                            "host_key": file.host_key,
                            "path": entry.path,
                        })
                    })
                    .collect();
                println!(
                    "{}",
                    serde_json::to_string_pretty(&rows).map_err(|error| error.to_string())?
                );
                return Ok(());
            }
            if listed.is_empty() {
                println!("the workspace declares no server: write servers/<id>.toml");
            }
            for (entry, file) in &listed {
                let pinned = match file
                    .host_key
                    .as_deref()
                    .map(igris::domain::ssh::fingerprint)
                {
                    Some(Ok(fingerprint)) => format!("host key {fingerprint}"),
                    _ => format!("host key not pinned: igris server pin {}", file.id),
                };
                println!(
                    "{}  {}@{}:{}  key {}  {}  {pinned}  ({})",
                    file.id,
                    file.user,
                    file.host,
                    file.port,
                    file.key,
                    file.scope.as_deref().unwrap_or("all"),
                    entry.path
                );
            }
            Ok(())
        }
        "pin" => {
            let id = positional(args).ok_or(USAGE)?;
            let (_, file) = servers::find(&root, &id)?;
            if !std::io::stdin().is_terminal() {
                return Err(
                    "a person pins a host key, in a terminal, after checking its fingerprint"
                        .to_owned(),
                );
            }
            let scanned = scan(&file.host, file.port, std::slice::from_ref(&root))?;
            let host_key = pick_host_key(&scanned)
                .ok_or_else(|| format!("{}:{} gave no host key", file.host, file.port))?;
            let fingerprint = igris::domain::ssh::fingerprint(&host_key)?;
            if file.host_key.as_deref() == Some(host_key.as_str()) {
                println!("{id}: this host key is already pinned ({fingerprint})");
                return Ok(());
            }
            if let Some(old) = &file.host_key {
                println!(
                    "WARNING: {id} answers with another host key than the one pinned ({}). If you did not reinstall it, someone may stand in its way.",
                    igris::domain::ssh::fingerprint(old).unwrap_or_default()
                );
            }
            println!("{}:{} offers {host_key}", file.host, file.port);
            println!(
                "fingerprint {fingerprint}: check it against the server's own (`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` there)"
            );
            if !super::prompt::confirm(&format!("Pin this host key for {id}?"), false)? {
                return Err("not pinned".to_owned());
            }
            let path = servers::pin(
                &root,
                &id,
                &host_key,
                &super::space::machine(&registry_path),
            )?;
            println!("pinned in {path}");
            Ok(())
        }
        _ => Err(USAGE.to_owned()),
    }
}

/// What `ssh-keyscan` answers for `host`.
fn scan(host: &str, port: u16, untrusted: &[std::path::PathBuf]) -> Result<String, String> {
    let program = igris::adapters::program::find_trusted("ssh-keyscan", untrusted)
        .ok_or("pinning uses the system's ssh-keyscan, which is not on PATH (outside the workspace and your projects)")?;
    let output = std::process::Command::new(program)
        .args(["-T", "10", "-t", "ed25519,ecdsa,rsa", "-p"])
        .arg(port.to_string())
        .arg(host)
        .stdin(std::process::Stdio::null())
        .output()
        .map_err(|error| format!("cannot run ssh-keyscan: {error}"))?;
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The strongest host key in `ssh-keyscan` output, `<type> <base64>`.
fn pick_host_key(scanned: &str) -> Option<String> {
    let keys: Vec<String> = scanned
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace().skip(1);
            let line = format!("{} {}", words.next()?, words.next()?);
            igris::domain::server::valid_host_key(&line).ok()?;
            Some(line)
        })
        .collect();
    ["ssh-ed25519", "ecdsa-sha2-", "ssh-rsa"]
        .iter()
        .find_map(|kind| keys.iter().find(|key| key.starts_with(kind)).cloned())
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
            skip = option_value(args, arg).is_some();
            continue;
        }
        return Some(arg.clone());
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_strongest_host_key_is_picked_from_ssh_keyscan() {
        let scanned = "# mail.example.com:22 SSH-2.0-OpenSSH_9.6\n\
            mail.example.com ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgQC1\n\
            mail.example.com ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAI\n\
            mail.example.com ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJT65ZG03VDciRGtXoQUsPpSB8uSCYtng8lKN3Ix8MCL\n";
        assert_eq!(
            pick_host_key(scanned).as_deref(),
            Some(
                "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIJT65ZG03VDciRGtXoQUsPpSB8uSCYtng8lKN3Ix8MCL"
            )
        );
        let damaged =
            "h ssh-ed25519 AAAA\nh ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAI\n";
        assert!(pick_host_key(damaged).is_some_and(|key| key.starts_with("ecdsa")));
        let older = "h ssh-rsa AAAAB3NzaC1yc2EAAAADAQABAAABgQC1\nh ecdsa-sha2-nistp256 AAAAE2VjZHNhLXNoYTItbmlzdHAyNTYAAAAI\n";
        assert!(pick_host_key(older).is_some_and(|key| key.starts_with("ecdsa")));
        assert_eq!(pick_host_key("# nothing\n"), None);
        assert_eq!(pick_host_key("h ssh-dss AAAAB3NzaC1kc3MAAACBAP\n"), None);
    }

    #[test]
    fn the_id_follows_the_options() {
        let args: Vec<String> = ["--path", "r.toml", "stalwart"].map(str::to_owned).to_vec();
        assert_eq!(positional(&args).as_deref(), Some("stalwart"));
    }
}
