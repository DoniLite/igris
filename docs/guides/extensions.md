---
title: Extensions
description: Add your own `igris <name>` commands, the way Git runs its subcommands.
---

# Extensions

An extension is a program named `igris-<name>`. Igris runs it for `igris <name>` when no built-in command has that name.

`igris <name> [args]` runs `igris-<name>` when `<name>` is not a built-in command, the way Git runs its subcommands. Igris looks in the folders you list, then on `PATH`, never in a project, a relative `PATH` entry, or the current folder; `igris extensions` lists what it finds.

```toml
[extensions]
dirs = ["C:/Users/me/igris-extensions"]   # absolute folders, searched before PATH
time_limit = 7200                         # seconds; the default is two hours
```

An extension runs with the limits of a task: past its time limit its process tree is ended. It inherits your environment and gets `IGRIS_REGISTRY` (the registry path) and `IGRIS_EXE` (the `igris` program) to call back into Igris. Its arguments and exit code pass through unchanged.
