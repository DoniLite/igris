---
title: Updating and evolving Igris
description: How Igris installs and updates itself, and how your agents can change Igris for you, safely, across machines.
---

# Updating and evolving Igris

Igris installs and updates on its own, apart from your harnesses. `igris update` takes the latest stable release after checking it. You can also let agents change Igris itself: the change is checked, activated only when you confirm, and rolled back if anything fails.

## Before you start

- To update: Igris installed from a release. The GitHub CLI, signed in, adds the build provenance check.
- To evolve Igris itself: Git and a current stable [Rust toolchain](https://rustup.rs), since Igris builds and tests each change before activating it.

## Install

Igris installs per user, apart from your harnesses: upgrading Codex, OpenCode, or another harness never touches it, and harness configuration points at a stable path to the `igris` executable. Installing needs no Rust toolchain. The install scripts come with each GitHub release of `DoniLite/igris` (see [getting started](../getting-started.md)).

Your data lives apart from the executable: the registry, records, indexes, and caches stay in your user data folder, and project checkouts stay where they are. Removing Igris and its harness entries (`igris setup --remove --apply`) leaves all of that in place.

## What a release contains and how it is checked

- `.github/workflows/release.yml` builds `igris-<target>` binaries for `x86_64-pc-windows-msvc`, `x86_64-unknown-linux-musl`, `aarch64-unknown-linux-musl`, `aarch64-apple-darwin`, and `x86_64-apple-darwin` from a `v*` tag that matches the package version. It publishes them with `VERSION`, the two install scripts, `SHA256SUMS` covering every asset, and build provenance attestations, in one release. A manual run builds the same assets without publishing.
- `install/scripts/install.ps1` installs to `%LOCALAPPDATA%\Programs\Igris\igris.exe` and adds that directory to the user `PATH`; `install/scripts/install.sh` installs to `~/.local/bin/igris`. Both verify `SHA256SUMS`, and the build provenance with `gh attestation verify` when the GitHub CLI is installed and signed in (it needs a login; otherwise they say the provenance was not checked). `IGRIS_INSTALL_DIR`, `IGRIS_RELEASE_SOURCE`, and `IGRIS_NO_PATH_UPDATE` (PowerShell) or `IGRIS_TARGET` (shell) override the defaults.
- `igris update [--check] [--source URL]` (`crates/update`) reads `VERSION` and `SHA256SUMS` from the latest release, downloads the binary for the platform, verifies its checksum and, with a signed-in `gh`, its provenance, then replaces the running executable: the old file is renamed to `igris.exe.previous` (`igris` elsewhere), so Windows can replace a running executable, and kept for `igris evolve rollback` until the next update. `IGRIS_RELEASE_SOURCE` points it at a mirror.
- `igris.install.toml` beside the executable records the install's channel (`stable` or `evolved`), the version an update installed, and the executable a rollback goes back to. It is machine state, never synced, and kept with the executable it describes, so naming another registry never makes an evolved executable look stable. `igris.install.log` beside it records every update and rollback. On the `evolved` channel, `igris update` never downloads over the executable, since a release would drop the evolutions built into it: it rebuilds the release from its verified source commit with the evolutions instead (see [source evolution](#evolving-igris-itself)). Each release publishes `COMMIT`, the commit it was built from, covered by `SHA256SUMS` and the build attestation. `igris evolve channel stable|evolved` changes the channel only when asked; `igris evolve status`, `igris --version --verbose`, and `igris doctor` show it. The kept executable's channel and evolutions are recorded with it, and a rollback restores them. An activation records the `evolved` channel before it replaces the executable, so a run cut short leaves an install `igris update` will not download over.
- A replacement moves the running executable aside before the new one takes its place. If the machine stops in the instant between the two, `igris` is missing: `igris.previous` (`igris.exe.previous`) and `igris.new` (`igris.exe.new`) beside it are complete executables, and renaming either one back restores a working install.

A running daemon is stopped before the replacement and started again from the new executable afterwards, also when the replacement fails.

## Evolving Igris itself

Igris can be evolved by coding harnesses through its public source repository. A normal installation uses a verified release and does not need a source checkout. Source is fetched on a machine when its owner enables Igris evolution.

### Source and change ownership

- The public `DoniLite/igris` repository is the upstream source and release authority.
- Each machine keeps its installed executable, runtime data, and optional source worktrees in separate locations.
- Shared local changes to Igris are stored in the existing private Igris sync repository as a versioned patch series. The series contains changes to Igris only; it never contains project checkouts or their source code.
- A patch series records the upstream release it was created from, its ordered patch files, and the resulting change-set identifier.

Harnesses ask Igris to evolve through a documented Igris command or interface. Igris creates an isolated Git worktree from the selected upstream release and applies the shared patch series. An agent edits and commits there. Igris exports the resulting commits as ordered patches into the private sync repository, so other machines can retrieve the same evolution without synchronizing a full Igris source checkout.

### Upstream updates

An update creates a candidate from a verified upstream release, then replays the local patch series onto that candidate with Git's three-way patch application. The active executable and its source are not edited in place.

After the patches apply, Igris builds and checks the candidate. Only a successful candidate can be activated. Igris keeps the previous executable available for rollback and leaves the registry, indexes, and other machine data untouched.

If a patch conflicts or candidate checks fail, Igris records the failed candidate and reports the conflict or check output. The active version remains available. A harness or person resolves the patch in the candidate worktree, exports the corrected patch series, and retries activation.

The installed channel is explicit: `stable` follows upstream releases, while `evolved` follows upstream releases plus the shared patch series. An upstream update never silently discards an evolved installation or changes its channel.

### Trust and review

Upstream releases are verified against their published provenance before use. Private patches are trusted according to the configured private Git remote and its access controls. A locally built candidate must pass the configured checks before activation. Harness access does not grant permission to replace the active executable without this promotion step.

The low-level evolution commands are:

- `igris evolve export --source PATH --sync-root PATH --base REVISION` previews an ordered, versioned patch set. It requires a clean source checkout with committed changes and a separate private sync checkout. `--apply` writes the set below `igris/evolution/sets/`; the caller then commits and syncs that directory through the private repository.
- `igris evolve prepare --source PATH --sync-root PATH --set PATH --upstream REVISION --candidate PATH` previews an isolated worktree from the selected upstream revision and replays the patch set. `--apply` creates the candidate. `--build` also runs the locked workspace check and release build.
- If patch application stops on a conflict, resolve it in the candidate path and run `igris evolve continue --candidate PATH`. Add `--build` to check and build after the replay completes. `igris evolve skip --candidate PATH` skips the current patch; `igris evolve abort --candidate PATH` aborts Git's patch replay and keeps the worktree for inspection. `igris evolve build --candidate PATH` retries the locked check and build after a candidate build failure.

These commands do not activate the resulting binary: the candidate stays apart from the installed executable until `igris evolve activate`, below.

- `igris evolve channel stable|evolved` sets which releases the install follows (`igris.install.toml` beside the executable); an `evolved` install is never downloaded over by `igris update`. `igris evolve status [--json]` shows the channel, versions, patch set, and the kept previous executable. `igris evolve rollback` puts the executable the last update replaced back, restarting the daemon; running it again undoes it.
- `igris evolve check --candidate PATH` builds the candidate in release mode with the locked dependencies, runs the whole workspace test suite, and checks that the built binary reports the candidate's version; it records the binary's SHA-256 in the candidate's `target/` folder.
- `igris evolve activate --candidate PATH` activates a checked candidate (checking it first if needed). In a terminal, it shows what it replaces and asks you to type `activate`. Run from an agent's shell, it records a request instead, which you confirm or refuse with `igris evolve confirm ID [--refuse]` in a terminal within ten minutes; the request names the checked binary's digest, so what you confirm is what runs. Activation stops the daemon, replaces the executable (the active one is kept for `igris evolve rollback`), checks that the new one reports its version, starts the daemon again with it, and runs its `doctor`: if anything fails, or doctor finds more problems than before, everything is put back and the daemon runs the previous executable. A successful activation switches the install to the `evolved` channel and is recorded in `igris.install.log` with who confirmed it.

### Evolving from the workspace

The managed commands keep everything in place for you: the source lives in the machine's cache (`cache/evolution/` next to the registry), and your evolution lives in your workspace under `igris/evolution/`, so it follows you to your other machines.

- `igris evolve start [--name NAME] [--base REVISION] [--upstream URL]` clones Igris's source into the cache and sets up a worktree on branch `igris/evolve/NAME` (`main` by default). When your workspace holds an evolution, the worktree starts from its upstream base with its changes replayed; otherwise it starts from the running version's tag (`--base` picks another revision). The source comes from `--upstream`, then `IGRIS_UPSTREAM`, then the upstream your evolution names, then `https://github.com/DoniLite/igris.git`. An existing source is kept as it is. When the workspace holds a newer evolution, saved on another machine, the source is set up again from it, unless it has commits or changes that were not saved; Igris then says so and leaves it alone.
- Change and commit Igris in that worktree with your harness's own tools.
- `igris evolve save` exports the source's commits since its base as the workspace's evolution (`igris/evolution/sets/<commit>/`, with `igris/evolution/current.toml` naming it), commits those files only, and shares them with the workspace's remote. It refuses a change that adds text that looks like a secret or touches a secret-like file, and it refuses to save over a newer evolution from another machine: run `igris evolve start` to take that one first.
- `igris evolve apply` prepares a candidate of the workspace's evolution in the cache, checks it like `igris evolve check`, and activates it once you confirm, as `igris evolve activate` does. `igris evolve check` without `--candidate` only prepares and checks it.

Harnesses do the same through the MCP tools `igris_evolve_status`, `igris_evolve_start`, `igris_evolve_save`, `igris_evolve_build` (the check, in the background; `igris_evolve_status` follows it), and `igris_evolve_activate`. An activation asked from the chat is applied at once only with Claude Code or OpenCode, whose own approval prompt comes first: `igris setup` adds an ask rule for `igris_evolve_activate` there, and that rule is what stands for your confirmation. Any other harness gets a request that changes nothing until you run `igris evolve confirm ID` in a terminal. No tool confirms an activation.

### New releases on an evolved install

`igris update` never downloads over an evolved install. When a newer release is out, it rebuilds that release with your evolution instead:

1. It reads the release's `SHA256SUMS`, `VERSION`, and `COMMIT` (the source commit the release was built from), checks them against the checksums and, with `gh`, the build attestation, and checks that the release's tag in Igris's source names that same commit.
2. It prepares a candidate in the cache from that commit and replays your evolution onto it with Git's three-way patch application.
3. It checks the candidate like `igris evolve check`. When everything passes, your evolution is saved on the new release in your workspace and shared, so your other machines rebuild the same thing, and the candidate is activated once you confirm, as with `igris evolve activate`.

If a patch conflicts or the checks fail, the running Igris stays as it is. The candidate is kept, `igris evolve status` says what stopped, and the context package of every session on the machine says so in one line, so a harness can help when you ask. Resolve a conflict in the candidate and run `igris evolve continue --candidate PATH` (`skip` drops the patch, `abort` gives the rebuild up); fix failed checks by committing in the candidate. Then `igris evolve save` records the resolved evolution on the release, and `igris evolve apply` builds and activates it. `igris update --check` says when a release is waiting to be rebuilt.
