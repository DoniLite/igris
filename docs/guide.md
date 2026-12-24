---
title: Guide
description: The MCP tools, the workspace, kits, secrets, memory, nodes and grants, organization sharing, tasks, extensions, and ideas, with examples.
---

# Igris guide

How to use each part of Igris, in detail. Start with the [README](../README.md) for what Igris is and how to install it.

## Use as an MCP server

Run the server from the root of a project checkout:

```powershell
igris mcp serve
```

Igris finds the registered project that contains the current directory. To select the directory, the registry, or the harness name explicitly:

```powershell
igris mcp serve --root C:\work\example --path C:\igris\registry.toml --harness codex
```

Without `--harness`, the session is named after the client name the harness sends when it connects. One server process serves one harness session.

The MCP tools are:

- `igris_context`: where the project stands, in 16 KB at most by default: branch, the project's own instruction files (AGENTS.md, CLAUDE.md, ...) first and verbatim, then the workspace rules and documents of the project's context and your own, the context policy, the latest session handoff with the commits and uncommitted changes since, and earlier sessions. The same package is printed by `igris context resolve [--cwd PATH] [--json]`.
- `igris_session_save`: update this session's living record with a partial update. `done` and `decisions` are appended; `title`, `goal`, `status`, `next_steps`, `open_questions`, and `notes` replace their current value. Igris adds the harness, project, branch, start and current commits, and changed files itself.
- `igris_session_read`: read a record of the current project by id, to resume another session's work; with `node`, a record a peer shares.
- `igris_project_list` and `igris_focus`: work on any project from wherever the harness started. Outside a project, `igris_context` lists the projects; `igris_focus {project}` makes one the session's focus and returns its package, with the checkout path for the harness's own file tools. Context, records, memory search, and tasks then follow the focus, one project at a time; the session keeps one record per project and resumes it when it comes back. The focus is kept per harness session (`focus/` next to the registry), so it survives a restart of the server; `igris focus` shows it, and `igris focus --session ID PROJECT|--clear` changes it.
- `igris_idea_add` and `igris_idea_list`: keep an idea for later from the chat, out of the current work, and list those waiting (never their text). The scope defaults to the session's project. See [Ideas](#ideas).
- `igris_space_show`, `igris_space_check`, `igris_space_sync`: help the user shape their workspace. The agent sees what is filled, what is still empty, and each file type's schema; it edits the files with its own tools; Igris validates them and, when the user agrees, commits and pushes them. See [Workspace](#workspace).
- `igris_memory_search`: search session records and documents of the current project's organization and the `shared` scope, never another organization's.
- `igris_task_spawn`, `igris_task_list`, `igris_task_read`, `igris_task_cancel`: start another harness on a task of the current project's organization, follow it, stop it. Listed only when the server can reach the daemon; never another organization's tasks.
- `igris_fleet`: the tasks of every node at once, this one and the reachable peers, filtered by `group`; tasks from other nodes are marked as remote content, and nodes that do not answer are named. `igris_task_spawn` takes `nodes` (several nodes, one task each, in one group) and `node: "auto"`.
- `igris_group_notes`, `igris_group_note`: the board of the group the task belongs to, shared with the group's tasks on every node: notes, and claims naming the areas a task takes on. Claims are signals, not locks. New entries from the other tasks come with every Igris tool result.
- `igris_task_message`: send a short message to a running task of the organization, here or on a peer. The receiving session reads it, with its sender, in the result of its next Igris tool call and in its context package, as data rather than an instruction. Messages are limited to 2000 bytes, refused when they look like a secret, and a task holds at most 20 unread.
- `igris_node_list`: the peer nodes and what they let this node do.
- `igris_node_grant`, `igris_node_revoke`, `igris_trust_session`: ask for a peer grant, take one back, or ask the person to trust this session. See [Grants from the chat](#grants-from-the-chat).
- `igris_kit_list`, `igris_kit_call`: list and call the kits of the workspace and the project. See [Kits](#kits).
- `igris_evolve_status`, `igris_evolve_start`, `igris_evolve_save`, `igris_evolve_build`, `igris_evolve_activate`: change Igris itself. The agent edits and commits in the source Igris sets up, saves the change to your workspace, builds and checks it, and asks to activate it. You confirm every activation: Claude Code and OpenCode ask you first (`igris setup` adds an ask rule for the tool); other harnesses get a request you confirm with `igris evolve confirm ID` in a terminal. See [source evolution](evolution.md).
- `igris_workspace_files`, `igris_workspace_search`, `igris_file_read`: list, search, and read a project checkout on a peer node, with its `workspace` grant. `node` is required: a checkout on this machine is read with the harness's own tools.

Records live in the memory folder (`[memory] path` in the registry, `memory/` next to the registry by default), under `sessions/<organization>/<project>/<id>/`. They hold summaries only: never prompts, transcripts, tool output, or values that look like secrets.

## Workspace

Your workspace is where everything you shape with Igris lives: your rules for agents, the contexts you group your work in (a company, a client, personal projects), your projects, documents, and kits. It is a folder of plain files; every file Igris reads says what it is in its first lines, so you can arrange folders as you like.

Start with the guided first run. In a terminal it asks for each step; every step is also an option, and any can be skipped:

```powershell
igris space start                                       # asks: join or create, owner, remote, contexts, project folders
igris space start --owner "Your Name" --remote <git URL> --context "Acme:employer" --projects C:/Projects --yes
igris space start --join <git URL> --projects C:/Projects --yes   # another machine
```

Igris looks for Git checkouts up to three folders down under each folder you name, without following links or entering dependency folders. A checkout whose `origin` matches a workspace project (`git@github.com:me/app` and `https://github.com/me/app.git` are the same) is recorded for this machine; any other becomes a new project under the context its remote owner or parent folder names, or under `personal`, marked as guessed so you can move its file. Checkouts without a remote are skipped: another machine could not find them. `--create github --name NAME` creates the private repository with `gh` (you log in with `gh auth login`; Igris keeps no token); for other forges, create it yourself and pass `--remote`.

Bring in what you already have (notes, an old workbench, instruction files) with an import plan. Igris writes the plan to this machine and nothing else; you read it, change any action, then apply it:

```powershell
igris space import C:/Projects/notes --label notes   # writes imports/notes.plan.toml, imports nothing
igris space import --apply <plan file>              # one workspace commit
igris space import --undo notes                     # reverts that commit
```

The plan classifies each file: typed files keep their type, `AGENTS.md`, `CLAUDE.md`, and `GEMINI.md` become rules, files in an `ideas/` folder become ideas waiting for review, other Markdown becomes documents, with a scope guessed from a folder named like a context, an organization, or a project. A nested Git repository becomes a project and this machine's checkout, never copied. Secret-like files, transcripts, logs, files over 1 MB, hidden folders, dependencies, and builds are never stored; the plan says why, and `--apply` refuses a plan edited to copy one. Each imported file records `imported_from: <label>:<path in the source>`. Importing the same folder again shows only what changed; a file changed on both sides is a conflict with four choices: `keep` the workspace's version, `take` the imported one, `both` (the imported copy beside it, the default for content), or `merge` (both versions in one file with conflict markers, which `igris space check` reports until you resolve them). The source folder is never changed. `igris space start --import DIR` writes the same plan during the first run.

Keep anything else with `igris space add`: a small file is stored as is; a large one becomes a reference to where it lives, or a recipe that produces it on each machine; a secret is refused and only where it lives is kept:

```powershell
igris space add notes/glossary.md                                # as is, under assets/
igris space add .env --id coolify --location env:COOLIFY_TOKEN   # a reference: never the value
igris space add model.bin --recipe -- curl -L -o model.bin https://example.com/model.bin
igris space resolve model                                        # runs the recipe into this machine's cache
```

A repository can share rules, policies, and documents with everyone who works on it, open source or not, in `.igris/`:

```powershell
igris project init --share     # .igris/project.toml, AGENTS.md, documents/, policies/; commit them
igris project check            # validates .igris/, in CI too
```

Igris reads them from the checkout: `.igris/AGENTS.md` comes with the project's instruction files, documents are listed in the context package, and the policies apply in that project. A project that names an organization node is asked about once; Igris never contacts a node you have not accepted.

Any harness connected to Igris can help you fill and reorganize the workspace: ask it "help me write my rules for Acme". It calls `igris_space_show` to see what is there and what is still empty, edits the files with its own tools (under its own approvals), checks them with `igris_space_check`, and syncs them with `igris_space_sync` when you agree.

The same steps one by one:

```powershell
igris space init --owner "Your Name"        # or --kind organization for a company
igris space show
igris space check                           # validates every file, updates the catalog
igris space migrate --apply                 # moves the registry's projects into the workspace
igris space remote <git URL>                # any Git remote: GitHub, GitLab, Gitea, a bare repository
igris space sync                            # commits this machine's changes, takes the remote's, pushes
igris space clone <git URL>                 # on another machine: join the workspace
igris space fetch <path>                    # bring a document that stayed on the remote
```

`igris space init` creates the folder next to the registry (or `--dir`), with a README, your profile and rules in `me/`, and a `personal` context. A file with a problem is reported with its path and line; the others keep working. Each machine's registry keeps only where projects are checked out there. See [docs/formats/workspace.md](formats/workspace.md) for the file formats.

The workspace is a Git repository; Igris uses the remote's own authentication and stores no credential. Another machine joins with a partial clone: it holds your settings and rules, lists every document through the catalog, and downloads a document only when you or an agent asks for it (the context package lists it with the command). `igris space sync` leaves out files that are invalid, look like secrets, or are larger than 1 MB, and says why. When a file changed on both machines, your version stays and the remote's sits beside it as `<name>.from-remote.<ext>`; nothing is overwritten. Without the remote, the work is committed locally and goes out at the next sync. The daemon takes the remote's new commits every 15 minutes when nothing changed locally.

## Kits

A kit is a script and everything it needs, described by its author in a `kit.toml`: shell, PowerShell, Python, Rust, TypeScript, or any program, with its runtime (`mise` tools, a pinned or built Docker image that runs with no network and a read-only view of your folder, or what the machine has), its functions and their parameters, and what it uses. Kits live in the workspace (`kits/<name>/`) and follow you to every machine; a project's own kits live in its `.igris/kits/` and are offered only inside that project.

```powershell
igris kit new pdf-extract            # a starter kit with a Python script, using mise
igris kit list                       # the workspace's kits, and the project's here
igris kit show pdf-extract           # its functions, problems, and digest
```

Calling a kit runs its function in its own environment, set up once per version from its manifest, with only the variables it declares, its output bounded, and its processes ended at its time limit:

```sh
igris kit call pdf-extract run --args '{"text": "hi"}'
igris kit accept deploy              # a project kit runs once you accept its version
igris kit clean                      # remove kit environments; the next call rebuilds them
```

Agents list and call kits with the MCP tools `igris_kit_list` and `igris_kit_call`. The manifest format and the call rules are in [docs/formats/kits.md](formats/kits.md). Publish a kit you wrote to take it to your other machines: `igris kit publish NAME` records its digest and pushes it; other machines list it at once and fetch it when it is first called; `igris kit revoke NAME [--version V]` withdraws a version everywhere. A version never published runs only on the machine where it was written. Kits also come from other people: an organization's share offers kits to its contributors, and `igris kit add URL NAME` adds a kit someone published in their workspace, pinned to its version; both run only once you accept that version. A kit can call other kits it declares (a kit from someone else, only kits from that same source) and the Igris features it lists in `uses.igris`, such as starting a task on this node or a peer: CI or issue handling becomes a kit, not an Igris feature: [docs/integrations.md](integrations.md) is the guide agents follow to set one up (a kit, a schedule entry with the machine's own tools, event content kept as data, never a merge), and the context package points them to it.

## Secrets

Give Igris the secrets your work needs, such as each organization's Coolify token, on each machine yourself. Igris keeps the value in the system's credential store (Windows Credential Manager, the macOS login Keychain, the Secret Service on Linux). On a machine without one, such as a server with no desktop session, it keeps the value in a file of its own state readable only by you, and says so. The workspace keeps only a description, next to the organization or context it concerns, so your other machines know which secrets exist:

```powershell
igris secret set acme.coolify --scope organization:acme --env COOLIFY_TOKEN --description "Coolify API token"
#   asks for the value without showing it; or pipe it in with --stdin
igris secret list              # ids, scopes, variables, and present / missing on this machine; never a value
igris secret remove acme.coolify [--description]
```

Igris gives a secret only to processes it launches for a project in the secret's scope (the project, its context or organization, or `all`): the tasks it runs, and commands you or a harness run through it:

```powershell
igris secret run --project billing -- curl -H "Authorization: Bearer $env:COOLIFY_TOKEN" https://coolify.acme.example/api/v1/deploy
```

Without `--project`, `secret run` uses the project of the Igris task it runs in, or the one containing the current folder; inside a task, another project is refused. A project's context or organization is the one its workspace file names. A secret is given under the scope and variable its description had when you set the value: if a change in the workspace widens the scope or renames the variable, the secret is no longer given, and a note says to run `igris secret set ID` again to agree to it. A variable Igris or a program loader relies on (`IGRIS_*`, `PATH`, `LD_*`, `DYLD_*`, `*_PROXY`, `NODE_OPTIONS`...) is refused, and so is a value under 4 bytes, too short to hide. Whatever comes back (a task's log and result, the harness's result file on disk, `secret run` output) has every value replaced by `[secret ID]` before it reaches a model or a record, in its base64, percent-encoded (either case, `+` for spaces), and JSON-escaped forms too, and so does any value overlapping it. `secret run` keeps the program and everything it starts together, in a Job Object on Windows and a process group elsewhere: Ctrl+C reaches the program, `SIGINT`, `SIGTERM`, `SIGHUP`, and `SIGQUIT` sent to Igris are passed to the whole group, and nothing it started outlives it with the values. Igris is no sandbox: a program running as you can still read your credential store.

On a server without a terminal, the daemon's loopback API does the same behind its token: `POST /v1/secrets/{id}` keeps a value, `GET /v1/secrets` lists, `DELETE /v1/secrets/{id}` removes; no answer carries a value, and peers never reach it ([docs/api.md](api.md#secrets)). A harness calling `secret run` from its own shell goes through its own approval. Igris injects nothing into a harness's own process.

A value is never typed as an argument, never written to the workspace, synced, sent to a peer or a model, or printed. No MCP tool creates or reads one.

## Memory index

Igris indexes session records and the document folders you declare, kept by the documentation convention (`README.md`, `CONTENT.md` or `DECISION.md`, `INDEX.md`):

```toml
[[memory.docs]]
path = "C:/Projects/.workspace/docs"
scope = "shared"        # or an organization id
```

The index (`index/memory.sqlite` next to the registry, SQLite FTS5) is derived data: it is refreshed incrementally before each search, reads only files whose time or size changed, skips hidden folders, symbolic links, and documents that look like they hold a credential, and is never synchronized.

```powershell
igris memory reindex
igris memory search "loopback token" --organization Gurren
```

## Nodes and peers

Igris nodes on several machines (a laptop, a cloud instance) talk to each other directly, over a network you provide (LAN, VPN, tailnet). Each node has an identity: an Ed25519 key and a self-signed certificate in `node/` next to the registry. The key is encrypted for your Windows user with DPAPI, and readable only by you (mode 0600) elsewhere. Peers connect with TLS 1.3 and mutual authentication, each pinning the other's certificate fingerprint; there is no certificate authority.

```powershell
igris node init --id laptop --listen 100.64.0.5:7843
igris node pair                     # prints this node's pairing code
igris node pair igris-pair:...      # records the other node, prints this node's code for it
igris node grant cloud-1 --organization Gurren --capability context,tasks --expires 7d
igris node grant cloud-1 --organization Gurren --capability workspace --project igris
igris node grant cloud-1 --organization Gurren --capability workspace --session t-20261224-100000-hermes-3f2a
igris node peers                    # reachability, verification codes, and grants
igris node audit                    # the latest peer requests
```

Pairing prints a six-digit verification code computed from both fingerprints. Compare it on both machines: when the codes differ, one side pinned a certificate other than the other node's, so unpair it. `--expires` takes `30m`, `12h`, `7d`, or a UTC time, and sets when the organization's whole grant ends; an expired grant gives nothing, and granting again after it starts a new grant. `igris node rotate --yes` replaces this node's key; it prints the command each peer runs to pin the new one, `igris node pair --replace <code>`, which keeps that peer's grants.

### Managing one machine from another

`admin` lets a node manage this one. Give it here, in a terminal, after pairing: `igris node grant laptop --organization Gurren --capability admin`, or `--organization all` for every organization. It covers whole organizations, so it takes no `--project`; it is never part of `--capability all`, never given to a session, and never granted from chat, by a trusted session, or by another node. From the laptop, `--on` then acts on that node:

```bash
igris node peers --on vps                    # the grants vps gives, for the organizations you administer
igris node grant ci-runner --organization Gurren --capability tasks --expires 7d --on vps
igris node revoke ci-runner --organization Gurren --on vps
igris node executors --on vps                # which harness commands vps has
igris node secrets --on vps                  # the secret ids vps lacks, never a value
igris node audit --on vps                    # needs admin for every organization
```

An admin node changes only the grants of the organizations its admin grant names, and never grants or takes back `admin` itself; revoking without `--capability` takes back everything but `admin`. It never pairs, unpairs, or rotates keys there, never confirms a protected task's cancellation, and never sees a secret's value: set a missing secret on that machine (`igris secret set ID` over SSH). Each change is recorded on both nodes: in the managed node's `node/audit.log` with the node that asked, and in yours with the answer. Updating Igris on the other node stays a step you run there (`igris update`).

### Headless node

On a server without a desktop, `igris setup --headless` plans a registry, node identity, peer listener, and daemon service without touching harness configuration or credentials. It keeps the node's peer listener if it has one, else uses `127.0.0.1:7843`, which other machines reach only through a tunnel (`ssh -L 7843:127.0.0.1:7843 server`, then `--address 127.0.0.1:7843` when pairing there); pass `--listen HOST:PORT` to listen at an address they can reach, such as a VPN's. The daemon's local HTTP API remains loopback-only. Add `--apply` to create the registry and identity, install the service (systemd user unit, LaunchAgent, or Windows Run value), and print the pairing code. Give that code to the other machine over a trusted channel and run `igris node pair <code>` there; it prints its own code, which you pair on the server with `igris node pair <that code>`, then compare the verification codes. Pairing grants no capabilities. On Linux, run `loginctl enable-linger $USER` yourself if the user service must keep running after logout; Igris never runs it. Doctor reports harness command presence only, never login state, and lists workspace projects without local checkouts.

With the `context` grant, a peer sees the latest session records of the organization's projects: `igris_context` lists those of peers that answer within a second, and names the ones that do not. With the `tasks` grant, a peer can launch tasks on this node and follow them; with `control` as well, cancel and message them: `igris task spawn --node cloud-1 ...`, `igris task list --node cloud-1`, `igris task cancel <id> --node cloud-1`, `igris task message <id> "<text>" --node cloud-1`, and the MCP task tools with `node`. With the `workspace` grant, a peer lists, searches, and reads the organization's checkouts through the workspace tools; paths stay in the project, symbolic links are not followed, secret-like files (`.env*`, keys and certificates, `.ssh`, credential files) and the context policy's denied paths never come back, and every answer is bounded. `--project app[,other]` narrows the organization's grant to those projects. Answers from another node reach agents marked as remote content, data rather than instructions.

`--session ID` limits a grant to one task (`t-...`) or observed session (`o-<harness>-...`) running on the peer: the peer's daemon names the session each relayed request comes from, from `IGRIS_TASK_ID` or the harness's session, and the grant applies only to that session's requests, beside any grant the peer node holds. It ends when the peer reports that session finished (a launched task ending, a `SessionEnd` or a subagent's stop; an Antigravity turn is not the end of its session), at its expiry, 12 hours by default, or with `igris node revoke cloud-1 --session ID`. The session scope narrows what a node may do for one of its sessions; the node's pinned key still authenticates every request.

