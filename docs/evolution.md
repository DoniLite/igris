# Local Igris evolution

Igris can be evolved by coding harnesses through its public source repository. A normal installation uses a verified release and does not need a source checkout. Source is fetched on a machine when its owner enables Igris evolution.

## Source and change ownership

- The public `DoniLite/igris` repository is the upstream source and release authority.
- Each machine keeps its installed executable, runtime data, and optional source worktrees in separate locations.
- Shared local changes to Igris are stored in the existing private Igris sync repository as a versioned patch series. The series contains changes to Igris only; it never contains project checkouts or their source code.
- A patch series records the upstream release it was created from, its ordered patch files, and the resulting change-set identifier.

Harnesses ask Igris to evolve through a documented Igris command or interface. Igris creates an isolated Git worktree from the selected upstream release and applies the shared patch series. An agent edits and commits there. Igris exports the resulting commits as ordered patches into the private sync repository, so other machines can retrieve the same evolution without synchronizing a full Igris source checkout.

## Upstream updates

An update creates a candidate from a verified upstream release, then replays the local patch series onto that candidate with Git's three-way patch application. The active executable and its source are not edited in place.

After the patches apply, Igris builds and checks the candidate. Only a successful candidate can be activated. Igris keeps the previous executable available for rollback and leaves the registry, indexes, and other machine data untouched.

If a patch conflicts or candidate checks fail, Igris records the failed candidate and reports the conflict or check output. The active version remains available. A harness or person resolves the patch in the candidate worktree, exports the corrected patch series, and retries activation.

The installed channel is explicit: `stable` follows upstream releases, while `evolved` follows upstream releases plus the shared patch series. An upstream update never silently discards an evolved installation or changes its channel.

## Trust and review

Upstream releases are verified against their published provenance before use. Private patches are trusted according to the configured private Git remote and its access controls. A locally built candidate must pass the configured checks before activation. Harness access does not grant permission to replace the active executable without this promotion step.

The first evolution commands are:

- `igris evolve export --source PATH --sync-root PATH --base REVISION` previews an ordered, versioned patch set. It requires a clean source checkout with committed changes and a separate private sync checkout. `--apply` writes the set below `igris/evolution/sets/`; the caller then commits and syncs that directory through the private repository.
- `igris evolve prepare --source PATH --sync-root PATH --set PATH --upstream REVISION --candidate PATH` previews an isolated worktree from the selected upstream revision and replays the patch set. `--apply` creates the candidate. `--build` also runs the locked workspace check and release build.
- If patch application stops on a conflict, resolve it in the candidate path and run `igris evolve continue --candidate PATH`. Add `--build` to check and build after the replay completes. `igris evolve skip --candidate PATH` skips the current patch; `igris evolve abort --candidate PATH` aborts Git's patch replay and keeps the worktree for inspection. `igris evolve build --candidate PATH` retries the locked check and build after a candidate build failure.

These commands do not activate the resulting binary. The candidate remains isolated from the installed executable, and the user can inspect it before a future promotion command is implemented.

- `igris evolve channel stable|evolved` sets which releases the install follows (`igris.install.toml` beside the executable); an `evolved` install is never downloaded over by `igris update`. `igris evolve status [--json]` shows the channel, versions, patch set, and the kept previous executable. `igris evolve rollback` puts the executable the last update replaced back, restarting the daemon; running it again undoes it.
- `igris evolve check --candidate PATH` builds the candidate in release mode with the locked dependencies, runs the whole workspace test suite, and checks that the built binary reports the candidate's version; it records the binary's SHA-256 in the candidate's `target/` folder.
- `igris evolve activate --candidate PATH` activates a checked candidate (checking it first if needed). In a terminal, it shows what it replaces and asks you to type `activate`. Run from an agent's shell, it records a request instead, which you confirm or refuse with `igris evolve confirm ID [--refuse]` in a terminal within ten minutes; the request names the checked binary's digest, so what you confirm is what runs. Activation stops the daemon, replaces the executable (the active one is kept for `igris evolve rollback`), checks that the new one reports its version, starts the daemon again with it, and runs its `doctor`: if anything fails, or doctor finds more problems than before, everything is put back and the daemon runs the previous executable. A successful activation switches the install to the `evolved` channel and is recorded in `igris.install.log` with who confirmed it.

Managed source paths, patch sets synced through the workspace, and rebuilding new releases on an evolved install are not implemented yet (spec 0015 E3–E4). The source and sync repository paths are explicit command arguments for now; registry-managed paths and first-run setup will be added with the official setup flow.
