<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/igris-wordmark.svg">
    <img alt="igris" src="assets/brand/igris-wordmark-light.svg" width="240" height="120">
  </picture>
</h1>

[![Rust CI](https://github.com/DoniLite/igris/actions/workflows/ci.yml/badge.svg)](https://github.com/DoniLite/igris/actions/workflows/ci.yml)
[![Latest tag](https://img.shields.io/github/v/tag/DoniLite/igris?sort=semver&label=tag)](https://github.com/DoniLite/igris/tags)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

Igris is a local control plane for AI coding harnesses. It gives Claude Code, Codex, OpenCode, Hermes Agent, and Antigravity CLI one shared place for your project context, your rules, and the work they hand to each other, on one machine or across several. Each harness keeps its model, its tools, and its own permissions.

> **Status: 0.x, released.** The tag badge above shows the latest version, and the [changelog](CHANGELOG.md) what each one changed. Releases in 0.x keep your files, the MCP tools, and the documented commands working; a change that breaks one comes with a migration and a deprecation period. [Releases and compatibility](docs/releases.md) says exactly what is promised.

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

You need Git and at least one supported harness, signed in. [Getting started](docs/getting-started.md#prerequisites) lists every prerequisite.

On Windows, run this in PowerShell (not the Command Prompt):

```powershell
irm https://github.com/DoniLite/igris/releases/latest/download/install.ps1 | iex
```

On Linux or macOS, in a shell:

```sh
curl -fsSL https://github.com/DoniLite/igris/releases/latest/download/install.sh | sh
```

The scripts verify the download against the release's `SHA256SUMS`, and its build provenance when the GitHub CLI is signed in. Open a new terminal, then connect your harnesses and create your workspace:

```sh
igris setup              # preview what would change
igris setup --apply      # add the MCP server and hooks; start the daemon at logon
igris space start        # guided first run: create or join a workspace, find your projects
```

Open any connected harness in one of your projects and ask it what the project is about: it reads the context package through `igris_context`. `igris setup --remove --apply` takes every Igris entry out again. `igris update` installs the next release.

To build from source instead, with a current stable Rust toolchain: `git clone https://github.com/DoniLite/igris`, then `cargo build --release` in it (`target/release/igris`, `igris.exe` on Windows).

## Learn more

- [Getting started](docs/getting-started.md): from install to a first task in a few minutes.
- [Overview](docs/index.md) and [concepts](docs/concepts.md): how the pieces fit, and the words Igris uses.
- Guides, one per task: [context and memory](docs/guides/context-and-memory.md), [workspace](docs/guides/workspace.md), [skills](docs/guides/skills.md), [MCP servers](docs/guides/mcp.md), [kits](docs/guides/kits.md), [secrets](docs/guides/secrets.md), [tasks and fleet](docs/guides/tasks-and-fleet.md), [machines and grants](docs/guides/machines-and-grants.md), [organizations](docs/guides/organizations.md), [integrations](docs/guides/integrations.md), [ideas and focus](docs/guides/ideas-and-focus.md), [extensions](docs/guides/extensions.md), and [updating and evolving Igris](docs/guides/updating-and-evolving.md).
- Reference: [CLI](docs/reference/cli.md), [MCP tools](docs/reference/mcp.md), [HTTP API](docs/reference/api.md), [harness setup](docs/reference/harnesses.md), [workspace formats](docs/reference/formats/workspace.md), and [kit manifests](docs/reference/formats/kits.md).
- [Security](docs/security.md), [releases and compatibility](docs/releases.md), and the [CHANGELOG](CHANGELOG.md).

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) and [ARCHITECTURE.md](ARCHITECTURE.md) before opening a change. Code and documentation are in English, and commit messages follow Conventional Commits. Report vulnerabilities privately, as [SECURITY.md](SECURITY.md) describes.

## License

Igris is licensed under the [MIT License](LICENSE).
