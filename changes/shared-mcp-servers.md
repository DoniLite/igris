---
type: added
---

An organization share can include MCP servers (`mcp/<id>.toml` in `include`), which a contributor accepts per version with `igris org accept-mcp ID` before `igris setup --apply` adds them to the checkout's project MCP files. They run with the contributor's own secrets scoped to the organization, never values from the organization.
