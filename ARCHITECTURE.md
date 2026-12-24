# Architecture map

Igris is a product repository and Cargo workspace. The CLI, capability core, and harness protocols are separate packages. The daemon is one runtime package, not the definition of the whole system.

```text
crates/core/         domain rules, application operations, local adapters (imported as `igris`)
crates/cli/          the `igris` executable: command dispatch and composition of every crate
crates/daemon/       user-level daemon: loopback HTTP API (token, Host check), jobs, runtime files, lifecycle; node identity and the peer listener (mutual TLS, pinned fingerprints, grants, audit)
crates/mcp/          MCP stdio transport and message mapping
crates/hooks/        harness hook payloads and responses (pre-tool, session start)
crates/harness/      harness SDK: the `Harness` descriptor, Igris-owned config (JSON lists and keys, TOML keys, owned files, CLI registrations), writes, setup, doctor
crates/evolution/    source worktrees, change-set export, patch replay, candidate builds
crates/update/       release download, checksum check, and self-replacement for `igris update`
harnesses/claude/    Claude Code: permission rules from policies; hooks and MCP setup
harnesses/codex/     Codex: prefix rules in an Igris-owned rules file; hooks and config.toml setup
harnesses/opencode/  OpenCode: policies statements; MCP server setup
harnesses/hermes/    Hermes: setup snippet (config.yaml is not rewritten)
harnesses/antigravity/ Antigravity CLI (agy): task executor, user setup (named hook, MCP server), hook answers, a task's policies as `--settings` rules (spec 0013)
install/scripts/     end-user installers (PowerShell, POSIX shell), published with each release
docs/                product architecture, decisions, and distribution
.github/             source CI and release automation
```

## Naming

Folders and code use short names; published packages carry the `igris-` prefix because registry names are global. A folder `crates/<name>` or `harnesses/<name>` holds the package `igris-<name>`, imported under its short name through a dependency rename (`codex = { package = "igris-codex", path = "..." }`). The core is imported as `igris`, since `core` is Rust's own crate. The CLI is the only place that lists every harness (`crates/cli/src/harnesses.rs`); each harness crate exports its own `HARNESS` descriptor.

The CLI and protocol crates call operations in the core. The core owns capability behavior and invariants; entry points translate user or protocol input and format results. Do not put workspace access policy or business rules in a protocol adapter.

The current CLI process hosts MCP over stdio when invoked with `igris mcp serve`. `crates/daemon` is the long-running user process: `igris daemon run` from the same executable, serving the loopback HTTP API documented in [docs/api.md](docs/api.md). MCP and hooks do not depend on it. Keep setup, installation, harness integration, project repositories, and machine data as separate parts of the product system; none belongs inside the daemon package by default.

## Where changes belong

