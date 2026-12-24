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

## Pull requests

Open a focused pull request with a clear problem statement, the design choice, and the commands used to check the change. Do not include personal workbench files, organization context, project codebases, registry files, or credentials.
