# System architecture

Igris is a local control plane for coding harnesses. Harnesses remain responsible for model conversations. Igris provides shared local capabilities—project context, code discovery, tools, memory, and managed jobs—through documented harness interfaces.

## Development and machine-local experimentation

The public source repository contains reusable product code and public documentation. It contains no project codebase, effective machine registry, organization context, local path map, or credentials.

Each machine has a separate local experiment surface: harness configuration, a machine registry, checkouts and indexes, and runtime state. These are not copied into the source repository. The workbench is maintained outside this repository.

## Target topology

```text
Codex / OpenCode / other harnesses
        │ documented local interfaces
        ▼
Igris local daemon
  ├─ CLI and loopback API
  ├─ MCP transport
  ├─ capability and policy checks
  ├─ context and memory operations
  ├─ local code indexes, scoped by organization and repository
  └─ asynchronous setup and job orchestration
        │
        ├─ private Igris source: shared tools, schema, public code
        ├─ separate project checkouts: source-of-truth code
        └─ machine-local registry and rebuildable indexes
```

The local registry describes which repositories, tools, contexts, and model profiles a machine uses. It does not contain project source. Each project remains in its own Git checkout; indexing operates on the checkout and is rebuilt locally.

## Data and trust rules

- All harness-local capabilities configured for Igris must use an officially supported Igris interface. A missing capability is an Igris implementation gap, not a reason to silently bypass Igris.
- Model conversation requests remain in the harness. Igris may apply a model profile through documented harness configuration or launch options, but does not proxy prompts or read credential values.
- Project code is indexed locally, including relevant uncommitted changes. Index results are scoped to the active organization and repository and are derived data, not a replacement for the checkout.
- Shared memory contains documented summaries and handoffs, not raw prompts or raw session traces.
- Per-machine paths, credentials, organization context, registry state, and index data stay outside the public source repository.
- Igris does not elevate harness privileges or bypass harness, organization, or operating-system controls.

## Current implementation

The crate currently contains a CLI for registry initialization/validation and model-profile resolution, plus an MCP stdio server for read-only workspace file listing, search, and bounded reads. Search honors Git and ripgrep ignore files and uses ripgrep's parallel walker and streaming line searcher; it does not impose a 1 MB whole-file cutoff.

The following target modules are not implemented yet: persistent incremental code index, memory, Git sync, job orchestration, HTTP API, background daemon, write operations, model-profile application, and complete exclusive harness routing. The current file search rescans the active checkout per query; very large repositories need the planned local index.

## Evolution rule

Keep harness transports thin. Put each capability's behavior and invariants in an application operation, and make every entry point call that operation. Add a new seam when a real second implementation or caller needs it. Keep machine-specific experiments separate from the reusable source tree.
