# Igris

Igris is a local control plane for AI coding harnesses. It is designed to give harnesses a shared, extensible way to discover project context and use local capabilities while leaving model conversations under the harness's control.

The current prototype provides a Rust CLI, a read-only MCP server for workspace file discovery/search/bounded reads, and isolated source-evolution commands that export shared patch sets and build candidates. The larger architecture—including persistent code indexes, shared memory, official installation, and candidate activation—is under active development.

## Build

Igris's supported user installation and update flow is defined in [Distribution and updates](docs/distribution.md). Prebuilt releases and the self-update command are planned; the current prototype still requires building from source. The source is a Cargo workspace with separate CLI, capability core, and MCP protocol packages.

Install a current stable Rust toolchain, then run:

```powershell
cargo fmt --check
cargo check
cargo build --release
```

The executable is `target/release/igris.exe` on Windows and `target/release/igris` on Linux and macOS. Its source is `crates/cli` (package `igris-cli`).

## Install

Windows (PowerShell):

```powershell
irm https://github.com/DoniLite/igris/releases/latest/download/install.ps1 | iex
```

Linux and macOS:

```sh
curl -fsSL https://github.com/DoniLite/igris/releases/latest/download/install.sh | sh
```

The installers verify each download against the release's `SHA256SUMS`, and its build provenance when the GitHub CLI (`gh`) is installed. Update later with `igris update` (`igris update --check` only reports). See [docs/distribution.md](docs/distribution.md).

## Set up the harnesses

```powershell
igris setup            # preview
igris setup --apply    # write
```

Igris adds its MCP server and hooks to the user configuration of Claude Code, Codex, and OpenCode, changing only entries it owns: hooks and MCP server entries in their files, Codex's `config.toml` edited in place, and Claude Code's MCP server registered through the `claude` CLI. It prints what it cannot write itself, Hermes's `config.yaml` entries. It also makes the daemon start at logon, without elevation: a `HKCU` Run value on Windows, a systemd user unit on Linux, a LaunchAgent on macOS. `igris setup --remove --apply` takes its entries out. See [docs/harnesses.md](docs/harnesses.md).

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

- `igris_context`: where the project stands, in about 8 KB at most: branch, context policy, instruction files present (listed, not copied), the latest session handoff with the commits and uncommitted changes since, and earlier sessions. The same package is printed by `igris context resolve [--cwd PATH] [--json]`.
- `igris_session_save`: update this session's living record with a partial update. `done` and `decisions` are appended; `title`, `goal`, `status`, `next_steps`, `open_questions`, and `notes` replace their current value. Igris adds the harness, project, branch, start and current commits, and changed files itself.
- `igris_session_read`: read a record of the current project by id, to resume another session's work.
- `igris_memory_search`: search session records and documents of the current project's organization and the `shared` scope, never another organization's.

Records live in the memory folder (`[memory] path` in the registry, `memory/` next to the registry by default), under `sessions/<organization>/<project>/<id>/`. They hold summaries only: never prompts, transcripts, tool output, or values that look like secrets.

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

Igris nodes on several machines (a laptop, a cloud instance) talk to each other directly, over a network you provide (LAN, VPN, tailnet). Each node has an identity: an Ed25519 key and a self-signed certificate in `node/` next to the registry. Peers connect with TLS 1.3 and mutual authentication, each pinning the other's certificate fingerprint; there is no certificate authority.

```powershell
igris node init --id laptop --listen 100.64.0.5:7843
igris node pair                     # prints this node's pairing code
igris node pair igris-pair:...      # records the other node, prints this node's code for it
igris node grant cloud-1 --organization Gurren --capability context,tasks
igris node peers                    # reachability and grants
```

A peer may do nothing until you grant it capabilities (`context`, `workspace`, `tasks`, `control`) for an organization. The registry is read at every connection, so `igris node revoke` and `igris node unpair` apply at once. Every peer request is recorded in `node/audit.log`. The pairing code holds no secret, only the node's id, address, and fingerprint: pass it by a channel you trust, since whoever's code you enter is the node you pin.

## Daemon and HTTP API

`igris daemon start` runs a user-level daemon that serves a versioned HTTP API on 127.0.0.1 for dashboards and other local clients: projects, context, sessions, policy decisions, doctor, memory search, and background jobs. Requests need the bearer token the daemon writes next to the registry. `igris daemon status` and `igris daemon stop` manage it. The MCP server and hooks never depend on it. See [docs/api.md](docs/api.md).

## Architecture and status

See [ARCHITECTURE.md](ARCHITECTURE.md) for the module map and contribution rules, [docs/architecture.md](docs/architecture.md) for the intended system architecture and current implementation gaps, and [docs/evolution.md](docs/evolution.md) for agent-driven local changes and cross-machine synchronization.

Igris does not replace a harness's native tools. It observes actions, adds per-context restrictions through each harness's documented configuration, and never overrides the harness's own rules; the policy engine exists, but applying it to harnesses is in progress. The MCP tools resolve context, keep session records, and search the memory index, and `igris hook session-start` gives Claude Code and Codex the context package when a session starts; the daemon serves the same capabilities over a loopback HTTP API. Model-profile application is future work.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a change. Code and project documentation use English. Keep each capability's rules in one application module and expose that operation through the supported harness interfaces.

## License

Igris is licensed under the [MIT License](LICENSE).
