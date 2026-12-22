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

Codex uses this MCP server for the three read-only workspace tools. The current Igris tools do not cover native edits or shell commands, and Igris does not aim to replace them. Native tools stay enabled; Igris restricts them only through generated, additive configuration.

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

Keep native read, edit, write, patch, and shell tools enabled. Igris adds deny or ask rules for paths and commands that a context policy restricts, and never loosens a harness or organization rule. Organization-managed permissions remain authoritative.

## Context policies

A context policy restricts what harnesses may do in the projects of one organization. It lives outside this repository, in `policies/<context>.toml` next to the machine registry:

```toml
schema_version = 1

[paths]
deny = ["C:/Projects/OtherOrg/**", "**/.env*"]

[commands]
ask = ["git push*"]
deny = ["rm -rf*"]
```

Igris decisions are deny, ask, or no objection. Igris never adds an allow rule and never loosens a harness or organization rule.

### Claude Code

```powershell
igris policy apply --harness claude-code --project <registry project id>           # dry run: shows the diff
igris policy apply --harness claude-code --project <registry project id> --apply
```

The command writes deny and ask rules into the project's `.claude/settings.local.json`. A denied path becomes a `Read(...)` and an `Edit(...)` rule; command rules become `Bash(...)` rules. Claude Code merges permission lists across settings files and no allow rule can lift a deny, so these rules only add restrictions.

Igris records the rules it added under `state/claude-code/<project id>.json` next to the registry and later replaces only those. Rules written by a person stay untouched. Writing is refused when Git would track the settings file, because generated rules name other contexts; ignore `.claude/settings.local.json` in the project or in your global Git excludes first.

Bash rules are pattern matches, not a security boundary: a command can be written in forms a pattern does not catch. Path deny rules and the harness sandbox carry the guarantee.

## Model profiles

The current CLI can resolve a model profile but does not apply one to Codex or OpenCode. Model selection must be implemented using each harness's documented configuration or launch interface. Igris does not proxy model requests or store credential values.
