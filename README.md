# Igris

[![Rust CI](https://github.com/DoniLite/igris/actions/workflows/ci.yml/badge.svg)](https://github.com/DoniLite/igris/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Igris is a local control plane for AI coding harnesses. It gives Claude Code, Codex, OpenCode, Hermes Agent, and Antigravity CLI one shared place for your project context, your rules, and the work they hand to each other, on one machine or across several. Each harness keeps its model, its tools, and its own permissions.

> **Status: pre-release.** Igris is approaching its first release, v0.1.0. Until then, build it from source; the install scripts below work from that release on. Formats and interfaces may still change.

## What it does

- **Project context for every harness.** One MCP server gives any harness the same context package: the project's own instruction files first, your rules, the context policy, and where the last session stopped. Sessions keep a living record, updated as they work, so the next session, in any harness, picks up from there.
- **A workspace you own.** Your rules, contexts (a company, a client, personal work), projects, documents, and kits live in a Git repository of plain files, on any remote. Other machines join it with a partial clone and fetch documents on demand.
- **Tasks across harnesses.** An agent can start another harness on a task in its own Git worktree, follow it, message it, and stop it. Sessions you start by hand show up as tasks too.
- **Several machines.** Igris nodes on a laptop, a second machine, or a server pair over mutual TLS with pinned keys, and share context, checkouts, and tasks only within the grants you give, per organization, project, or session. One instruction can go to several nodes, or to the least busy one, and `igris fleet` follows them all.
- **Kits.** A kit packages a script or a CLI with its runtime (mise tools, a pinned Docker image, or what the machine has) and a manifest of its functions. Agents call kits through Igris; each runs in its own environment, with only the variables it declares, a time limit, and bounded output. Kits travel with your workspace, an organization can offer kits to its contributors, and you can add a kit someone else published; a kit from someone else runs only after you accept its version. CI/CD helpers, deploy steps, or document tools become kits instead of features.
- **Secrets, kept local.** Secrets you give Igris stay in the system's credential store, are never synced or sent to a model, and reach only the processes Igris launches for the matching project, with their values redacted from whatever comes back.

## What it never does

- It never proxies model conversations and never reads a harness's credentials.
- It never overrides a harness's rules. Its policy decisions are deny, ask, or no objection, never an allow, and it changes only the configuration entries it owns.
- It does not route a harness's native tools (reads, edits, search, shell) through itself.
- It never syncs a secret. Each machine receives its secrets from you, explicitly.

## Supported harnesses

| Harness | Context (MCP) | Hooks | Tasks |
| --- | --- | --- | --- |
| Claude Code | registered by `igris setup` | session start, pre-tool policy, session observation | `claude -p` |
| Codex | registered by `igris setup` | session start, pre-tool policy, session observation | `codex exec` |
| OpenCode | registered by `igris setup` | none; policies through `igris policy apply` | `opencode run` |
| Hermes Agent | snippet printed by `igris setup` | pre-tool policy, session observation | `hermes chat` |
| Antigravity CLI (`agy`) | registered by `igris setup` | session start, pre-tool policy, observation | `agy` |

Any other harness or script can run tasks too: declare it as an executor in the registry.

## Quick start

Build from source with a current stable Rust toolchain:

```sh
git clone https://github.com/DoniLite/igris
cd igris
cargo build --release      # target/release/igris(.exe)
```

From v0.1.0, install a release instead; the scripts verify each download against the release's `SHA256SUMS`:

```powershell
irm https://github.com/DoniLite/igris/releases/latest/download/install.ps1 | iex       # Windows
```

```sh
curl -fsSL https://github.com/DoniLite/igris/releases/latest/download/install.sh | sh  # Linux, macOS
```

Then connect your harnesses and create your workspace:

```sh
igris setup              # preview what would change
igris setup --apply      # add the MCP server and hooks; start the daemon at logon
igris space start        # guided first run: create or join a workspace, find your projects
```

Open any connected harness in one of your projects and ask it what the project is about: it reads the context package through `igris_context`. `igris setup --remove --apply` takes every Igris entry out again.

## Learn more

- [Getting started](docs/getting-started.md): from install to a first task in a few minutes.
- [Guide](docs/guide.md): the MCP tools, the workspace, kits, secrets, memory, nodes and grants, organization sharing, tasks, extensions, and ideas.
- [Integrations](docs/integrations.md): how agents set up reactions to forge issues, CI, or a schedule with kits.
- [Harnesses](docs/harnesses.md): what `igris setup` writes for each harness, and how policies apply.
- [HTTP API](docs/api.md): the daemon's loopback API.
- [Workspace formats](docs/formats/workspace.md) and [kit manifests](docs/formats/kits.md).
- [Releases and compatibility](docs/releases.md): what a release contains, what never breaks, and how changes ship.
- [Distribution and updates](docs/distribution.md), [architecture](docs/architecture.md), and [source evolution](docs/evolution.md).
- [CHANGELOG](CHANGELOG.md).

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) and [ARCHITECTURE.md](ARCHITECTURE.md) before opening a change. Code and documentation are in English, and commit messages follow Conventional Commits. Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes.

## License

Igris is licensed under the [MIT License](LICENSE).
