---
title: CLI reference
description: Every igris command and flag, with what it does and an example.
---

# CLI reference

Every command of `igris`, grouped by what it works on. Most commands accept `--path PATH` to use another registry than the default one; a test keeps this page in step with the CLI's command table, which also writes its help.

Commands that change something show a preview first and act with `--apply`, or ask in a terminal. Commands that only a person may run (pairing, key rotation, confirming a grant or an activation) refuse to run without a terminal.

## Help

```sh
igris help                   # the usual commands, by topic, in one screen
igris help skills            # every command of a topic: start, workspace, tasks, skills, secrets, evolve, advanced
igris skill add --help       # one command's forms and flags (also -h)
```

`igris` alone, in a terminal, shows the banner, a line on where this machine stands (daemon, tasks, workspace changes to sync, grants waiting for you), and a menu of the usual actions; each prints the command it runs, so you can type it next time. Without a terminal it prints the short help.

In a terminal, a command missing a required value asks for it instead of failing, with a selector when the choices are known: `task spawn` (harness, project, title, instruction), `skill add`, `mcp add`, `secret set`, and `kit call` (kit, then function). The completed command is printed before it runs. Questions are answered with the arrows and Enter; Escape cancels with exit status 130 and nothing written. Agents and scripts, which have no terminal, are never asked.

A mistyped command gets the closest one (``did you mean `igris skill list`?``) instead of the whole usage, and a flag a command does not take is named with the ones it does. In a terminal, output uses color and the symbols `◆ ◇ ✕ →`; `--no-color` or `NO_COLOR` turns color off, `IGRIS_ASCII=1` replaces the symbols with ASCII, and output that is not a terminal stays plain.

## Version

```sh
igris --version               # in a terminal, the banner with the version
igris --version --verbose     # also the channel, the evolution, and the install paths
```

## Setup and health

### igris setup

Connects your harnesses: adds the Igris MCP server, hooks, and policies to their own configuration, in entries Igris owns, and starts the daemon at logon. Without `--apply` it only shows what would change.

```sh
igris setup [--harness claude-code|codex|opencode|hermes|antigravity|daemon]... [--apply] [--remove] [--verbose] [--home DIR] [--exe PATH] [--path PATH] [--state DIR]
igris setup --reconcile [--json] [--path PATH] [--state DIR] [--home DIR] [--exe PATH]
igris setup --headless [--id NODE] [--listen HOST:PORT] [--workspace URL] [--apply] [--path REGISTRY] [--home DIR] [--exe PATH]
```