| Change | Start here | Keep in mind |
|---|---|---|
| Add a CLI command | `crates/cli/src/` | Call an application operation; do not duplicate its rules. |
| Add a shared capability | `crates/core/src/application/` | Keep the use case and its invariants in one place. |
| Change registry structure or validation | `crates/core/src/domain/registry.rs` | Keep rules independent of TOML and machine paths. |
| Change registry persistence | `crates/core/src/adapters/registry_file.rs` | Keep filesystem and TOML details here. |
| Change MCP translation or stdio | `crates/mcp/` (protocol in `lib.rs`, one module per tool group in `tools/`, each with its handlers, descriptions, and tests) | Translate MCP messages to core operations; never grant extra privileges. |
| Change node identity, peers, or grants | `crates/core/src/domain/peer.rs`, `application/node.rs`, `crates/daemon/src/peer/` (`identity`, `tls`, the peer router in `mod.rs`, endpoints in `tasks`, `sessions`, and `workspace`) | Default deny: a peer does nothing without a grant for the organization; the serving node checks every request and logs it; never accept a certificate that is not pinned. A session grant applies only to requests naming that session (`Peer::for_session` in the admission middleware), and the session header accepts task ids only; ending a session only removes grants. |
| Change tasks or executors | `crates/core/src/domain/task.rs`, a harness's `executor`, `crates/daemon/src/tasks/` (`launch`, `supervise`, `tree`, `control`), `crates/core/src/adapters/signals.rs` | A task runs in its own worktree; the daemon owns its whole process tree; arguments that widen what a harness may do come only from the owner's registry, and those a harness declares `refused` (they would bypass Igris's policies) never pass, under any executor name for its program; an alias names its harness; a harness that takes policies per run (`policy_args`) gets its project's policies with each task, the person's own rules carried along, and a task whose policies cannot reach it is refused; scoped requests never see another organization; stop signals stay local files the pre-tool hook reads before any policy; confirming and resuming are person-only, never MCP tools. The daemon gets executors from the CLI, never from harness crates. |
| Change the HTTP API or daemon lifecycle | `crates/daemon/src/api/` (one module per resource), `server.rs`, `lifecycle.rs`, and `docs/api.md` | Translate HTTP to core operations; keep loopback, token, and Host checks; additive changes stay in `/v1`. |
| Change control policy rules | `crates/core/src/domain/policy.rs` and `application/policy.rs` | Decisions stay deny, ask, or no objection; never add an allow. |
| Change session records | `crates/core/src/domain/session.rs`, `application/session.rs`, and `adapters/session_store.rs` | Records are living documents updated in parts; keep size limits and secret checks. |
| Change the context package | `crates/core/src/domain/context.rs` and `application/context.rs` | Every section keeps an item cap and a byte budget that follows `[context] package_kb`; the project's instruction files come first and verbatim, workspace rules after, labeled; read only the project's organization and context, never another's. |
| Change the workspace (typed files, catalog, layouts, projects and checkouts) | `crates/core/src/domain/space.rs`, `application/space.rs`, `application/registry.rs` (`attach_workspace`, `migrate_projects`), `crates/cli/src/space.rs`, `crates/mcp/src/tools/space.rs`, `docs/formats/workspace.md` | Files are typed and found wherever they are; an invalid file never stops the others; the catalog has no timestamps; machine paths stay in the registry, never in the workspace; keep `docs/formats` and `SCHEMAS` in step with the schemas; harnesses edit workspace files with their own tools, and Igris only explains, checks, and syncs them. |
| Change task executors or extensions | `crates/core/src/domain/registry.rs` (`ExecutorConfig`, `ExtensionsConfig`), `adapters/program.rs` (`find_trusted`), `crates/daemon/src/tasks/launch.rs`, `crates/cli/src/extension.rs` | Executors and extensions come only from the owner's registry, `PATH`, or folders the owner lists, never from a project, a relative `PATH` entry, or the current folder; request fields never add arguments; an extension keeps a task's time limit and never takes a built-in command's name. |
| Change import | `crates/core/src/application/imports.rs`, `crates/cli/src/space.rs` (`import`) | A plan first, written to machine state; never change the source; never follow links; never store secret-like files, transcripts, large files, or builds, even from an edited plan; destinations stay inside the workspace; one commit per import, the person's pending edits to those files committed before it so undo takes back the import only; machine paths stay in machine state. |
| Change organization sharing | `crates/core/src/application/org.rs`, `crates/daemon/src/peer/org.rs`, `crates/daemon/src/peer/tls.rs`, `crates/cli/src/org.rs` | Unknown nodes pass the handshake only on a node serving an organization, and reach only the join endpoint; invitation tokens are stored as hashes and compared in constant time; a share serves only typed files inside the workspace, never secrets or links, bounded; a contributor contacts only a node it accepted with its pinned fingerprint, caches only what a share allows, outside any workspace, and drops it on refusal. |
| Change kits | `crates/core/src/domain/kit.rs` (manifest and validation), `crates/core/src/application/kits.rs` (discovery, digest, starter), `crates/cli/src/kit.rs` | Kits come only from the workspace's `kits/` and the current project's `.igris/kits/`, never through links; the digest covers every file's path and content and refuses links; an invalid manifest is reported, never hidden. |
| Change project files | `crates/core/src/application/project_files.rs`, `crates/cli/src/project.rs`, `application/context.rs`, `application/policy.rs` | `.igris/` grants nothing and runs nothing; read it from the checkout, never through links, bounded in files and bytes; its policies only add deny or ask; a node is contacted only once accepted as it is now (address and fingerprint), the answer kept in machine state. |
| Change sharing classes | `crates/core/src/application/assets.rs`, `crates/cli/src/space.rs` (`add`, `resolve`) | Never store a secret-like file or produce it by recipe; never record a secret's hash or a machine path; references and recipes resolve into the machine's cache, never the workspace; a recipe runs without a shell and never a program from the workspace or the cache; links are not followed; large files are hashed by streaming. |
| Change the first run | `crates/core/src/application/start.rs`, `crates/cli/src/start.rs` | Never follow links or enter a checkout while searching; match projects by normalized remote; never overwrite a project file; ask only in a terminal, and every step stays an option; a forge repository is created with the forge's CLI and the person's own login, no stored token. |
| Change workspace sync | `crates/core/src/application/space_sync.rs`, `crates/cli/src/space.rs`, `crates/daemon/src/server.rs` (`follow_workspace`) | Git's own authentication, no stored credential; never commit invalid, secret-like, or oversized files; a conflict keeps both versions; a partial machine keeps lazy catalog entries; background work never prompts or touches local changes. |
| Change local secrets | `crates/core/src/application/secrets.rs`, `adapters/keystore.rs`, `domain/redact.rs`, `crates/cli/src/secret.rs`, `crates/daemon/src/tasks/launch.rs` (`give_secrets`) and `supervise.rs`, `crates/daemon/src/api/secrets.rs` | The loopback API is write-only and never on the peer listener; the server's store comes from its `Config` (`keystore`), the system's in the daemon, memory in tests, so no test writes a real store. A value lives only in the system's store or the user-only file of machine state; never in the workspace, a commit, the index, a log, an error, an MCP answer, or a peer answer; read from a hidden prompt or stdin, never an argument; the workspace holds descriptions only; the file fallback is said where it is used; values go only to processes Igris launches for a project in the secret's scope, chosen on the node that runs them, and are redacted as output is captured, before any log, result, or answer. |
| Change ideas | `crates/core/src/application/ideas.rs`, `crates/cli/src/idea.rs` | An idea is a typed workspace file, never a task; it is checked for secrets and size; packages count waiting ideas, never show them. |
| Change the focus | `crates/core/src/adapters/focus.rs`, `crates/mcp/src/tools/focus.rs`, `crates/cli/src/focus.rs` | One project at a time per session; switching never carries one project's context or record into another; the focus file holds a project id only. |
| Change messages to tasks | `crates/core/src/domain/task.rs` (`Message`), `adapters/inbox.rs`, `crates/daemon/src/tasks/control.rs`, `crates/mcp/src/tools/messages.rs` | A message carries its sender, stays bounded, is refused when secret-like, and reaches the agent as data; delivery is local and once; peers need `control`. |
| Change workspace access for peers | `crates/core/src/application/workspace.rs`, `adapters/workspace_fs.rs` | Paths stay in the project; never follow links; secret-like files and policy-denied paths never come back; keep search streaming and every answer bounded, with no whole-file size cutoff. Serve peers only: local agents keep their native tools. |
| Change Git facts | `crates/core/src/adapters/git.rs` | Read only and best effort: outside a repository, return nothing. |
| Add installation or update behavior | `install/` and `docs/distribution.md` | Keep installed binaries and machine data separate. |
| Add or change a harness | `harnesses/<name>/`, listed in `crates/cli/src/harnesses.rs` | Export a `HARNESS` descriptor: its configuration directory, a `setup` (files, registrations, manual steps, notes) and, when it has a project file, an `Adapter` (file, render, gaps), and an `executor` describing its headless run; reuse `crates/harness` for ownership and writes (`setup/`: JSON lists in `mod.rs`, `toml_keys`, `whole` files, CLI `registration`s). Report what the harness cannot enforce. |
| Evolve Igris locally | `docs/evolution.md` | Keep shared changes as patches against public upstream; build candidates before activation. |

## Session record contract

- A session record is a living document. Each `igris_session_save` call is a partial update; nothing waits for the end of a task.
- History fields (`done`, `decisions`) are appended and capped; current-state fields replace their previous value when sent.
- Igris computes facts (harness, project, branch, commits, changed files) from Git; the model supplies only the narrative.
- Records hold summaries. Updates that exceed a field limit or contain a value that looks like a secret are refused whole.
- A server reads records of its own project only. Record ids and folder names are checked before any path is built.

## Contribution guidance for people and LLMs

Before editing a module, follow the call path and identify the invariant it owns. Put capability logic behind the application interface and route every entry point through it. Keep dependencies flowing toward `igris-core`; core must not depend on CLI, protocol packages, installers, harnesses, or machine-specific configuration. Update this map when module responsibilities or invariants change.

Do not introduce a trait or extension point for hypothetical variation. Create a seam when a second implementation or multiple real entry points need it. Errors currently use strings; a typed error model should be introduced in one coherent change so internal diagnostics and harness-facing messages do not get mixed.

## Current gaps

There is no persistent code index, memory sync across machines, Git synchronization, or write capability yet. The memory index (core `adapters/memory_index` and `application/memory`) is SQLite FTS5 derived data next to the registry; the CLI, the MCP server, and the daemon each call it directly. The daemon serves the HTTP API, runs background jobs, and supervises tasks (`crates/daemon/src/tasks/`) with executors described by each harness crate; `igris setup` makes it start at logon (`crates/cli/src/autostart.rs`), and `igris update` restarts it. Policies are applied to Claude Code as generated deny and ask rules, and `igris hook pre-tool-use` serves pre-tool decisions to Claude Code, Codex, and Hermes Agent. OpenCode receives generated policies statements and Codex an Igris-owned rules file; `igris doctor` reports drift and unenforced rules. Session records live in the memory folder; `igris_context`, `igris context resolve`, and `igris hook session-start` serve the bounded context package. `igris setup` adds the MCP server and hooks to user harness configuration, through the `harnesses/<name>` setups and the ownership machinery in `crates/harness`.
