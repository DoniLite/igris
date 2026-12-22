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

The executable is `target/release/igris.exe` on Windows and `target/release/igris` on Linux and macOS. Its source package is `crates/igris-cli`.

## Use as an MCP server

Run the server from the root of a project checkout:

```powershell
igris mcp serve
```

The current workspace becomes the read scope. To select it explicitly:

```powershell
igris mcp serve --root C:\work\example
```

The MCP tools are:

- `igris_workspace_files`: list up to 100 source-like text paths.
- `igris_workspace_search`: search literal text and return matching line snippets.
- `igris_file_read`: read a bounded line window from a text file, including files larger than 1 MB.

Traversal honors `.gitignore`, `.ignore`, global Git exclusions, and Igris's generated and secret-like path exclusions. It does not follow symbolic links. Search uses ripgrep's parallel file walker and line searcher; it streams large files rather than loading each file into memory. File reads accept `start_line` and `line_count` and cap each response by lines and bytes.

## Architecture and status

See [ARCHITECTURE.md](ARCHITECTURE.md) for the module map and contribution rules, [docs/architecture.md](docs/architecture.md) for the intended system architecture and current implementation gaps, and [docs/evolution.md](docs/evolution.md) for agent-driven local changes and cross-machine synchronization.

Igris does not replace a harness's native tools. It observes actions, adds per-context restrictions through each harness's documented configuration, and never overrides the harness's own rules; the policy engine exists, but applying it to harnesses is in progress. The current MCP tools are read-only; writes, command execution, Git operations, persistent indexing, memory, model-profile application, and a background daemon are future work.

## Contributing

Read [CONTRIBUTING.md](CONTRIBUTING.md) before opening a change. Code and project documentation use English. Keep each capability's rules in one application module and expose that operation through the supported harness interfaces.

## License

Igris is licensed under the [MIT License](LICENSE).
