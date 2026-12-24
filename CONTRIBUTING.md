# Contributing

Igris is an early-stage personal open-source project. Small, focused changes are easier to review and keep aligned with the evolving architecture.

## Development setup

Install stable Rust, clone the repository, then run:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

CI runs the same checks on Windows, Linux, and macOS. Test against disposable folders and configuration homes, never your own harness configuration.

For a release build, run `cargo build --release`.

### Git hooks

The repository ships a [lefthook](https://lefthook.dev) configuration ([lefthook.yml](lefthook.yml)). Install lefthook (for example `mise use -g lefthook`, `npm install -g lefthook`, `brew install lefthook`, or `winget install evilmartians.lefthook`), then run once in the clone:

```sh
lefthook install
```

Before a commit it checks formatting; it checks the commit message; before a push it runs clippy and the tests, as CI does.

## Commit messages

Follow [Conventional Commits](https://www.conventionalcommits.org): `<type>(<scope>)?: <summary>`, with `feat`, `fix`, `docs`, `style`, `refactor`, `perf`, `test`, `build`, `ci`, `chore`, or `revert`, and `!` before the colon for a breaking change. Scopes are the short crate or folder names: `core`, `daemon`, `mcp`, `cli`, `hooks`, `codex`, and so on. Example: `feat(daemon): queue messages for tasks`.

## Change guidance

- Use English for source code, comments, commit messages, and project documentation; write commit messages as Conventional Commits.
- Read [ARCHITECTURE.md](ARCHITECTURE.md) before changing module responsibilities.
- Route harness and CLI entry points through application operations.
- Preserve project scoping and secret exclusions in workspace capabilities.
- Do not add dependencies for hypothetical extension points.
- Describe user-visible behavior and known limits in the pull request.

## Changing a public surface

Some parts of Igris are promises: the files a person owns, what harnesses and scripts see, and the peer protocol. [Releases and compatibility](docs/releases.md#public-surfaces) lists them. A breaking change to one ships only in a `0.X.0` release, with an automatic migration and a backup, at least one minor version of deprecation, a "Breaking" changelog entry, and the upgrade test covering it. Say in the pull request which public surfaces it touches.

## Pull requests

`main` takes changes only through pull requests: CI on Linux and Windows and the changelog fragment check must pass.

Open a focused pull request with a clear problem statement, the design choice, and the commands used to check the change; the [template](.github/pull_request_template.md) asks for them. Do not include personal workbench files, organization context, project codebases, registry files, or credentials.

A pull request that changes code or configuration adds a changelog fragment, `changes/<short-name>.md` (lowercase letters, digits, and dashes):

```markdown
---
type: fixed
---

`igris task show --node` no longer prints control characters a peer sent.
```

`type` is one of `added`, `changed`, `fixed`, `deprecated`, `removed`, `security`, or `breaking`; the text is one to three sentences for the people using Igris. A pull request with no user-visible change says `No user-visible change.` on a line of its description instead. Changes to `docs/`, tests, and Markdown files need no fragment. `cargo xtask changes check` checks the fragments locally; the release process gathers them into the changelog ([how a change reaches a release](docs/releases.md#how-a-change-reaches-a-release)).

## Checks

Before asking for review, run what CI runs:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo xtask docs --check        # generated docs are up to date
cargo xtask changes check       # changelog fragments are valid
cargo run -q -p igris-cli -- project check .   # the repository's .igris/ files
```
