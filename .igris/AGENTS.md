# Rules for agents working on Igris

Follow the repository's [AGENTS.md](../AGENTS.md) and read [ARCHITECTURE.md](../ARCHITECTURE.md) before changing module responsibilities. This file adds what matters for releases.

## Public surfaces

These are promises to the people using Igris ([docs/releases.md](../docs/releases.md#public-surfaces)):

- files a person owns: `registry.toml`, workspace typed files (`schema = 1`), `kit.toml`, `.igris/` files, secret declarations, `igris.install.toml`;
- what harnesses see: MCP tool names, parameters, and result shapes; what `igris setup` writes and removes; hook commands and answers;
- what scripts see: documented CLI commands, flags, and exit status; the loopback API under `/v1`; `IGRIS_*` variables for kits and tasks;
- the peer API and pairing between nodes.

Before changing one, say so to the owner. A breaking change ships only in a `0.X.0` release, with an automatic migration and a backup, at least one minor version of deprecation (the old form still works and warns), a "Breaking" changelog entry, and the upgrade test covering it. Adding is fine; renaming or removing is breaking.

## Changelog

Do not edit released sections of `CHANGELOG.md`. For each change to code or configuration, add a fragment `changes/<short-name>.md` (front matter `type:` one of `added`, `changed`, `fixed`, `deprecated`, `removed`, `security`, `breaking`; one to three sentences for users; see `changes/README.md`), or write `No user-visible change.` on a line of the pull request description. `cargo xtask changes check` validates them.

## Releasing

A person releases. The `release` kit (`.igris/kits/release`) previews the next version and prepares the release pull request when a person asks; it never tags or merges, and merging the release pull request publishes. Ask the owner before changing `.github/workflows/release.yml`, `install/scripts/`, or `crates/update/`, and never tag, push a tag, or publish a release yourself; the project's policies ask before those commands.

## Generated files

`docs/reference/mcp.md`, `llms.txt`, and `llms-full.txt` are generated: change the MCP tool definitions or the pages, then run `cargo xtask docs`. `docs/reference/cli.md` is written by hand and a test keeps it in step with the CLI's usage text.

## Areas that change often

The CLI usage text, the context package wording, and MCP tool descriptions change often. A local evolution of Igris that edits them is likely to conflict when a release is replayed; keep such changes small.
