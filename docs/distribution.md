---
title: Distribution and updates
description: How Igris is installed, verified, updated, and rolled back, independently of the harnesses.
---

# Distribution and updates

Igris is installed and updated independently of coding harnesses. Harnesses invoke a stable, per-user Igris executable path; upgrading Codex, OpenCode, or another harness does not upgrade or replace Igris.

## Release channel

The supported release channel is the latest stable GitHub release from `DoniLite/igris`. A release publishes prebuilt archives for supported operating systems and architectures. Installing Igris does not require Rust. Rust remains a contributor requirement.

The primary installer is a small platform-specific bootstrap that downloads the selected release, verifies its published digest and provenance, installs it under the current user's application data directory, and keeps machine data outside the install directory. `mise` may be supported as an alternative installer for users who already manage tools with it.

## Updating

Igris owns its update lifecycle. The CLI will provide an explicit `igris update` command that checks the stable channel, downloads and verifies the selected release, then replaces the installed binary safely. It must preserve the machine registry, indexes, and other runtime data. On platforms that cannot replace a running executable, the update is staged and applied after the process exits; a managed daemon is restarted after replacement.

Harness configuration refers to the stable Igris executable path, so updates do not require editing Codex or OpenCode configuration. Igris may later offer an opt-in update check or automatic update policy; installation must not silently change a user's release channel.

## Machine setup

The first-run setup command initializes the machine-local registry and detects supported harnesses. It previews harness configuration changes before applying them. Project repositories remain in their own checkouts; Igris stores registry data and rebuildable indexes in the platform's user data directory.

Removing the Igris executable and its harness registrations must leave project checkouts untouched. Uninstalling Igris must not delete registry, memory, or index data unless the user explicitly requests data removal.

## Release security

Release assets are built by the public repository's CI from a version tag. Each release includes checksums and build provenance. Releases should be published as immutable GitHub releases after all platform assets have been attached. The installer and `igris update` use the same verification policy.

## Current implementation

- `.github/workflows/release.yml` builds `igris-<target>` binaries for `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `aarch64-apple-darwin`, and `x86_64-apple-darwin` from a `v*` tag that matches the package version. It publishes them with `VERSION`, the two install scripts, `SHA256SUMS` covering every asset, and build provenance attestations, in one release. A manual run builds the same assets without publishing.
- `install/scripts/install.ps1` installs to `%LOCALAPPDATA%\Programs\Igris\igris.exe` and adds that directory to the user `PATH`; `install/scripts/install.sh` installs to `~/.local/bin/igris`. Both verify `SHA256SUMS`, and the build provenance with `gh attestation verify` when the GitHub CLI is installed and signed in (it needs a login; otherwise they say the provenance was not checked). `IGRIS_INSTALL_DIR`, `IGRIS_RELEASE_SOURCE`, and `IGRIS_NO_PATH_UPDATE` (PowerShell) or `IGRIS_TARGET` (shell) override the defaults.
- `igris update [--check] [--source URL]` (`crates/update`) reads `VERSION` and `SHA256SUMS` from the latest release, downloads the binary for the platform, verifies its checksum and, with a signed-in `gh`, its provenance, then replaces the running executable: the old file is renamed to `igris.exe.previous` (`igris` elsewhere), so Windows can replace a running executable, and kept for `igris evolve rollback` until the next update. `IGRIS_RELEASE_SOURCE` points it at a mirror.
- `igris.install.toml` beside the executable records the install's channel (`stable` or `evolved`), the version an update installed, and the executable a rollback goes back to. It is machine state, never synced, and kept with the executable it describes, so naming another registry never makes an evolved executable look stable. `igris.install.log` beside it records every update and rollback. On the `evolved` channel, `igris update` never downloads over the executable, since a release would drop the evolutions built into it: it rebuilds the release from its verified source commit with the evolutions instead (see [source evolution](evolution.md)). Each release publishes `COMMIT`, the commit it was built from, covered by `SHA256SUMS` and the build attestation. `igris evolve channel stable|evolved` changes the channel only when asked; `igris evolve status`, `igris --version --verbose`, and `igris doctor` show it. The kept executable's channel and evolutions are recorded with it, and a rollback restores them. An activation records the `evolved` channel before it replaces the executable, so a run cut short leaves an install `igris update` will not download over.
- A replacement moves the running executable aside before the new one takes its place. If the machine stops in the instant between the two, `igris` is missing: `igris.previous` (`igris.exe.previous`) and `igris.new` (`igris.exe.new`) beside it are complete executables, and renaming either one back restores a working install.

A running daemon is stopped before the replacement and started again from the new executable afterwards, also when the replacement fails. An opt-in update check is not implemented yet.
