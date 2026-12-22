# Architecture map

Igris is a local backend. Harnesses and the CLI are entry points; application operations own capabilities, domain modules own invariants, and adapters perform concrete I/O.

```text
main.rs                 binary startup
cli/                    human-facing commands
protocols/mcp.rs        MCP stdio transport and message mapping
application/            Igris operations used by entry points
domain/                 registry and model-profile rules
adapters/               TOML and workspace filesystem I/O
```

An operation should follow `entry point → application → domain/adapter`. Keep the protocol layer responsible for translating MCP messages. Do not put workspace access policy or business rules in a protocol adapter.

## Where changes belong

| Change | Start here | Keep in mind |
|---|---|---|
| Add a CLI command | `src/cli/` | Call an application operation; do not duplicate its rules. |
| Add a capability shared by harnesses | `src/application/` | Keep the use case and its invariants in one place. |
| Change registry structure or validation | `src/domain/registry.rs` | Keep rules independent of TOML and machine paths. |
| Change registry persistence | `src/adapters/registry_file.rs` | Keep filesystem and TOML details here. |
| Add a harness transport | `src/protocols/` | Translate the protocol to application operations; never grant extra privileges. |
| Change project traversal or reads | `src/adapters/workspace_fs.rs` and `src/application/workspace.rs` | Preserve workspace scoping, ignore behavior, bounded output, and secret exclusions. |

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

Before editing a module, follow the call path and identify the invariant it owns. Put capability logic behind the application interface and route every entry point through it. Update this map when module responsibilities or invariants change.

Do not introduce a trait or extension point for hypothetical variation. Create a seam when a second implementation or multiple real entry points need it. Errors currently use strings; a typed error model should be introduced in one coherent change so internal diagnostics and harness-facing messages do not get mixed.

## Current gaps

There is no persistent code index, memory store, background job manager, Git synchronization, write capability, HTTP API, or user-level daemon yet. Codex and OpenCode configuration is separate from this crate, and registering MCP does not prove that all harness-local capabilities are routed through Igris.
