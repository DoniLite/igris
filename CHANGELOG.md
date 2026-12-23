# Changelog

## 0.1.0 (unreleased)

First release. Igris observes coding harnesses, adds per-context restrictions through their own configuration without overriding their rules, and keeps living session records so any harness can resume another's work.

### Sessions and context

- MCP server (`igris mcp serve`) with the tools `igris_context`, `igris_session_save`, `igris_session_read`, `igris_memory_search`, and the task tools below.
- Living session records in the memory folder, updated in parts as work evolves, with Git facts (branch, commits, changed files) computed by Igris. Size limits and secret detection on every save.
- Bounded context package (16 KB by default, `[context] package_kb` from 4 to 64 for smaller or larger models): project, the project's instruction files first and verbatim, the workspace rules of the project's context and the user's, labeled with their source and never another context's, the workspace documents in scope, context policy, the latest handoff with the changes since, earlier sessions. Also `igris context resolve` and `igris hook session-start` for Claude Code and Codex.
- The MCP server and the context package tell the agent how to keep its record current.
- Work on any project from anywhere: `igris_project_list` and `igris_focus` give a session started outside a project the context, records, memory, and tasks of the project it chooses, one at a time, with one record per project; the focus is kept per harness session and shown or changed with `igris focus`. The package gives the checkout path. Hooks follow the focus: the session-start hook gives the focused project's package after a resume or compaction, the policy hook judges actions with the focused project's policy too, and the focus ends with the session.

### Control

