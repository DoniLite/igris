---
type: added
---

MCP servers live in the workspace with a scope: `igris mcp add`, `list`, and `remove` declare them, and `igris setup` registers them natively, `all` servers in each harness's user configuration and scoped ones in the project MCP files of the checkouts they cover. Their entries run `igris mcp run`, which starts the server with its declared secrets from the machine's store and the standard streams inherited; no secret is written to a harness file.
