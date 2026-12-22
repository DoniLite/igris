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

Igris records the rules it added under `state/<harness>/<project id>.json` next to the registry and later replaces only those. Rules written by a person stay untouched. Writing is refused when Git would track the settings file, because generated rules name other contexts; ignore `.claude/settings.local.json` in the project or in your global Git excludes first.

Bash rules are pattern matches, not a security boundary: a command can be written in forms a pattern does not catch. Path deny rules and the harness sandbox carry the guarantee.

### OpenCode

```powershell
igris policy apply --harness opencode --project <registry project id>           # dry run
igris policy apply --harness opencode --project <registry project id> --apply
```

The command writes into the project's `.opencode/opencode.json` (V2 format). Denied paths and commands become `policies` statements (`{"action": "tool.use", "resource": "read:<pattern>", "effect": "deny"}`), which only tighten and outrank permissions. Confirmation rules become `permissions` entries with `"effect": "ask"`, appended after existing entries.

OpenCode patterns support `*` (which crosses `/`) and `?`. Igris converts `**` to `*`, which can only deny more paths, and a leading `**/` also covers the project root. Patterns using `[...]` or `{...}` are refused.

The command prints what OpenCode cannot enforce: `grep` and `glob` match their pattern rather than the searched path, shell commands are not path-checked, and an `ask` permission can be lifted by a later matching permission rule. As with Claude Code, writing is refused when Git would track the file; the file must be ignored even if the repository commits other `.opencode/` content. The file must be plain JSON: Igris refuses to rewrite a file it cannot parse.

### Pre-tool hook

`igris hook pre-tool-use --harness <claude-code|codex|hermes>` reads a hook payload on stdin, resolves the context from its `cwd` through the registry, and prints the harness's hook response. It adds a dynamic decision on top of the static rules; the static rules remain the guarantee.

- Deny becomes a block in every harness. Ask becomes a confirmation prompt in Claude Code; Codex and Hermes hooks cannot ask, so Igris blocks the call and says why.
- No objection prints nothing (Claude Code, Codex) or `{}` (Hermes): the harness follows its own permissions. Unknown tools get no objection.
- Without a registry, or outside registered projects, Igris has no objection. An invalid payload or policy exits with status 1, so the harness's own failure setting decides.

Register the hook with each harness's documented hook configuration, with the installed executable path:

Claude Code, in `~/.claude/settings.json` (global, since the context comes from `cwd`):

```json
{
  "hooks": {
    "PreToolUse": [
      { "matcher": "Read|Grep|Glob|Edit|Write|MultiEdit|NotebookEdit|Bash",
        "hooks": [{ "type": "command", "command": "C:/path/to/igris.exe", "args": ["hook", "pre-tool-use", "--harness", "claude-code"] }] }
    ]
  }
}
```

Hermes Agent, in `~/.hermes/config.yaml`. `fail_closed: true` makes an Igris failure block the call; Hermes has no path read denial, so this hook is its main control:

```yaml
hooks:
  pre_tool_call:
    - matcher: "terminal|write_file|patch|read_file|search_files"
      command: "C:/path/to/igris.exe hook pre-tool-use --harness hermes"
      timeout: 10
      fail_closed: true
```

Codex reads `PreToolUse` hooks from `hooks.json` or `[hooks]` in `config.toml`; its errors fail open. Check the handler fields against the current Codex hooks documentation before registering, since the field details above were not verified verbatim.

## Control capability matrix

What each harness can enforce through its documented configuration, verified against official documentation on 2026-12-22. "Not documented" means Igris must not rely on it. Igris reports a policy rule a harness cannot express instead of claiming it is enforced.

| Capability | Claude Code | OpenCode (V2 config) | Codex | Hermes Agent |
|---|---|---|---|---|
| Deny reading a path | Yes: `Read(...)` deny; best effort for Grep and Glob | Yes: `read` rule or `tool.use` policy; `grep`/`glob` match the pattern, not the path | Yes, through a permission profile (`permissions.<name>.filesystem`, `"deny"`), selected with `default_permissions`, which must not be combined with `sandbox_mode` | No general setting; only built-in protections (`.env` files, `~/.ssh`, ...) |
| Deny writing a path | Yes: `Edit(...)` covers all file-editing tools | Yes: `edit` rule or policy | Not documented for arbitrary workspace paths | Write denylist and `HERMES_WRITE_SAFE_ROOT` only |
| Command deny / ask | `Bash(...)` deny and ask, per subcommand | `shell` rules per extracted subcommand; policies deny only | `.rules` files, `prefix_rule` with `forbidden` / `prompt`; strictest match wins (experimental) | `approvals.deny` globs, applied before YOLO and `approvals.mode: off`; no ask |
| Rules that only tighten | Yes: permission lists merge, no allow lifts a deny | `policies` only tighten and outrank permissions; plain `permissions` use last match wins | Rules: strictest match wins | `approvals.deny` is unconditional |
| Project-local, uncommitted file | `.claude/settings.local.json` | Not documented; `.opencode/` must be ignored by Git | `.codex/` layer, loaded only for trusted projects; must be ignored by Git | None: configuration is global (`~/.hermes/config.yaml`) |
| Pre-tool hook | `PreToolUse`: deny, ask; fail open unless `onFailure: block` | Permission `evaluate` plugin hook can tighten; an explicit configured deny is final | `PreToolUse`: deny; `ask` not supported; errors fail open | `pre_tool_call` shell hook: block; `fail_closed: true` blocks on error and timeout |
| Hook input carries `cwd` | Yes | Not documented | Yes | Yes |

Consequences for Igris:

- Claude Code and Codex can carry a per-project static floor. OpenCode should receive Igris rules as `policies`, not plain `permissions`, so that a later rule cannot lift them.
- Hermes Agent has no per-project configuration and no path read denial. Its integration is a global `pre_tool_call` hook with `fail_closed: true`, where Igris resolves the context from the hook's `cwd`. Its terminal tool can still read files directly; this gap must be reported.
- Codex path denial through a permission profile conflicts with an existing `sandbox_mode`. Igris must report the conflict rather than replace the user's sandbox setting.
- Command patterns are not a security boundary in any harness.

## Model profiles

The current CLI can resolve a model profile but does not apply one to Codex or OpenCode. Model selection must be implemented using each harness's documented configuration or launch interface. Igris does not proxy model requests or store credential values.
