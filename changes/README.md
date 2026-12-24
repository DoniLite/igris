# Changelog fragments

Each pull request that changes code or configuration adds one file here, `changes/<short-name>.md`, named with lowercase letters, digits, and dashes:

```markdown
---
type: fixed
---

`igris task show --node` no longer prints control characters a peer sent.
```

- `type` is one of `added`, `changed`, `fixed`, `deprecated`, `removed`, `security`, or `breaking`. `breaking` and `removed` make the next release a `0.X.0`, and a breaking change needs a migration, a deprecation period, and the upgrade test ([docs/releases.md](../docs/releases.md)).
- The text is one to three sentences for the people using Igris: what changes for them, not how the code changed.
- A pull request with no user-visible change adds no fragment and says `No user-visible change.` on a line of its description. Changes to `docs/`, tests, and Markdown files need none.

`cargo xtask changes check` validates the fragments. The release kit gathers them into the next `CHANGELOG.md` section and removes them.
