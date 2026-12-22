# Architecture map

Igris is a product repository and Cargo workspace. The CLI, capability core, and harness protocols are separate packages. A persistent daemon is a future runtime package, not the definition of the whole system.

```text
crates/igris-cli/          user-facing `igris` executable and command dispatch
crates/igris-core/         domain rules, application operations, local adapters
crates/igris-evolution/    source worktrees, change-set export, patch replay, candidate builds
crates/igris-protocol-mcp/ MCP stdio transport and message mapping
crates/igris-protocol-hooks/ harness pre-tool hook payloads and responses
integrations/shared/      Igris-owned harness config (merged JSON lists or owned files), Git check, writes, doctor
integrations/claude-code/  Claude Code permission rules generated from Igris policies
integrations/opencode/     OpenCode policies statements generated from Igris policies
integrations/codex/        Codex prefix rules in an Igris-owned rules file
docs/                     product architecture, decisions, and distribution
.github/                  source CI and release automation
install/                  future end-user installers and update bootstrap
```

`igris-cli` and protocol packages call operations in `igris-core`. The core owns capability behavior and invariants; entry points translate user or protocol input and format results. Do not put workspace access policy or business rules in a protocol adapter.

The current CLI process hosts MCP over stdio when invoked with `igris mcp serve`. Add `crates/igris-daemon` when a long-running user process, lifecycle management, and background jobs are implemented. Keep setup, installation, harness integration, project repositories, and machine data as separate parts of the product system; none belongs inside the daemon package by default.

## Where changes belong

| Change | Start here | Keep in mind |
|---|---|---|
| Add a CLI command | `crates/igris-cli/src/cli/` | Call an application operation; do not duplicate its rules. |
| Add a shared capability | `crates/igris-core/src/application/` | Keep the use case and its invariants in one place. |
| Change registry structure or validation | `crates/igris-core/src/domain/registry.rs` | Keep rules independent of TOML and machine paths. |
| Change registry persistence | `crates/igris-core/src/adapters/registry_file.rs` | Keep filesystem and TOML details here. |
| Change MCP translation or stdio | `crates/igris-protocol-mcp/` | Translate MCP messages to core operations; never grant extra privileges. |
| Change control policy rules | `crates/igris-core/src/domain/policy.rs` and `application/policy.rs` | Decisions stay deny, ask, or no objection; never add an allow. |
| Change project traversal or reads | `crates/igris-core/src/adapters/workspace_fs.rs` and `application/workspace.rs` | Preserve workspace scoping, ignore behavior, bounded output, and secret exclusions. |
| Add installation or update behavior | `install/` and `docs/distribution.md` | Keep installed binaries and machine data separate. |
| Add harness-specific setup | `integrations/<harness>/` | Provide an `Adapter` (file, render, gaps); reuse `integrations/shared` for ownership and writes. Report what the harness cannot enforce. |
| Evolve Igris locally | `docs/evolution.md` | Keep shared changes as patches against public upstream; build candidates before activation. |

## Workspace traversal contract

- The checkout remains the source of truth. Search results are references into that checkout.
- The walker honors `.ignore`, `.gitignore`, `.git/info/exclude`, and the user's global Git ignore rules. Standard generated and dependency directories are also excluded.
- Hidden project configuration is included, while version-control, credential, dependency, and generated directories are skipped. Symbolic links are not followed.
- There is no fixed whole-file size cutoff for search. The walker filters paths before opening files, and the searcher processes line-oriented input without loading the whole file into a string.
- File reads use a requested line window and a response byte ceiling. This keeps large files navigable without returning a whole file to the model.
- Secret-like file names and secret/credential directories are excluded. This is a defense in depth; it does not replace the harness's project permissions.
- Search traverses files concurrently; retained results are sorted by path and line and have explicit caps.

These settings provide responsive ad hoc search. They are not the planned persistent, incremental per-repository code index. Repeated queries over very large repositories should move to that local index so they do not rescan every source file.

## Contribution guidance for people and LLMs

Before editing a module, follow the call path and identify the invariant it owns. Put capability logic behind the application interface and route every entry point through it. Keep dependencies flowing toward `igris-core`; core must not depend on CLI, protocol packages, installers, harnesses, or machine-specific configuration. Update this map when module responsibilities or invariants change.

Do not introduce a trait or extension point for hypothetical variation. Create a seam when a second implementation or multiple real entry points need it. Errors currently use strings; a typed error model should be introduced in one coherent change so internal diagnostics and harness-facing messages do not get mixed.

## Current gaps

There is no persistent code index, memory store, background job manager, Git synchronization, write capability, HTTP API, or user-level daemon yet. Policies are applied to Claude Code as generated deny and ask rules, and `igris hook pre-tool-use` serves pre-tool decisions to Claude Code, Codex, and Hermes Agent. OpenCode receives generated policies statements and Codex an Igris-owned rules file; `igris doctor` reports drift and unenforced rules. There is no hook installation command yet.
