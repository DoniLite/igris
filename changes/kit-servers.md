---
type: added
---

A kit can reach servers of the workspace over SSH: `uses.servers = ["stalwart"]` with `ssh` in `uses.igris` lets it run `$IGRIS_EXE ssh stalwart -- ...` from its caller's place. `igris kit accept` shows the servers a kit reaches, and a call stops when a listed server is not declared or is scoped elsewhere.
