---
type: added
---

`igris skill add URL [--folder DIR] [--ref REF]` adds a skill from a Git repository (https, ssh, or `file://`), pinned to the commit it came from. `igris skill update NAME` fetches it again and lists the files that differ; `--apply` replaces the skill and commits, keeping its scope, and an edited copy waits for `--force`.
