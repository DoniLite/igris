---
type: added
---

`igris doctor` now starts each harness with `--version` and reports the one that does not start. When a task fails because a harness is signed out, refuses its model, hits a quota, or does not start, `igris fleet`, `igris_node_list` and `igris doctor` say so with what to do, and `--node auto` skips that machine for that harness until a run succeeds or you run `igris fleet --clear HARNESS`.
