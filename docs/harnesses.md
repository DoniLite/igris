# Harness setup

The MVP exposes Igris through a local MCP stdio process. Configure the executable path for each machine. The process uses the harness's active project directory as its workspace root unless `--root` is supplied.

## Codex

Add the server to the Codex `config.toml` file:

```toml
[mcp_servers.igris]
command = "C:/path/to/igris.exe"
args = ["mcp", "serve"]
enabled = true
required = true
startup_timeout_sec = 10
tool_timeout_sec = 30
```

Codex uses this MCP server for the three read-only workspace tools. The current Igris tools do not cover native edits or shell commands, so this setup does not disable those tools and does not establish exclusive routing.

## OpenCode

Add this server to `opencode.json` or `opencode.jsonc`:

```jsonc
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "servers": {
      "igris": {
        "type": "local",
        "command": ["/path/to/igris", "mcp", "serve"],
        "codemode": false
      }
    }
  }
}
```

Do not deny native read, edit, write, patch, or shell tools until Igris implements equivalent operations and the harness's complete routing behavior is verified. Organization-managed permissions remain authoritative.

## Model profiles

The current CLI can resolve a model profile but does not apply one to Codex or OpenCode. Model selection must be implemented using each harness's documented configuration or launch interface. Igris does not proxy model requests or store credential values.