- Codex, checked against codex-cli 0.180.0-alpha.5: setup registers a `SessionEnd` hook (3 seconds, Codex's maximum) so a session's focus ends with it, as the docs said; the docs now describe `additionalContextLimit` as the size above which Codex sends a preview, and say that an `ask` decision is answered as deny and a failing hook lets the tool run.
- OpenCode, checked against 2.6.6: the MCP server entry sets `codemode: false`, as documented, so Igris's tools are called directly; the docs say which permissions Igris does not write (`list`, `external_directory`) and that unattended `opencode run` needs `--auto`, set by the owner if they accept it.
- Hermes Agent, checked against its 1.0.8 source: Igris finds its home in `%LOCALAPPDATA%\hermes` on Windows, the printed hook fails closed with a 10-second timeout, session start and end hooks are part of the snippet and `on_session_end` ends a session's focus, task runs read Hermes's answer from its `text` field, and the docs say that Hermes must approve each hook once in an interactive session.

- Per-context policies (`policies/<context>.toml`): denied paths, asked and denied commands. Decisions are deny, ask, or no objection, never allow.
- Policy decisions follow the files: a read or write is judged by the policy of the project containing the path and of the project the harness works in, the strictest winning, so a harness started outside every project still meets the policy of the files it touches.
- `igris policy apply` generates additive rules for Claude Code, OpenCode, and Codex; `igris hook pre-tool-use` serves decisions to Claude Code, Codex, and Hermes Agent.

### Daemon and HTTP API

- `igris daemon run|start|stop|status`: a user-level daemon serving a versioned HTTP API on 127.0.0.1, behind a per-start bearer token and a loopback `Host` check. See [docs/api.md](docs/api.md).
- Read endpoints: projects, a project's context package and session records, policy decisions, and the doctor report (also `igris doctor --json`).
- Background jobs with a bounded log and cooperative cancellation.
- `igris setup` makes the daemon start at logon without elevation (Windows Run value, systemd user unit, LaunchAgent); `igris update` stops and restarts a running daemon; `igris doctor` reports whether the daemon runs the CLI's version.

### Nodes and peers

- Cross-node workspace tools: `igris_workspace_files`, `igris_workspace_search`, and `igris_file_read` reach a checkout on a peer that grants `workspace`; paths stay in the project, links are not followed, secret-like files and the context policy's denied paths never come back, answers are bounded, and search streams files of any size. Grants can be narrowed to projects (`igris node grant --project`).
- Ideas: `igris idea add|list|show|review|ripe|promote|drop` keeps leads out of the current work as typed `idea` files for later review; the context package counts those waiting in the project's scopes, never their content. From the chat, `igris_idea_add` and `igris_idea_list` do the same, scoped by default to the session's project.
- Project files: a repository's `.igris/` (`project.toml`, `AGENTS.md`, `policies/`, `documents/`, `references/`) is read from the checkout. Its rules come with the project's instruction files, first and verbatim; its documents, references, and policies are listed in the context package labeled as the project's; its deny and ask policies, relative to the repository root, apply in that project with the strictest decision winning. `igris project init [--share]` writes the skeleton without overwriting; `igris project check` validates it for CI (invalid files, secrets, links). A named organization node is shown and asked about once per machine (`igris project check`, `igris space start`), the answer kept in `nodes.toml`; a changed address or fingerprint asks again; a refused node is never contacted; `igris project node accept|refuse` decides without a terminal.
- Sharing classes: `igris space add FILE` stores a small, non-secret file as is under `assets/`; a large file needs a reference (`--location`, a URL or a drive, never a machine path, with its sha256 and size) or a recipe (`--recipe -- COMMAND`); a secret-like file is refused and only a reference to where it lives (`env:NAME`, `keychain:NAME`) is kept, without its hash; transcripts and logs are refused. `igris space resolve ID` runs a recipe into the machine's cache, never the workspace, checks the recorded hash, and skips the run when the cached copy is right; a reference copies nothing and says whether an `env:` variable is set here.
- Import: `igris space import DIR` writes a plan to machine state and nothing else: typed files, instruction files as rules, `ideas/` files as ideas, other Markdown as documents, nested Git repositories as projects and checkouts, and the reason each secret-like file, transcript, large file, hidden folder, or build output is never stored. `--apply PLAN` writes it as one workspace commit with `imported_from` provenance and refuses a plan edited to leave the workspace or copy a secret; `--undo LABEL` reverts it. Importing again shows only changes; a change on both sides offers keep, take, both, or merge, and an unresolved merge is reported by `igris space check`. `igris space start --import DIR` plans the same during the first run, and `igris setup` lists an existing install and keeps it.
- First run: `igris space start` creates or joins the workspace, adds contexts and organizations, and finds the Git checkouts under the folders you name (never through links, skipping dependency folders). A checkout whose remote matches a workspace project, in any URL form, is recorded for this machine; another becomes a project under the context its remote or folder points to, marked as guessed otherwise. A second machine joins with the remote alone and finds its checkouts. Every step is an option or a question in a terminal; `--create github` makes the private repository with `gh`, logged in by you.
- Workspace sync: `igris space remote|sync|clone|fetch`. Any Git remote with its own authentication; a second machine joins with a partial, sparse clone that lists documents through the catalog and downloads one on demand; sync leaves out invalid, secret-like, and oversized files with the reason, keeps both versions of a conflict, and works offline; the daemon fast-forwards a clean workspace every 15 minutes.
- Workspace: `igris space init|attach|show|check|migrate`. Typed files (`type`, `schema`) found wherever they are, starting layouts for a person or an organization, validation that reports each problem with its path and line while the rest keeps working, a generated catalog, projects defined in the workspace and joined with each machine's `[[checkouts]]`, and migration of the registry's own projects.
- Executors as data: `[executors.<name>] command = [...]` with `input` and `output` adds a harness or script as a task executor, or replaces a built-in's command, read at each request without a rebuild or restart. Programs come from `PATH` or an absolute path, never from a project, a relative `PATH` entry, or the current folder.
- Extensions: `igris <name>` runs `igris-<name>` from the folders in `[extensions] dirs`, then `PATH` (never a project or the current folder, never under a built-in name), with a task's time limit and its process tree ended past it; `igris extensions` lists them.
- A relative `--path` is resolved to an absolute registry path, so a daemon started from it finds its task folders.
- Messages to tasks: `igris_task_message` and `igris task message` queue a short message for a running task, here or on a peer granting `tasks` and `control`. The receiving session gets it once, with its sender and marked as data, in the result of its next Igris tool call and in its session-start context package. Messages are size-limited and refused when they look like a secret.
- Peer sessions: with the `context` grant, `igris_context` and `GET /v1/projects/{id}/context` list the latest session records peers share (one-second limit per peer, silent peers named), marked as remote content; `igris_session_read` with `node` reads one.
- Tasks across peers: `--node` on `igris task spawn|list|show|cancel`, `node` on the MCP task tools, and `igris_node_list`; the serving node checks the `tasks` and `control` grants, answers `404` for organizations it does not grant, and limits peer requests in size, rate, and connection time. Remote answers are marked as data for agents.
- `igris node init|show|pair|peers|grant|revoke|unpair|rotate|audit`: node identity (Ed25519, self-signed), pairing by code with a verification code to compare on both machines, per-organization grants that may expire (`--expires 7d`), key rotation (`igris node rotate`, re-pinned by peers with `pair --replace`), the node key encrypted at rest with DPAPI on Windows (mode 0600 elsewhere), and `igris node audit`. The daemon serves `/peer/v1` to paired nodes over mutual TLS with pinned fingerprints, default deny, and an audit log.

### Tasks

- `igris task spawn|list|show|cancel`, `/v1/tasks`, and the MCP tools `igris_task_spawn|list|read|cancel`: run Codex, Claude Code, Hermes Agent, or OpenCode headless on this machine, each task in its own Git worktree and branch.
- The task's whole process tree is controlled (Job Object on Windows, process group on Unix): cancel, the time limit (two hours by default), and stopping the daemon end it.
- Sessions started by hand and their subagents are recorded as observed tasks through the hooks; `igris task cancel` stops them with a stop signal their pre-tool hook reads, even while the daemon is down (Claude Code ends the turn or the subagent; a Codex subagent stop stops its session). `igris task resume` lifts it.
- Protected tasks: a cancel waits for a person to confirm it with `igris task cancel <id> --confirm` in an interactive terminal; no MCP tool can confirm or resume. Stops, requests, confirmations, and resumes go to `tasks/audit.log`.
- Flags that skip approvals or widen a sandbox come only from the owner's `[executors.<harness>]` registry entry; the harness gets only `IGRIS_TASK_ID` added to its environment; agents see and act on their own organization's tasks only.

### Memory index

- SQLite FTS5 index of session records and declared document folders (`[[memory.docs]] path, scope`), refreshed incrementally; documents that look like credentials are left out.
- `igris memory reindex|search`, `GET /v1/memory/search`, and the MCP tool `igris_memory_search`, which never returns another organization's records or documents.

### Setup, diagnosis, and distribution

- `igris setup` adds the MCP server and hooks to each harness's user configuration, changing only entries Igris owns; `--remove` takes them out.
- `igris doctor` reports policy drift, unenforced rules, and setup drift.
- Installers for Windows, Linux, and macOS that verify checksums and, with the GitHub CLI, build provenance; `igris update` replaces the running executable with the latest verified release.
