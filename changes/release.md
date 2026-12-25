---
bump: minor
---

Igris 0.2.0 is easier to use and knows whose machines it works with. The CLI now guides you instead of printing usage, skills and MCP servers follow you through your workspace, your own machines work together without grants while other people's nodes stay contained, and each task can run with a model you choose.

- `igris` alone shows where this machine stands. Commands ask for missing values in a terminal, and `igris help` sorts commands by topic.
- Skills and MCP servers live in your workspace with a scope and are installed natively in each harness, including skills taken from a Git repository.
- Your machines are listed in your workspace and hold every capability on each other. Another person's node sees only its own tasks and gets no secrets unless you allow it.
- `--model PROFILE` runs a task with a model profile from your workspace, resolved by the machine that runs it. `--node auto` picks a machine that offers it.
- Nodes more than one minor version apart refuse each other and say which one to update.
- The documentation and a landing page are online at https://igris.donilite.me, and release pages credit their contributors.
