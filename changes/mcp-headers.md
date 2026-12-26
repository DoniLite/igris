---
type: added
---

A remote MCP server can take a token: name its secret as `{secret:ID}` in `[headers]` or its `url` (`igris mcp add ID --url URL --header "Authorization=Bearer {secret:ID}"`). Setup registers it as `igris mcp run ID`, which relays the harness's messages to the server over Streamable HTTP with the value filled in, so the token never enters a harness file.
