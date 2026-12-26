---
type: fixed
---

`igris space start` can run again: contexts and organizations already in the workspace are kept, and it no longer proposes a second checkout of the same repository or a Git worktree as a separate project. With `--owner`, it no longer asks whose workspace it is. `igris space sync` now works after a `git rm` in the workspace.
