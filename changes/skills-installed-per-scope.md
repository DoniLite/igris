---
type: added
---

Workspace skills are installed into each harness by scope: `all` into the harnesses' user skills folders, narrower scopes into the project skills folders of the checkouts they cover. `igris skill sync` previews and applies it, `igris setup` runs it, and the daemon runs it again when the workspace changes. Edited copies, folders Igris did not write, and tracked folders are left alone; new folders in a checkout are announced, and `igris skill sync --hide` keeps them out of Git through `.git/info/exclude`.
