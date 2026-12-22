# System architecture

Igris is a local control plane for coding harnesses. Harnesses remain responsible for model conversations. Igris provides shared local capabilities—project context, code discovery, tools, memory, and managed jobs—through documented harness interfaces.

## Product source and machine-local state

The public source repository contains reusable product code and public documentation. It contains no project codebase, effective machine registry, organization context, local path map, or credentials.

Each machine has separate local state: harness configuration, a machine registry, project checkouts and indexes, and runtime state. These are not copied into the source repository. The workbench is maintained outside this repository.

## Target topology

```text
Igris product repository
  ├─ CLI package: setup, diagnostics, updates, command dispatch
  ├─ core package: capabilities, policy checks, domain rules
  ├─ protocol packages: MCP and other supported harness interfaces
  ├─ installer and release automation
  └─ harness integration adapters

Installed on each machine
  ├─ CLI and, when needed, a separate daemon runtime
  ├─ one machine-local registry and rebuildable indexes
  └─ project checkouts kept in their own repositories
```

The daemon is a runtime in this system, not the system itself. It may host long-lived jobs and a loopback API; installation, updates, CLI workflows, harness adapters, project checkouts, and machine data have their own ownership and lifecycle.

The local registry describes which repositories, tools, contexts, and model profiles a machine uses. It does not contain project source. Each project remains in its own Git checkout; indexing operates on the checkout and is rebuilt locally.

## Installation and updates

Igris is installed per user from a stable release and updated through its own CLI, independently of harness updates. Harnesses point to a stable Igris executable path, while machine registry and index data live outside the installation directory. See [Distribution and updates](distribution.md) for the release, verification, setup, and uninstall contract, and [Local Igris evolution](evolution.md) for agent-driven source changes shared across machines.

## Data and trust rules

- Native harness tools (reads, edits, search, shell) stay in the harness. Igris keeps control in layers: a static floor of deny/ask rules generated into each harness's documented configuration and enforced by the harness; a dynamic pre-tool decision through official hooks; observation through hook events, Git, and the file system; and reconciliation of generated against actual configuration. Security never depends on a hook alone.
- Igris never overrides harness rules. A policy decision is deny, ask, or no objection; Igris never grants an explicit allow, and it changes only the harness configuration entries it owns. Harness, organization-managed, and user settings remain authoritative.
- Capabilities that Igris owns (context, memory, code index, managed jobs, registry sync) are used through an officially supported Igris interface.
- Model conversation requests remain in the harness. Igris may apply a model profile through documented harness configuration or launch options, but does not proxy prompts or read credential values.
- Project code is indexed locally, including relevant uncommitted changes. Index results are scoped to the active organization and repository and are derived data, not a replacement for the checkout.
- Shared memory contains documented summaries and handoffs, not raw prompts or raw session traces.
- Per-machine paths, credentials, organization context, registry state, and index data stay outside the public source repository.
- Igris does not elevate harness privileges or bypass harness, organization, or operating-system controls.
- Agent-driven Igris changes are versioned in a shared patch series and built as candidates before activation. Upstream updates replay that series; they do not erase local edits.

## Current implementation

The Cargo workspace currently contains `igris-core` for domain/application behavior and local adapters, `igris-protocol-mcp` for the read-only MCP stdio transport, and `igris-cli` for registry initialization/validation and model-profile resolution. Search honors Git and ripgrep ignore files and uses ripgrep's parallel walker and streaming line searcher; it does not impose a 1 MB whole-file cutoff.

The following target modules are not implemented yet: persistent incremental code index, memory, Git sync, job orchestration, HTTP API, background daemon, write operations, model-profile application, and applying policies to harnesses (generated configuration, pre-tool hook, drift check). The per-context policy engine exists. The current file search rescans the active checkout per query; very large repositories need the planned local index.

## Evolution rule

Keep harness transports thin. Put each capability's behavior and invariants in an application operation, and make every entry point call that operation. Add a new seam when a real second implementation or caller needs it. Keep machine-specific state separate from the reusable source tree.