- `--harness` limits setup to the named harnesses (repeatable); `daemon` sets up only the daemon's start at logon.
- `--apply` writes the changes; `--remove` takes every Igris entry out again (with `--apply`).
- `--slim` keeps only the essential workspace files on this machine (with `--apply`), like `igris space slim`; the preview says how many files could stay on the remote.
- `--verbose` lists each raw entry the preview would add or remove; without it the preview says what they do (policy before each tool, context at session start, session tracking, Igris's MCP server, tools that ask first).
- `--home DIR` uses another home folder (for tests); `--exe PATH` names the Igris executable harnesses should run; `--state DIR` the daemon's state folder.
- `--reconcile` keeps the harnesses already connected in step: an MCP server added to the workspace reaches them, one removed leaves them, and hooks follow the Igris program when it moves. It writes only entries Igris owns and never connects a harness on its own: a harness installed since setup, or a line Hermes needs by hand, is listed as a problem with the command that fixes it. The daemon runs it at start and each time the workspace moves; `--json` prints `{"changed": [...], "problems": [...]}` for it.
- `--headless` prepares a server node without a desktop: the node, a peer listener (`--listen`, else the existing one, else `127.0.0.1:7843` with tunnel guidance), the daemon at boot, and a headless doctor. The node is named `--id`, else its existing id, else the machine's name: `COMPUTERNAME` or `HOSTNAME`, then `/etc/hostname` and `uname -n`, which still work over SSH.
- On Linux and macOS, the daemon's service gets a `PATH`: setup's own, without relative entries, plus `~/.local/bin`, `~/.npm-global/bin`, `~/.bun/bin`, and `~/.cargo/bin` when they exist, so the daemon finds harnesses their installers put there. Run `igris setup` again after installing a harness elsewhere.

```sh
igris setup                 # preview: what changes for each harness, in words
igris setup --verbose       # the same with each raw entry
igris setup --apply
igris setup --headless --listen 0.0.0.0:7843 --apply
```

### igris doctor

Checks the registry, harness configurations, policies, the daemon, and the install, and says what to fix.

```sh
igris doctor [--path PATH] [--policies DIR] [--state DIR]
```

Under `harnesses`, it starts each harness command found on PATH with `--version` (10 seconds at most, all at once) and reports one that fails with the line that names the error. It reads no login: a harness that starts can still be signed out. It also lists the failures this machine recorded from its last task runs (see [igris fleet](#igris-fleet)).

### igris notices

Lists the notices harnesses show you when a session starts, each with the command that settles it: what the daemon found in the background (workspace problems, a harness to connect, its doctor's problems), a stopped daemon, no workspace yet, a checkout that is not an Igris project, ideas waiting for review. A session shows a notice again only once it changed or a day passed; a session started by an Igris task shows none. Claude Code and Codex show them to you as the hook's message, and the agent gets them in the context package to mention once.

```sh
igris notices [mute ID] [--path PATH] [--state DIR]
```

- `mute ID` hides a notice until its text changes.

### igris update

Updates Igris to the latest stable release: verifies checksums (and provenance when `gh` is signed in), keeps the previous executable for `igris evolve rollback`, restarts the daemon. An evolved install is rebuilt from the release's source with its evolutions instead.

```sh
igris update [--check] [--source URL] [--path PATH]
```

- `--check` only says what an update would do; `--source URL` uses a mirror of the release files.

### igris registry init / igris registry validate

Create or check the machine registry (`registry.toml`), which lists this machine, its projects, and its settings. `igris setup` creates it when missing.

```sh
igris registry init [--apply] [--path PATH]
igris registry validate [--path PATH]
```

### igris models show

Shows the model profile a harness uses on this machine.

```sh
igris models show --harness ID [--path PATH]
```

These are the machine's provider profiles (spec 0002). They are not used for launched tasks.

### igris models list

Lists the workspace's model profiles for launched tasks (`models/<id>.toml`). For each harness a profile names, it gives the model string and whether this node offers it (the harness is installed here).

```sh
igris models list [--json] [--dir DIR]
```

## Context and memory

### igris context resolve

Prints the context package a harness receives in the current project: instructions, rules, documents, policy, and the latest session handoff. In a context folder of your workspace (`contexts/<context>/`, outside every checkout), it prints that context's package; `--json` then gives `"project": null` and `"context"`.

```sh
igris context resolve [--cwd PATH] [--json] [--path PATH] [--policies DIR]
```

### igris memory reindex / igris memory search

Rebuild the memory index from the workspace and session records, or search it.

```sh
igris memory reindex [--json] [--path PATH]
igris memory search QUERY [--organization ORG] [--limit N] [--json] [--path PATH]
```

### igris focus

Shows or changes which project a harness session works on, wherever it started.

```sh
igris focus [--session ID [PROJECT | --clear]] [--path PATH]
```

### igris mcp serve

Runs the MCP server on standard input and output; harnesses start it themselves after `igris setup`.

```sh
igris mcp serve [--root PATH] [--harness NAME] [--path PATH]
```

## The daemon

### igris daemon run / igris daemon start / igris daemon stop / igris daemon status / igris daemon log

The daemon serves the loopback HTTP API, runs tasks, and listens to peers. `igris daemon run` runs it in the foreground; `igris daemon start` and `igris daemon stop` manage the background one; `igris daemon status` reports it, with the problems it found in the background and what fixes each: a workspace file that does not go out, a sync conflict, a failed push, a harness to connect, lines Hermes needs by hand. A problem clears once the daemon no longer finds it. `igris daemon log` prints the last lines of its activity log (40, or `--lines N`): each commit, push, fetch, harness change, and problem.

```sh
igris daemon run|start|stop|status [--path PATH] [--state DIR] [--policies DIR] [--port PORT]
igris daemon log [--lines N] [--path PATH] [--state DIR]
```

## Workspace

### igris space start

The guided first run: creates or joins your workspace, finds your projects, and imports existing context. Every step is also an option.

```sh
igris space start [--join URL | --owner NAME [--kind personal|organization] [--remote URL | --create github --name NAME | --local]] [--context NAME[:KIND]]... [--organization NAME]... [--projects DIR]... [--import DIR]... [--yes] [--dir DIR]
```

- `--join URL` joins an existing workspace; `--owner NAME` creates one, personal unless `--kind organization`.
- `--remote URL` uses an existing Git remote, `--create github --name NAME` creates one with the GitHub CLI and your own login, `--local` keeps it on this machine.
- `--context`, `--organization`, `--projects`, and `--import` answer the questions ahead of time; `--yes` accepts the plan; `--dir DIR` places the workspace.
- Running it again is safe: an existing context of the same kind, or organization, is kept (a context of another kind is an error), and recorded checkouts, worktrees, and second checkouts of the same remote are skipped.

### igris space init / igris space attach / igris space clone / igris space remote

```sh
igris space init --owner NAME [--kind personal|organization] [--dir DIR] [--remote URL]   # create a workspace
igris space attach DIR [--remote URL]      # use an existing workspace folder
igris space clone URL [--dir DIR]          # join one: partial clone, documents fetched on demand
igris space remote URL                     # name the workspace's Git remote
```

### igris space show / igris space check / igris space sync / igris space fetch / igris space slim

```sh
igris space show [--dir DIR] [--json]      # what the workspace holds
igris space check [--dir DIR] [--json]     # validate every typed file
igris space sync [--json]                  # commit, pull, and push the workspace
igris space fetch PATH...                  # bring files that stayed on the remote
igris space slim [--dir DIR]               # keep only the essential files on this machine
```

`space slim` keeps the settings, rules, skills, MCP servers, model profiles, secret descriptions, kit manifests, and folder READMEs, plus any file changed here and not synced yet; documents, ideas, references, and recipes go back to the remote, still listed in the catalog. It prints each file it took out.

### igris space import

Brings existing context (instruction files, notes) into the workspace through a plan you review; `--undo` takes an import back.

```sh
igris space import DIR [--label NAME]
igris space import --apply PLAN
igris space import --undo LABEL
```

### igris space add / igris space resolve

Add a file with a sharing class, or resolve a recipe into this machine's cache.

```sh
igris space add FILE [--id ID] [--note TEXT] [--location WHERE | --recipe -- COMMAND ARGS...]
igris space resolve ID
```

- Without options the file is shared as is; `--location WHERE` keeps only a reference to where it lives; `--recipe -- COMMAND ARGS...` records how to rebuild it; `--note` explains it.

### igris space migrate

Moves projects listed in the registry into the workspace.

```sh
igris space migrate [--apply]
```

## Projects

### igris project init / igris project check

Give a repository its `.igris/` files (rules, policies, documents shared with everyone working on it) and validate them, in CI too.

```sh
igris project init [DIR] [--id ID] [--organization ORG] [--node ID --address HOST:PORT [--fingerprint F]] [--share]
igris project check [DIR]
```

- `--share` also writes the `AGENTS.md`, `documents/`, and `policies/` skeleton; `--node`, `--address`, and `--fingerprint` name the organization's node.

### igris project clone

Clones a project of the workspace onto this machine and records the checkout.

```sh
igris project clone ID [--dir DIR]
```

### igris project node accept / igris project node refuse

Decide about an organization node a checkout names, when no terminal asked at first contact.

```sh
igris project node accept|refuse [DIR]
```

## Skills

Skills in the open Agent Skills format (a folder with a `SKILL.md`), kept in the workspace with a scope. See [the skills guide](../guides/skills.md).

### igris skill add / igris skill update / igris skill scope / igris skill list / igris skill remove

```sh
igris skill add PATH [--scope SCOPE]   # copy a skill folder to skills/<name>/ and commit it
igris skill add URL [--folder DIR] [--ref REF] [--scope SCOPE]  # from a Git repository, pinned to its commit
igris skill update NAME [--apply] [--force]                     # fetch the source again; --apply replaces and commits
igris skill scope NAME SCOPE           # all, context:ID, organization:ID, or project:ID
igris skill list [--json]
igris skill remove NAME
```

`skill add` copies nothing when a file in the folder cannot enter a workspace (a link, a secret-like name or content, over 1 MB, a transcript or log) and names each one. From a repository, `--folder` names the skill's folder in it and `--ref` a branch or tag; only https, ssh, and `file://` addresses are fetched. `skill update` lists the files that differ; it refuses a skill edited in the workspace since it was fetched unless `--force`, and a source that renamed its skill.

### igris skill sync

Installs the workspace's skills into each harness, by scope. Preview by default; `--apply` writes. `igris setup` runs the same step, and the daemon runs it after the workspace changes.

```sh
igris skill sync [--apply] [--force] [--harness NAME]... [--home DIR]
igris skill sync --hide CHECKOUT     # keep Igris's skill folders in CHECKOUT out of Git
igris skill sync --unhide CHECKOUT   # take those lines out again
```

A skill scoped `all` goes to each set-up harness's user skills folder. A narrower scope goes to the project skills folders (`.claude/skills/`, `.agents/skills/`) of the checkouts it covers, never to the user folders. A copy is replaced or removed only while it still holds what Igris wrote: an edited copy waits for `--force`, a folder Igris did not write and a folder the repository tracks are left alone, and a copy you commit becomes yours. New folders in a checkout are announced; commit them, add them to `.gitignore`, or hide them with `--hide`, which writes `.git/info/exclude`, never `.gitignore`.

## MCP servers

MCP servers declared once in the workspace, with a scope, and registered in your harnesses by `igris setup`. See [the MCP servers guide](../guides/mcp.md).

### igris mcp add / igris mcp list / igris mcp remove

```sh
igris mcp add ID [--scope SCOPE] [--secret ID]... [--env NAME=VALUE]... -- COMMAND ARGS...   # a stdio server
igris mcp add ID --url URL [--header NAME=VALUE]... [--scope SCOPE]                         # a remote server
igris mcp list [--json]     # scope, command or URL, and whether each secret is present here
igris mcp remove ID
```

`--secret` names a secret declared with `igris secret set`; its value never enters the workspace or a harness file. `--env` takes plain values only: a value that looks like a secret is refused. A remote server names its secrets as `{secret:ID}` in a `--header` value (`--header "Authorization=Bearer {secret:coolify}"`) or in its URL; a header or URL holding what looks like a plain token is refused.

### igris mcp run

```sh
igris mcp run ID [--project ID | --context ID]
```

What the harness entries Igris writes run. Starts server `ID` for the project of the current folder (or `--project`, or the Igris task's project), or for the context folder of the workspace it is in (or `--context`), with its listed secrets and `env`, the standard streams inherited, and exits with the server's status. It refuses to start, with a message on stderr, when the server's scope does not cover the project or a listed secret is not given there.

For a remote server whose headers or URL name secrets, it relays instead: it reads JSON-RPC messages on stdin, posts each to the server over Streamable HTTP with the headers filled in and the server's session id, writes the answers (JSON or event streams) to stdout, and closes the session when stdin ends. It needs `https://`, or plain `http://` to this machine, and follows no redirect. A request the server refuses (HTTP 401 or 403) gets an error answer, and stderr names the secrets, never their values.

## Kits

### igris kit new / igris kit list / igris kit show

```sh
igris kit new NAME [--runtime mise|none|docker] [--dir DIR]   # scaffold a kit in the workspace
igris kit list [--json] [--dir DIR]
igris kit show NAME [--json] [--dir DIR]
```

### igris kit call

Runs a kit's function, with its declared runtime, in a cleared environment.

```sh
igris kit call NAME FUNCTION [--args JSON] [--json]
igris kit call issues poll
```

### igris kit publish / igris kit revoke / igris kit accept / igris kit clean

```sh
igris kit publish NAME                 # record the version in the workspace, commit, push
igris kit revoke NAME [--version V]    # refuse a version, or all, on every machine
igris kit accept NAME                  # accept a project's or someone else's kit version, in a terminal
igris kit clean [NAME]                 # remove kit environments; the next call rebuilds them
```

### igris kit add / igris kit remove

Use a kit someone published in their workspace, pinned to a version.

```sh
igris kit add URL NAME [--version V] [--as ALIAS]
igris kit remove NAME
```

## Secrets

Secrets stay on this machine, in the system's credential store; they are never synced, sent to a model, or returned by a tool.

```sh
igris secret set ID [--scope SCOPE] [--env NAME] [--description TEXT] [--stdin]
igris secret list [--json]
igris secret remove ID [--description]
igris secret run [--project ID | --context ID] -- COMMAND ARGS...
igris secret set ID --kind ssh-key [--scope SCOPE] [--description TEXT] [--stdin | --generate]
igris server list [--json]
igris server pin ID
igris ssh ID [--project ID | --context ID] [-- COMMAND ARGS...]
```

- `igris secret set` asks for the value (or reads it with `--stdin`); `--scope` limits it to a project, context, or organization; `--env` names the variable it becomes.
- `igris secret set --kind ssh-key` keeps an SSH private key: an unencrypted OpenSSH ed25519 or other single key (remove a passphrase first with `ssh-keygen -p`). `--generate` makes an ed25519 key with the system's `ssh-keygen` and keeps it, leaving no copy on disk. Either way Igris prints the public key, to put in the server's `authorized_keys`, and its fingerprint; `secret list` shows the fingerprint, never the key.
- `igris server list` shows the servers of the workspace (`servers/<id>.toml`) and whether their host key is pinned. `igris server pin ID` asks the server for its host key with the system's `ssh-keyscan`, shows its fingerprint, and pins it in the server's file once you confirm in a terminal; a key that differs from the one pinned comes with a warning. An agent cannot pin a host key.
- `igris ssh ID` runs the system's `ssh` to server `ID` with the server's user and port, its pinned host key only (`StrictHostKeyChecking=yes`, a known-hosts file of its own), and the key Igris keeps only: passwords and other keys are not tried. On Unix the key goes to a private `ssh-agent` started for the run; on Windows, whose agent is a shared service, to a file readable only by you in Igris's state. Either way it is gone when the run ends. Everything else, your `ssh` configuration included, is your `ssh`'s. The place follows `secret run`: the server's scope and its key's must both cover it. With a command after `--`, the output is relayed with the key redacted; without one, you get a terminal session. A server with no pinned host key is refused, as is one the place's context policy denies (`[ssh]` below).
- `igris secret remove --description` also removes its description from the workspace.
- `igris secret run` runs a command with the secrets in scope as variables, values redacted from its output. The place is `--project`, `--context`, the Igris task's project, or the project or context folder of the workspace the current folder is in. A context covers the secrets scoped `all` and those scoped to that context or organization. To give a kit a context's secrets, run it inside: `igris secret run --context ID -- igris kit call ...`.

## Machines, peers, and grants

### igris node init / igris node show / igris node pair / igris node unpair / igris node adopt / igris node disown / igris node rotate

```sh
igris node init [--id ID] [--listen HOST:PORT]   # give this machine a node identity and a peer listener
igris node show
igris node pair [CODE] [--replace] [--address HOST:PORT]
igris node unpair PEER
igris node adopt [PEER] [--name NAME]   # list a paired peer (or this node) as one of your machines
igris node disown PEER
igris node rotate --yes [--address HOST:PORT]    # new key; peers must pair again
```

Pairing exchanges codes both ways, in a terminal on each machine; `--replace` re-pairs a known peer, `--address` names how the peer reaches this node.

`node adopt` writes `nodes/<id>.toml` in your workspace with the node's key and commits it; `igris space sync` shares it with your other machines. Without `PEER`, it lists this node; `igris setup --apply` does that for you once the machine has a node identity and a workspace. Only someone who can push to your workspace can list a machine there. `node disown` takes the file out again.

### igris node peers / igris node executors / igris node audit

```sh
igris node peers [--on NODE]         # paired peers and their grants
igris node executors [--on NODE]     # the harness commands a node can run
igris node audit [--peer PEER] [--limit N] [--on NODE]
```

`--on NODE` asks another node you hold the `admin` capability on.

### igris node grant / igris node revoke

```sh
igris node grant PEER --organization ORG|all --capability NAMES|all|admin [--project IDS] [--session ID] [--expires 7d|DATE]
igris node revoke PEER [--organization ORG] [--capability NAMES]
igris node revoke PEER --session ID
igris node grant|revoke PEER --organization ORG [--capability NAMES] --on NODE
igris node grant|revoke PEER --organization ORG --context
igris node grant PEER --secrets --project IDS
igris node revoke PEER --secrets
```

- Capabilities: `context`, `workspace`, `tasks`, `control`, `shares`, `all`, and `admin` (never part of `all`, never with `--project` or `--session`).
- `--project IDS` narrows to projects; `--session ID` limits a grant to one harness session; `--expires` ends it.
- `--secrets` decides whether tasks another person's node asks for here receive this node's secrets, per project (`--project` is required). Your own machines always get them. Without it, such a task starts with no secrets and its log says why.
- `--context` lets a node with a `tasks` grant for the organization also start tasks for a context of it that has no project (a folder of your workspace); `igris node revoke PEER --organization ORG --context` takes that back and keeps the grant. Your own machines need no such grant.

### igris node secrets

Names the secrets a managed node lacks for its covered organizations (ids only, never values).

```sh
igris node secrets --on NODE
```

### igris node pending / igris node confirm

Grant and activation requests from harnesses without an ask rule wait for a person.

```sh
igris node pending
igris node confirm ID [--refuse]
```

### igris trust

Lets a session you trust receive grants up to a ceiling without asking each time.

```sh
igris trust SESSION --ceiling ORG:CAPS [--ceiling ...] [--until 4h]
igris trust list
igris trust off SESSION
```

## Tasks and the fleet

### igris task spawn

Starts a harness on a task in its own worktree and branch, here or on peers.

```sh
igris task spawn --harness ID --project ID|--context ID --title TEXT [--instruction TEXT | --instruction-file FILE] [--base REF] [--protected] [--model PROFILE] [--node PEER|auto]... [--nodes A,B] [--group NAME]
igris task spawn --harness codex --project app --title "Fix the login test" --instruction "..." --node vps
```

- `--context ID` works for a context of your workspace with no project, instead of `--project`: the task runs in a fresh folder holding the context's MCP files.
- `--base REF` starts from another revision; `--protected` makes cancelling it need your confirmation.
- `--model PROFILE` runs it with a model profile from the workspace (`igris models list`). The node that runs it maps the profile to its harness's model string and passes it with the harness's model flag; a node that does not offer the profile for that harness refuses with the profiles it does offer. Without it, the harness uses its own default.
- `--node PEER` (repeatable) or `--nodes A,B` runs it on peers; `--node auto` picks a node holding the project and the harness, by fewest running tasks.
- `--group NAME` joins a group: tasks that share a board of notes and claims.

### igris task list / igris task show / igris task cancel / igris task resume / igris task protect / igris task message

```sh
igris task list [--node PEER]
igris task show ID [--node PEER]
igris task cancel ID [--confirm | --node PEER]
igris task resume ID
igris task protect ID
igris task message ID TEXT [--node PEER]
```

### igris fleet

Every node's tasks in one view.

```sh
igris fleet [--group NAME] [--json] [--follow]
```

Each node line is followed by what it runs: its harnesses, each with the model profiles it offers (`runs: claude-code, opencode (kimi, sonnet)`).

When a node's last task run of a harness failed for its login, its model, a quota, or its install, a line says so with what to do there: `claude-code: last run failed, login missing or expired (2026-12-25T21:45:00Z): Failed to authenticate; sign in again: \`claude auth login\``. Until a run of that harness succeeds, `--node auto` leaves the node out for that harness (for a refused model, only for that profile; a quota does not keep it out).

```sh
igris fleet --clear HARNESS [--path PATH]
```

Forgets this machine's recorded failure of a harness once you fixed it. A task you send to the node by name (`--node NODE`) runs whatever was recorded, and its success clears the record too.

### igris group notes / igris group note

Read or add to a group's board.

```sh
igris group notes GROUP [--organization ORG]
igris group note GROUP [TEXT] [--area AREA]... [--organization ORG]
```

## Organizations

```sh
igris org init --id ORG
igris org invite --project IDS [--share IDS] [--expires 7d] [--uses N] [--grant-expires 90d] [--address HOST:PORT]
igris org requests
igris org approve NODE [--share IDS] [--grant-expires 90d]
igris org refuse NODE
igris org revoke NODE
igris org join CODE [--project ID] [--name NAME] [--address HOST:PORT]
igris org request [DIR] [--name NAME] [--address HOST:PORT]
igris org shares [DIR]
igris org accept-mcp ID
```

- `igris org init` makes this node serve an organization; `igris org invite` writes an invitation code (`--uses`, `--expires`), `--share` names what contributors receive and `--grant-expires` how long.
- A contributor runs `igris org join CODE` or, from a checkout whose `.igris/` names the node, `igris org request`; an admin sees `igris org requests` and decides with `igris org approve`, `igris org refuse`, or later `igris org revoke`.
- `igris org shares` shows what the organization serves to the current checkout.
- `igris org accept-mcp ID`, in a terminal in the checkout, shows what an MCP server the organization shares runs or connects to and the secrets it needs, then accepts that version; `igris setup --apply` then adds it to the checkout's harness files. It runs with your own values of secrets scoped to the organization (`igris secret set ID --env NAME --scope organization:ORG`).

## Policies and hooks

### igris policy apply

Writes a project's Igris policies into a harness's own configuration, for harnesses without a pre-tool hook.

```sh
igris policy apply --harness claude-code|opencode|codex --project ID [--apply] [--path PATH] [--policies DIR] [--state DIR]
```

### igris hook pre-tool-use / igris hook session-start / igris hook observe

Run by harnesses, not by you: answer a tool call with deny, ask, or no objection; give the context package at session start; record what a session does.

```sh
igris hook pre-tool-use --harness claude-code|codex|hermes|antigravity [--path PATH] [--policies DIR]
igris hook session-start --harness claude-code|codex|antigravity [--path PATH] [--policies DIR]
igris hook observe --harness claude-code|codex|antigravity [--path PATH]
```

## Evolving Igris

Change Igris itself on one machine and keep the change across releases and machines.

```sh
igris evolve start [--name NAME] [--base REVISION] [--upstream URL]
igris evolve save
igris evolve apply
igris evolve status [--json]
igris evolve channel stable
igris evolve channel evolved
igris evolve check [--candidate PATH]
igris evolve activate --candidate PATH
igris evolve confirm ID [--refuse]
igris evolve rollback
```

- `igris evolve start` prepares a source worktree; change and commit there, then `igris evolve save` stores the commits as your evolution in the workspace.
- `igris evolve apply` builds, checks, and offers the workspace's evolution for activation; `igris evolve check` builds and tests a candidate; `igris evolve activate` replaces the executable once a person confirms (`igris evolve confirm` for a request from an agent).
- `igris evolve channel stable` follows plain releases; `igris evolve channel evolved` replays your evolutions on each release.
- `igris evolve rollback` puts the previous executable back.

For experts, the lower-level steps:

```sh
igris evolve export --source PATH --sync-root PATH --base REVISION [--apply]
igris evolve prepare --source PATH --sync-root PATH --set PATH --upstream REVISION --candidate PATH [--apply] [--build]
igris evolve continue --candidate PATH [--build]
igris evolve skip --candidate PATH
igris evolve abort --candidate PATH
igris evolve build --candidate PATH
```

## Ideas

Capture an idea without leaving your flow, review it later.

```sh
igris idea add TITLE [--text TEXT] [--scope SCOPE]
igris idea list [--all] [--json]
igris idea show ID
igris idea review ID      # back to review
igris idea ripe ID        # ready to become a spec
igris idea promote ID --to SPEC
igris idea drop ID --reason TEXT
```

## Extensions

Any program named `igris-NAME` in the folders you list or on `PATH` runs as `igris NAME`.

```sh
igris extensions [--path PATH]
igris NAME [ARGS]
```
