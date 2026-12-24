//! `igris update`: replaces the running executable with the latest stable
//! release, after checking its checksum and, when `gh` is available, its
//! build provenance.

use ::update::{self, DEFAULT_SOURCE};
use std::env;
use std::path::Path;

use super::{daemon, option_value, setup};
use ::daemon::lifecycle::{self, Status};
use ::daemon::runtime::Paths;

const REPOSITORY: &str = "DoniLite/igris";

pub(super) fn run(args: &[String]) -> Result<(), String> {
    let check_only = args.iter().any(|arg| arg == "--check");
    let source = option_value(args, "--source")
        .or_else(|| env::var("IGRIS_RELEASE_SOURCE").ok())
        .unwrap_or_else(|| DEFAULT_SOURCE.to_owned());
    let current = env!("CARGO_PKG_VERSION");
    let target =
        env::current_exe().map_err(|error| format!("cannot find the igris executable: {error}"))?;
    update::remove_previous(&target);

    let release = update::fetch_release(&source)?;
    if !update::is_newer(&release.version, current) {
        println!(
            "igris {current} is up to date (latest release: {})",
            release.version
        );
        return Ok(());
    }
    if check_only {
        println!(
            "igris {} is available (installed: {current}); run `igris update`",
            release.version
        );
        return Ok(());
    }
    let asset = update::asset_name().ok_or("releases do not cover this platform")?;
    let bytes = update::download_verified(&source, &release, asset)?;
    println!("checksum of {asset} verified");
    if source == DEFAULT_SOURCE {
        check_provenance(asset, &bytes)?;
    } else {
        println!("note: provenance not checked for a custom release source");
    }
    // A running daemon would go on serving the old version: stop it for
    // the replacement and start the new executable after.
    let places = super::locations(args)?;
    let registry_path = &places.registry;
    let paths = Paths::for_registry(registry_path)?;
    let daemon_was_running = matches!(lifecycle::status(&paths)?, Status::Running(_));
    if daemon_was_running {
        lifecycle::stop(&paths)?;
        println!("daemon stopped for the update");
    }
    let replaced = update::replace_executable(&target, &bytes);
    if daemon_was_running && let Err(error) = daemon::start(&target, &paths, &places) {
        println!("warning: the daemon did not start again: {error}");
    }
    replaced?;
    println!(
        "updated igris {current} -> {} at {}",
        release.version,
        target.display()
    );
    Ok(())
}

/// Verifies the GitHub build attestation with `gh` when it is installed.
fn check_provenance(asset: &str, bytes: &[u8]) -> Result<(), String> {
    let run = setup::cli_runner();
    let file = env::temp_dir().join(format!("igris-update-{}-{asset}", std::process::id()));
    std::fs::write(&file, bytes)
        .map_err(|error| format!("cannot write {}: {error}", file.display()))?;
    let args = verify_args(&file);
    let result = run("gh", &args);
    let _ = std::fs::remove_file(&file);
    match result {
        Ok(true) => {
            println!("build provenance verified with gh");
            Ok(())
        }
        Ok(false) => Err(format!(
            "gh could not verify the build provenance of {asset}; refusing it"
        )),
        Err(_) => {
            println!(
                "note: build provenance not checked (install the GitHub CLI `gh` to check it)"
            );
            Ok(())
        }
    }
}

fn verify_args(file: &Path) -> Vec<String> {
    vec![
        "attestation".to_owned(),
        "verify".to_owned(),
        file.display().to_string(),
        "--repo".to_owned(),
        REPOSITORY.to_owned(),
    ]
}
