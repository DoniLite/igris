# Instructions for coding agents

Read [ARCHITECTURE.md](ARCHITECTURE.md) before changing module responsibilities.

- Use English for code, comments, commit messages, and project documentation.
- Route CLI and harness requests through application operations. Do not put capability logic in protocol adapters.
- Keep dependency direction toward `igris-core`; core must not depend on the CLI, protocol packages, installers, or harness integrations.
- Treat the daemon as one future runtime package. Do not place setup, update, harness integration, or project data ownership inside it by default.
- Keep project paths scoped to the active workspace and preserve secret-like path exclusions.
- Do not follow symbolic links while traversing a workspace.
- Keep large-file operations streaming and bound the data returned to a model. Do not add a whole-file size cutoff to search.
- Do not claim exclusive harness routing until every local capability is covered through an officially supported interface.
- Do not proxy model conversation requests or read credential values.
- Keep machine-specific registry state, context, project codebases, prompts, credentials, and runtime data out of this repository.
- Add extension points only when a real second implementation or caller needs the seam.
