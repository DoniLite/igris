---
type: added
---

`igris secret run` and `igris mcp run` now work for a context without a project: in one of your workspace's context folders, or anywhere with `--context ID`. They get the secrets and MCP servers scoped to that context and never another's.
