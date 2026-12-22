# Architecture map

Igris is a product repository and Cargo workspace. The CLI, capability core, and harness protocols are separate packages. The daemon is one runtime package, not the definition of the whole system.

```text
crates/igris-cli/          user-facing `igris` executable and command dispatch
crates/igris-core/         domain rules, application operations, local adapters
crates/igris-daemon/       user-level daemon: loopback HTTP API (token, Host check), runtime files, lifecycle
crates/igris-evolution/    source worktrees, change-set export, patch replay, candidate builds
crates/igris-protocol-mcp/ MCP stdio transport and message mapping
crates/igris-protocol-hooks/ harness hook payloads and responses (pre-tool, session start)
integrations/shared/      Igris-owned harness config (JSON lists and keys, TOML keys, owned files, CLI registrations), Git check, writes, setup, doctor
integrations/claude-code/  Claude Code permission rules from Igris policies; user hooks setup
integrations/opencode/     OpenCode policies statements from Igris policies; MCP server setup
integrations/codex/        Codex prefix rules in an Igris-owned rules file; user hooks setup
integrations/hermes/       Hermes setup snippet (config.yaml is not rewritten)
docs/                     product architecture, decisions, and distribution
.github/                  source CI and release automation
install/scripts/          end-user installers (PowerShell, POSIX shell), published with each release
install/update/           release download, checksum check, and self-replacement for `igris update`
```

`igris-cli` and protocol packages call operations in `igris-core`. The core owns capability behavior and invariants; entry points translate user or protocol input and format results. Do not put workspace access policy or business rules in a protocol adapter.

The current CLI process hosts MCP over stdio when invoked with `igris mcp serve`. `crates/igris-daemon` is the long-running user process: `igris daemon run` from the same executable, serving the loopback HTTP API documented in [docs/api.md](docs/api.md). MCP and hooks do not depend on it. Keep setup, installation, harness integration, project repositories, and machine data as separate parts of the product system; none belongs inside the daemon package by default.

## Where changes belong

| Change | Start here | Keep in mind |
|---|---|---|
| Add a CLI command | `crates/igris-cli/src/cli/` | Call an application operation; do not duplicate its rules. |
| Add a shared capability | `crates/igris-core/src/application/` | Keep the use case and its invariants in one place. |
| Change registry structure or validation | `crates/igris-core/src/domain/registry.rs` | Keep rules independent of TOML and machine paths. |
| Change registry persistence | `crates/igris-core/src/adapters/registry_file.rs` | Keep filesystem and TOML details here. |
| Change MCP translation or stdio | `crates/igris-protocol-mcp/` | Translate MCP messages to core operations; never grant extra privileges. |
| Change the HTTP API or daemon lifecycle | `crates/igris-daemon/` and `docs/api.md` | Translate HTTP to core operations; keep loopback, token, and Host checks; additive changes stay in `/v1`. |
| Change control policy rules | `crates/igris-core/src/domain/policy.rs` and `application/policy.rs` | Decisions stay deny, ask, or no objection; never add an allow. |
| Change session records | `crates/igris-core/src/domain/session.rs`, `application/session.rs`, and `adapters/session_store.rs` | Records are living documents updated in parts; keep size limits and secret checks. |
| Change the context package | `crates/igris-core/src/domain/context.rs` and `application/context.rs` | Every section keeps an item cap and a character budget; list instruction files, never copy them; read only the project's organization. |
| Change Git facts | `crates/igris-core/src/adapters/git.rs` | Read only and best effort: outside a repository, return nothing. |
| Add installation or update behavior | `install/` and `docs/distribution.md` | Keep installed binaries and machine data separate. |
| Add harness-specific setup | `integrations/<harness>/` | Provide an `Adapter` (file, render, gaps) for policies and a `setup` (files, manual steps, notes) for user configuration; reuse `integrations/shared` for ownership and writes. Report what the harness cannot enforce. |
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

There is no persistent code index, memory sync across machines, Git synchronization, or write capability yet. The memory index (`igris-core` `adapters/memory_index` and `application/memory`) is SQLite FTS5 derived data next to the registry; the CLI, the MCP server, and the daemon each call it directly. The daemon serves the HTTP API and runs background jobs; `igris setup` makes it start at logon (`crates/igris-cli/src/cli/autostart.rs`), and `igris update` restarts it. Policies are applied to Claude Code as generated deny and ask rules, and `igris hook pre-tool-use` serves pre-tool decisions to Claude Code, Codex, and Hermes Agent. OpenCode receives generated policies statements and Codex an Igris-owned rules file; `igris doctor` reports drift and unenforced rules. Session records live in the memory folder; `igris_context`, `igris context resolve`, and `igris hook session-start` serve the bounded context package. `igris setup` adds the MCP server and hooks to user harness configuration, through `integrations/<harness>` setups and the ownership machinery in `integrations/shared`.
