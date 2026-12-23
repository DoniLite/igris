# Instructions for coding agents

Read [ARCHITECTURE.md](ARCHITECTURE.md) before changing module responsibilities.

- Use English for code, comments, commit messages, and project documentation. Write commit messages as Conventional Commits (`feat(daemon): ...`, `fix: ...`); lefthook checks them.
- Route CLI and harness requests through application operations. Do not put capability logic in protocol adapters.
- Keep dependency direction toward the core (`crates/core`, imported as `igris`); it must not depend on the CLI, protocol crates, the updater, or harness crates.
- Name folders and imports short (`crates/daemon`, `harnesses/codex`); only published package names carry the `igris-` prefix.
- Treat the daemon as one future runtime package. Do not place setup, update, harness integration, or project data ownership inside it by default.
- Keep project paths scoped to the active workspace and preserve secret-like path exclusions.
- Do not follow symbolic links while traversing a workspace.
- Keep large-file operations streaming and bound the data returned to a model. Do not add a whole-file size cutoff to search.
- Do not route native harness tools (reads, edits, search, shell) through Igris. Igris observes actions, generates additive harness configuration, and provides the capabilities it owns.
- Never override a harness's rules. Policy decisions are deny, ask, or no objection, never an explicit allow; generated harness configuration changes only entries Igris owns.
- Do not proxy model conversation requests or read harness credentials (provider tokens, logins, the files that keep them). Igris holds only secrets the user explicitly gives it: local to the machine, never synced or sent to a model, and passed only to processes Igris launches for the matching scope.
- Keep machine-specific registry state, context, project codebases, prompts, credentials, and runtime data out of this repository.
- Add extension points only when a real second implementation or caller needs the seam.
