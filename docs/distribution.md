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

This document describes the target distribution contract. Release automation, platform installers, update commands, and managed-daemon replacement are not implemented yet.
