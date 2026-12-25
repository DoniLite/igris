---
type: security
---

`igris mcp add` refuses an id that is not a plain name, which could write outside the workspace, and `igris mcp run` refuses a server whose command holds a secret's value. `igris skill add` from a repository now refuses credentials written in the address and `file://` addresses of another machine, and fetches with transports, hooks, filters, and redirects locked down. `igris skill update` treats a copy without its recorded digest as edited and never deletes folders it did not create, a project MCP file the person replaced is no longer deleted, and the Hermes snippet keeps Windows paths intact.