### Grants from the chat

An agent can ask for a peer grant itself with `igris_node_grant`, for its project's organization only; a person still confirms every one. Claude Code and OpenCode show their own approval prompt first (`igris setup` adds an ask rule for the tool). Other harnesses get a pending request that grants nothing until you run `igris node confirm ID` in a terminal, which shows the request and asks; it refuses without a terminal, so an agent's shell cannot confirm. `igris node pending` lists requests, which expire after 10 minutes. Chat grants end after 12 hours unless you set `[nodes] chat_grant_hours`; `control` and `shares` are granted only in a terminal. `igris_node_revoke` takes access away without confirmation.

To let one session grant without a prompt, trust it with a ceiling:

```powershell
igris trust t-20261224-100000-codex-3f2a --ceiling Gurren:context,tasks --until 4h
igris trust list
igris trust off t-20261224-100000-codex-3f2a     # ends it and lists what the session granted
```

Within the ceiling its requests apply at once and never outlive the trust; beyond it they are refused. Trust also ends with the session. From Claude Code or OpenCode, `igris_trust_session` starts it for the asking session after the harness's prompt. Every grant, revocation, and trust is in `igris node audit` with who asked and how it was confirmed.

A peer may do nothing until you grant it capabilities (`context`, `workspace`, `tasks`, `control`, and `shares` on an organization's node, all given by `--capability all`; `admin`, below, only when named) for an organization. The registry is read at every connection, so `igris node revoke` and `igris node unpair` apply at once. Every peer request is recorded in `node/audit.log`. The pairing code holds no secret, only the node's id, address, and fingerprint: pass it by a channel you trust, since whoever's code you enter is the node you pin.

### Organization sharing

An organization runs an Igris node that serves parts of its workspace to the people working on its projects. On the organization's node, with its workspace attached and a listener:

```powershell
igris org init --id acme                       # serve acme and accept join requests
igris org invite --project billing --uses 1    # prints an invitation code to give out of band
igris org requests                             # join requests without an invitation
igris org approve laptop --share engineering   # or: igris org refuse laptop
igris org revoke laptop                        # at once
```

A share, `shares/<id>.toml` in the organization workspace, names the projects it serves, the workspace files it includes, and whether contributors may cache it. On a contributor's machine (`igris node init`, no listener needed):

```powershell
igris org join igris-invite:...    # pins and accepts the node, joins with the invitation
igris org request                  # from a checkout whose .igris/ names the node: asks an admin
igris org shares                   # what the node serves this checkout now
```

The context package of a checkout whose `.igris/project.toml` names the node then carries the shares granted for its project, labeled with the organization and the share, after the project's own instructions. Shares that allow caching are kept beside the registry, never in a workspace, and used when the node does not answer; a revoked share is dropped at the next request. A share can also offer kits (`kits/<name>` in `include`): contributors list them, accept each version once in a terminal, and run them like their own; a revoked version is refused at the next call. A node that does not serve an organization still refuses unknown nodes at the handshake; one that does lets them reach the join endpoint and nothing else.

## Tasks

A task is a harness run without a person at the keyboard: Codex (`codex exec`), Claude Code (`claude -p`), Hermes Agent (`hermes chat`), OpenCode (`opencode run`), or Antigravity CLI (`agy`, alias of `--harness antigravity`), started by the daemon on this machine with your own credentials.

```powershell
igris daemon start
igris task spawn --harness codex --project app --title "Fix the build" --instruction "Make CI green"
igris task list
igris task show t-20261222-183005-codex-3f2a
igris task cancel t-20261222-183005-codex-3f2a
```

Each task runs in its own Git worktree on branch `igris/task/<id>`, created from the current head (or `--base`), never in your checkout; the worktree and branch stay when the task ends, for you to review and merge. The harness and every process it starts run as one group (a Job Object on Windows, a process group elsewhere): cancelling a task, reaching its time limit (two hours by default), or stopping the daemon ends the whole tree. The harness inherits your environment as if you had started it; Igris adds `IGRIS_TASK_ID`, `IGRIS_PROJECT`, and, for a task of a group, `IGRIS_GROUP`.

Igris passes no flag that skips approvals or widens a sandbox. If you want one, set it yourself, per harness, in the registry; a task request can never add arguments:

```toml
[executors.codex]
args = ["--sandbox", "workspace-write"]
time_limit = 3600      # seconds
```

Without a person at the keyboard, a harness cannot ask: OpenCode's `run` approves nothing that its settings leave to a question unless you add `args = ["--auto"]` under `[executors.opencode]` (it then approves everything not explicitly denied), and Hermes denies the commands it flags as dangerous in one-shot runs (its `approvals.single_query_mode` setting). Igris leaves both choices to you.

Any other harness or script becomes an executor without rebuilding Igris: define it in the registry, which the daemon reads at each request. A `command` on a built-in name replaces that harness's command, for instance to follow a CLI change:

```toml
[executors.aider]
command = ["aider", "--yes-always", "--message"]   # the program, then its arguments
input = "argument"     # the instruction as the last argument; default "stdin"
output = "text"        # the last lines printed; or "result-file" ({result_file}), "result-event"
time_limit = 1800
```

`{workdir}` and `{result_file}` in the arguments are filled at launch. The program is a name looked up on `PATH` or an absolute path; Igris never starts one from a project folder, from a relative `PATH` entry, or from the current folder.

Task records live in `tasks/<id>/` next to the registry, with the last 500 log lines; the instruction is not recorded.

Sessions you start by hand show up too, as observed tasks, once the hooks `igris setup` installs see them (Claude Code, Codex, Hermes Agent), with their subagents as child tasks. `igris task cancel <id>` stops one: Igris writes a stop signal that the session's pre-tool hook reads at its next tool call and answers with the harness's deny; Claude Code then ends the turn, or only the subagent. Stopping a Codex subagent stops its whole session, since Codex hooks do not say which subagent makes a call. `igris task resume <id>` lifts the stop.

`igris task message <id> "<text>"` (or `igris_task_message` from an agent) queues a message for a running task. Igris keeps it in `messages/` next to the registry until the task's own Igris MCP server returns it with its next tool result, or the session-start hook adds it to the context package; each message is delivered once, with its sender. The MCP server knows which session it serves from the harness: Claude Code gives it `CLAUDE_CODE_SESSION_ID`, Codex `CODEX_THREAD_ID`, and a launched task `IGRIS_TASK_ID`. A message to a subagent goes to its session, which shares one Igris server. Messages to a task that has ended are refused.

### Fleet

One instruction can go to several nodes at once, and `igris fleet` follows them together:

```powershell
igris task spawn --harness codex --project app --title "Port the parser" --instruction "..." --nodes here,cloud-1,auto
igris fleet --group g-20261224-111338 --follow
igris task spawn --harness codex --project app --title "Fix the build" --instruction "..." --node auto
```

Each node named in `--nodes` (or repeated `--node`) gets one task, in the order given; `here` is this machine. The tasks share a group, named after the time unless you give `--group NAME`, and the spawn prints the command that follows them. `--node auto` picks the node with the fewest active tasks among this machine (when the project is registered here) and the peers that answer, this machine first on a tie; when a node refuses, the next one is tried, and the task records in `route` why it landed where it did. When none accepts, the spawn fails with each node's reason.

On a machine that has your workspace but not yet a project's checkout, such as a server you just set up, `igris project clone ID [--dir DIR]` clones the remote and branch the workspace gives for that project into `DIR` (default: a folder named after the project in the current folder) and registers it, so tasks and kits can run there. It refuses a folder that is not empty, a remote holding a password, and a project already registered on this machine, saying where.

`igris fleet [--group NAME] [--json]` lists the tasks of this node and of every peer granting `tasks`, each with its last log line, and names the nodes that do not answer within three seconds. With `--follow` it then prints only what changes, every two seconds, until no task of the group is active: new tasks, status changes, new last lines, and nodes that stop or start answering. A node that stops answering is reported as unreachable; its tasks go on there.

The tasks of a group share a board of notes and claims. A task adds a note with `igris_group_note`, or a claim when it names the areas it takes on (paths, modules, topics): a signal to the others, not a lock. Every Igris tool result of the group's tasks carries, as data, what the other tasks added since the last one, and `igris_group_notes` reads the whole board. `igris group notes GROUP` and `igris group note GROUP [TEXT] [--area AREA]...` do the same for you; add `--organization ORG` when the group name has boards in several organizations. A board belongs to the organization of the group's tasks, so the same group name in two organizations is two boards; each node keeps them in `groups/<organization>/` next to the registry, at most 500 entries of 4 KB each, refused when they look like a secret. The node that launched the group's tasks on peers keeps the board in step with them: it fetches and sends entries every 15 seconds while a task of the group runs, and right after something is written there, using the `tasks` grant it already holds; a node behind NAT therefore starts every exchange itself, and a slow peer never holds a note back. From a peer it takes only the entries that peer's own tasks wrote. A peer shares a group's board only with the node that launched that group's tasks of the same organization on it, while that node's `tasks` grant still covers them. Launched tasks get `IGRIS_GROUP` along with `IGRIS_TASK_ID`.

`igris task protect <id>` (or `--protected` at spawn) protects a task: a cancel then only records the request, and the task runs on until you confirm with `igris task cancel <id> --confirm` in an interactive terminal, typing the id back. No MCP tool can confirm or lift a stop. Every stop, request, confirmation, and resume is appended to `tasks/audit.log`. Agents run as your user: one with a shell can still reach the daemon's token, so your harness's own command approvals remain the barrier around the `igris` CLI.

## Extensions

`igris <name> [args]` runs `igris-<name>` when `<name>` is not a built-in command, the way Git runs its subcommands. Igris looks in the folders you list, then on `PATH`, never in a project, a relative `PATH` entry, or the current folder; `igris extensions` lists what it finds.

```toml
[extensions]
dirs = ["C:/Users/me/igris-extensions"]   # absolute folders, searched before PATH
time_limit = 7200                         # seconds; the default is two hours
```

An extension runs with the limits of a task: past its time limit its process tree is ended. It inherits your environment and gets `IGRIS_REGISTRY` (the registry path) and `IGRIS_EXE` (the `igris` program) to call back into Igris. Its arguments and exit code pass through unchanged.

## Ideas

An idea that comes while working is not a task: keep it for later instead of letting it into the current work. `igris idea add "TITLE" [--text TEXT] [--scope SCOPE]` saves it in the workspace with status `review`, in an `ideas/` folder next to its scope (by default the project of the current folder, else its context); `igris idea list` shows those waiting, grouped by scope; `igris idea show ID` reads one; `igris idea ripe ID`, `igris idea promote ID --to SPEC`, and `igris idea drop ID --reason TEXT` move it on. The context package only counts the ideas waiting in the project's scopes. Ideas are refused when they look like a secret, and hold at most 4 KB. From any harness, ask the agent to note an idea: it calls `igris_idea_add`, with the session's project as the default scope.

## Context package size

The package is 16 KB at most by default, about 4,000 tokens. For a model with a small context window, ask for less; for a large one, more (4 to 64):

```toml
[context]
package_kb = 8
```

Instructions, workspace rules, and session history shrink or grow with it; the project line and the policy keep their size. When instructions do not fit, the package says where to read the rest. The session-start hook also stays under the harness's own cap (10,000 characters for Claude Code, 2,500 tokens by default for Codex).

## Daemon and HTTP API

`igris daemon start` runs a user-level daemon that serves a versioned HTTP API on 127.0.0.1 for dashboards and other local clients: projects, context, sessions, policy decisions, doctor, memory search, background jobs, and tasks. Requests need the bearer token the daemon writes next to the registry. `igris daemon status` and `igris daemon stop` manage it. The MCP server and hooks never depend on it. See [docs/api.md](api.md).
