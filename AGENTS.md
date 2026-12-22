# Instructions for coding agents

Read [ARCHITECTURE.md](ARCHITECTURE.md) before changing module responsibilities.

- Use English for code, comments, commit messages, and project documentation.
- Route CLI and harness requests through application operations. Do not put capability logic in protocol adapters.
- Keep dependency direction toward `igris-core`; core must not depend on the CLI, protocol packages, installers, or harness integrations.
- Treat the daemon as one future runtime package. Do not place setup, update, harness integration, or project data ownership inside it by default.
- Keep project paths scoped to the active workspace and preserve secret-like path exclusions.
- Do not follow symbolic links while traversing a workspace.
- Keep large-file operations streaming and bound the data returned to a model. Do not add a whole-file size cutoff to search.
- Do not route native harness tools (reads, edits, search, shell) through Igris. Igris observes actions, generates additive harness configuration, and provides the capabilities it owns.
- Never override a harness's rules. Policy decisions are deny, ask, or no objection, never an explicit allow; generated harness configuration changes only entries Igris owns.
- Do not proxy model conversation requests or read credential values.
- Keep machine-specific registry state, context, project codebases, prompts, credentials, and runtime data out of this repository.
- Add extension points only when a real second implementation or caller needs the seam.
