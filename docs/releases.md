---
title: Releases and compatibility
description: What a release contains, what never breaks between versions, and how a change reaches a release.
---

# Releases and compatibility

Igris keeps your data and your setup working across updates. This page says what a release contains, which parts of Igris are promises, what may change freely, and how a change becomes a release.

## What a release contains

Each release is one GitHub release of `DoniLite/igris`, built by CI from a version tag:

- one `igris` binary per platform: Windows x86-64, Linux x86-64 and ARM64 (static), macOS ARM64 and x86-64;
- the install scripts `install.ps1` and `install.sh`;
- `VERSION`, `COMMIT` (the source commit the binaries were built from), and `SHA256SUMS` covering every file;
- build provenance attestations, which `gh attestation verify` checks.

There is one channel, `stable`. An install that carries your own changes to Igris (the `evolved` channel, see [source evolution](guides/updating-and-evolving.md#evolving-igris-itself)) follows `stable` and replays those changes on each release. Each release page is written by `cargo xtask release notes` from the version's section of the [CHANGELOG](../CHANGELOG.md). It shows the wordmark, the summary and changes, one copyable block each for install, update and verification, the contributors (commit authors with a GitHub account, from GitHub's comparison with the previous tag), and links to the docs and to the changes since the previous release.

## Public surfaces

These are promises. A change to one follows the rules in [Versions](#versions):

- **Files you own**: the registry (`registry.toml`), the workspace's typed files (`schema = 1`), skill folders and their `skill.toml`, MCP server files (`mcp/<id>.toml`), `kit.toml`, a repository's `.igris/` files, secret declarations, and `igris.install.toml`.
- **What harnesses see**: MCP tool names, parameters, and result shapes; the entries `igris setup` writes and removes, including installed skills and the project MCP files it writes in checkouts; hook commands and their answers.
- **What scripts see**: the documented CLI commands, flags, and exit status; the loopback HTTP API under `/v1` (it only grows, see [the API](reference/api.md)); the `IGRIS_*` variables given to kits and tasks.
- **Between machines**: the peer API and pairing. Nodes one minor version apart keep working together; further apart, they refuse each other's requests and say which node to update and to which version, instead of failing with an obscure error. Each peer request and answer carries an `Igris-Version` header; nodes up to 0.1.2 send none and count as 0.1.

Free to change at any time:

- internal crates, modules, and functions;
- wording meant for people (messages, help text);
- the content and order of the context package;
- log formats, and the layout of state and cache folders that only Igris reads (data in them is migrated when the layout changes).

## Versions

Until 1.0, versions follow these rules:

- **`0.x.Y`** carries fixes and compatible additions only.
- **`0.X.0`** may carry a breaking change to a public surface, and only with all four of:
  1. an automatic migration of the affected files, done by `igris update` or at the first run of the new version, with a backup and a way back;
  2. a deprecation period of at least one minor version: the old form still works and warns, naming the new one;
  3. a "Breaking" entry in the changelog that says what to do;
  4. the upgrade test (below) covering the change.

Version 1.0 will freeze the public surfaces under strict [semantic versioning](https://semver.org). It is not scheduled.

The version a release gets comes from its changelog entries, not from commit messages: an entry of type `breaking` or `removed` makes it the next `0.X.0`; any other type (`added`, `changed`, `fixed`, `deprecated`, `security`) makes it the next `0.x.Y`.

## No installation is lost

- `igris update` takes any published version to the latest in one step. It verifies the download (checksums, and provenance when the GitHub CLI is signed in) and keeps your registry, workspace, indexes, tasks, and secrets.
- `igris evolve rollback` puts the previous executable back.
- After 0.1.0, CI installs the previous release and v0.1.0, creates a registry, a workspace, a kit, a secret declaration, and a paired node with them, then updates to the new build and checks that everything still works and that old and new nodes still talk.

## How a change reaches a release

Up to v0.1.0, changes landed on `main` as they passed CI, and the changelog was written by hand. Since v0.1.0:

1. Every change goes through a pull request. `main` is protected: CI on Linux and Windows and the fragment check must pass, nothing is pushed directly, and the branch is never force-pushed or deleted. macOS is checked too but not required, because GitHub does not always find a macOS runner.
2. A pull request that changes code or configuration adds a changelog fragment, `changes/<short-name>.md`: its type in front matter (`added`, `changed`, `fixed`, `deprecated`, `removed`, `security`, or `breaking`), then one to three sentences for the people using Igris (format in [changes/README.md](../changes/README.md)). A pull request without a user-visible change says `No user-visible change.` on a line of its description. Changes to `docs/`, tests, and Markdown files need no fragment. CI checks every fragment and runs the check again when the description is edited.
3. To release, a person runs the repository's `release` kit from an up-to-date `main`: `igris kit call release preview` shows the next version, its changelog section, and its release page, and `igris kit call release prepare` writes that section, removes the fragments, bumps the version, pushes the `release/vX.Y.Z` branch, starts the release build without publishing on it, and opens the release pull request. `igris kit accept release` approves each version of the kit once; without Igris, `cargo xtask release preview|prepare` does the same. It never tags and never merges.
4. A person reviews and merges the release pull request. Merging it tags the merge commit and publishes the release in the same run (`tag.yml` calls `release.yml`), then deploys the documentation site from `main`; the release page is built from the version's changelog section. If a change with a fragment was merged after the release was prepared, tagging stops, so nothing ships without its changelog entry: close the release pull request and run the kit again. A failed publication stays a draft, and re-running the workflow completes it.

The version comes from the fragments: `breaking` or `removed` makes the next `0.X.0`, any other type the next `0.x.Y`. A release can also open with a release note, `changes/release.md`: a summary and highlights (no headings) that lead the version's changelog section and its page. With `bump: minor` in its front matter, it makes the release a `0.X.0` without a breaking change, for a release that brings a set of new features. The release kit removes it with the fragments.

GitHub sometimes cannot find a macOS runner. Both macOS binaries therefore build in one job on one Apple silicon runner, the Intel one cross-compiled. Publishing waits for every build, so nothing is released half-built; re-running the failed jobs (`gh run rerun <run> --failed`) completes it.

## Website

The static site is built from `docs/` into `target/site/` by `cargo xtask site` (`cargo xtask site --check` validates it in a temporary directory) and published to https://igris.donilite.me on each release.

## If you evolve Igris locally

Your changes are a patch series replayed on each release (see [source evolution](guides/updating-and-evolving.md#evolving-igris-itself)):

- A change that only touches internals is yours to keep; a release that moved the same code may make it conflict on replay. Igris then keeps your current version running and tells you what to resolve.
- A change to a public surface is the kind upstream promises to migrate; yours is not migrated by upstream. Keep such changes small, or propose them upstream.
- The changelog notes the internal areas that moved a lot in each release, so you can expect conflicts before they happen.
