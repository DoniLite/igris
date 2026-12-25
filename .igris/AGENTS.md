# Rules for agents working on Igris

Follow the repository's [AGENTS.md](../AGENTS.md) and read [ARCHITECTURE.md](../ARCHITECTURE.md) before changing module responsibilities. This file adds what matters for releases.

## Public surfaces

These are promises to the people using Igris ([docs/releases.md](../docs/releases.md#public-surfaces)):

- files a person owns: `registry.toml`, workspace typed files (`schema = 1`), skill folders and their `skill.toml` (with its `[source]`), MCP server files `mcp/<id>.toml`, `kit.toml`, `.igris/` files, secret declarations, `igris.install.toml`;
- what harnesses see: MCP tool names, parameters, and result shapes; what `igris setup` writes and removes, including the skills it installs and the project MCP files it writes in checkouts (`.mcp.json`, `.codex/config.toml`, `opencode.json`, `.agents/mcp_config.json`); hook commands and answers;
- what scripts see: documented CLI commands, flags, and exit status; the loopback API under `/v1`; `IGRIS_*` variables for kits and tasks;
- the peer API and pairing between nodes.

Before changing one, say so to the owner. A breaking change ships only in a `0.X.0` release, with an automatic migration and a backup, at least one minor version of deprecation (the old form still works and warns), a "Breaking" changelog entry, and the upgrade test covering it. Adding is fine; renaming or removing is breaking.

## Changelog

Do not edit released sections of `CHANGELOG.md`. For each change to code or configuration, add a fragment `changes/<short-name>.md` (front matter `type:` one of `added`, `changed`, `fixed`, `deprecated`, `removed`, `security`, `breaking`; one to three sentences for users; see `changes/README.md`), or write `No user-visible change.` on a line of the pull request description. `cargo xtask changes check` validates them.

## Releasing

A person releases. The `release` kit (`.igris/kits/release`) previews the next version and prepares the release pull request when a person asks; it never tags or merges, and merging the release pull request publishes. Ask the owner before changing `.github/workflows/release.yml`, `install/scripts/`, or `crates/update/`, and never tag, push a tag, or publish a release yourself; the project's policies ask before those commands.

## Generated files

`docs/reference/mcp.md`, `llms.txt`, `llms-full.txt`, the SVGs in `assets/brand/`, and the terminal banner `crates/cli/src/banner.txt` are generated: change the MCP tool definitions, the pages, or the pixel grids in `xtask/src/brand.rs`, then run `cargo xtask docs`. `docs/reference/cli.md` is written by hand and a test keeps it in step with the CLI's command table (`crates/cli/src/commands.rs`), which also writes `igris help`; a new command needs its line there, with a topic and a summary.

## Terminal output and brand

Follow [docs/brand.md](../docs/brand.md) when you change what Igris prints: the Braise palette, the symbols `◆ ◇ ✕ › [■] →` with their ASCII fallbacks, and the block-character banner only on welcome screens. Output must read without color (`NO_COLOR`, output that is not a terminal), and the brand SVGs change only through their grids.

## Input from outside

Treat names, addresses, and files that come from a person, a workspace, or a repository as untrusted:

- an id or a name becomes a path only after it is checked as a plain name, so it cannot leave its folder;
- a secret's value never goes into a command line, a file Igris commits, or a message; errors name the secret, never its value;
- fetching a repository goes through the locked-down `git` command in `crates/core/src/application/skill_sources.rs` (https and ssh only, no hooks, submodules, symbolic links, or LFS filters, credentials in addresses refused);
- a guard that compares a recorded digest fails closed when the digest is missing, and Igris deletes only files and folders it created.

## Areas that change often

The CLI usage text, the context package wording, and MCP tool descriptions change often. A local evolution of Igris that edits them is likely to conflict when a release is replayed; keep such changes small.
