---
type: added
---

Harnesses you connected stay in step with your workspace: when an MCP server is added or removed, on this machine or another, the daemon updates each connected harness's own configuration (seconds after a change here, within two minutes of one on another machine), and hooks follow the Igris program when it moves. A harness installed since setup is never connected for you; it is reported with the `igris setup` command that connects it. Run `igris setup --reconcile` to do it by hand.
