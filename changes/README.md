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

## The release note

`changes/release.md` is optional and is not a fragment. It holds the summary that opens the next release's changelog section and its release page. It may add a few highlights as a list, but no headings. It may ask for a minor version:

```markdown
---
bump: minor
---

The interactive CLI: a welcome screen, questions for missing values, and readable output.

- `igris` alone shows where things stand and what to do next.
```

Without `bump: minor`, the version follows the fragments.

`cargo xtask changes check` validates the fragments and the release note. The release kit gathers them into the next `CHANGELOG.md` section and removes them.
