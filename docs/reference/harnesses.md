---
title: Harness setup
description: What igris setup writes for each harness, how policies apply, and how each harness is launched for tasks.
---

# Harness setup

## `igris setup`

`igris setup` adds Igris to each harness's user configuration. It previews by default; `--apply` writes, and `--remove --apply` takes out exactly what Igris added. Igris records its entries under `state/setup/` next to the registry and never changes an entry it did not write: a key someone else set, such as an `igris` MCP server you configured yourself, is reported and left as it is.

On a machine that already has Igris, setup first lists what it finds (the registry, the workspace, the memory folder, the policies) and keeps all of it: it deletes nothing, and another folder comes in through `igris space import`, which shows a plan before writing.

| Harness | Written by `igris setup` | Left to you (printed) |
|---|---|---|
| Claude Code | pre-tool (every tool), session-start, and observation (`SubagentStart`, `SubagentStop`, `SessionEnd`) hooks in `settings.json`, exec form (no shell quoting); the MCP server through `claude mcp add-json --scope user`, since `~/.claude.json` is managed by Claude Code | nothing when `claude` is on `PATH` |
| Codex | pre-tool, session-start, and observation (`SubagentStart`, `SubagentStop`) hooks in `hooks.json`; the `[mcp_servers.igris]` table in `config.toml`, edited in place so comments and layout stay | trusting the new hooks with `/hooks` |
| OpenCode | the `igris` entry of `mcp.servers` in the global `opencode.json` | nothing; files with comments are refused rather than rewritten |
| Hermes | nothing | the `mcp_servers` and `pre_tool_call` entries of `config.yaml`, printed as a snippet |
| Daemon (target `daemon`) | start at logon: the `Igris` value of `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` through `reg` (Windows), `~/.config/systemd/user/igris.service` enabled with `systemctl --user enable` (Linux), `~/Library/LaunchAgents/dev.igris.daemon.plist` (macOS) | starting it now with `igris daemon start` |

Harness directories follow `CLAUDE_CONFIG_DIR`, `CODEX_HOME`, and `HERMES_HOME`, then the user's home; on Windows, Hermes's default home is `%LOCALAPPDATA%\hermes`. Harnesses whose directory does not exist are skipped unless named with `--harness`; the daemon target is always set up, alone with `--harness daemon`. Igris owns a unit or agent file whole: it replaces or removes the file only while it still holds what Igris wrote, and leaves an edited file alone. Igris registers the Claude Code MCP server only when `claude mcp get igris` finds none, records that it did, and removes it on `--remove` only if it is still its own; a server you registered yourself is reported and left alone. `--home DIR` replaces the home directory and ignores those variables, to try setup in a throwaway directory; with `--home`, Igris never runs a harness CLI, because that CLI would change your real configuration, and only shows the command; `--exe PATH` sets the executable the entries call (default: the running `igris`).

### Skill folders

`igris setup` and `igris skill sync` install workspace skills (see [the skills guide](../guides/skills.md)). Igris records each copy with a digest of its files under `state/setup/skills.json` and changes or removes only copies that still match.

| Harness | User folder (under its configuration directory) | Project folder (in a checkout) |
|---|---|---|
| Claude Code | `skills/` | `.claude/skills/` |
| Codex | `skills/` | `.agents/skills/` |
| OpenCode | `skills/` | `.agents/skills/` (it also reads `.claude/skills/`) |
| Hermes | `skills/igris/` | none: scoped skills do not reach it |
| Antigravity CLI | `config/skills/`, or `antigravity/skills/` when only that one exists | `.agents/skills/` |

A project folder several harnesses share is written once. In a checkout, Igris writes only where the repository tracks nothing, never follows a link, and skips a checkout that is not a Git repository.

### MCP servers of the workspace

`igris setup` registers the workspace's MCP servers (see [the MCP servers guide](../guides/mcp.md)) as entries Igris owns. A stdio server's entry runs `igris mcp run <id>` (plus `--project <id>` in a project file); no secret is ever written to these files.

| Harness | `all` servers | Scoped servers (in a checkout) | Remote entry |
|---|---|---|---|
| Claude Code | `claude mcp add-json --scope user <id>` | `.mcp.json`, `mcpServers` | `{"type": "http", "url": ...}` |
| Codex | `config.toml`, `[mcp_servers.<id>]` | `.codex/config.toml` | `url = ...` |
| OpenCode | `opencode.json`, `mcp.servers` | `opencode.json` | `{"type": "remote", "url": ...}` |
| Hermes | a `config.yaml` snippet to paste | none: scoped servers do not reach it | `url: ...` |
| Antigravity CLI | `config/mcp_config.json`, `mcpServers` | `.agents/mcp_config.json` | `{"serverUrl": ...}` |

Igris records each checkout file it writes under `state/setup/skills.json` and its entries under `state/projects/`. It never writes a file the repository tracks, removes a file it created once its last entry is gone, and honors `igris skill sync --hide`.

The MVP exposes Igris through a local MCP stdio process. Configure the executable path for each machine. The process resolves the registered project that contains the harness's active directory, or `--root` when supplied, and keeps that session's record in Igris memory. Each harness session starts its own server process.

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

Codex uses this MCP server for session records. Igris does not provide reads, edits, or shell commands and does not aim to replace them. Native tools stay enabled; Igris restricts them only through generated, additive configuration.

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

## Antigravity CLI

`--harness antigravity`, or its alias `agy`. `igris setup --harness agy` writes two entries in `~/.gemini/config/` and touches nothing else there:

- `hooks.json`: the named hook `igris`, which runs `igris hook session-start` (Igris's context arrives as a system message), `igris hook pre-tool-use` before every tool (deny becomes `{"decision":"deny"}`, ask becomes `{"decision":"ask"}`, no objection `{}`), and `igris hook observe` at `Stop`, the end of each turn. Hooks of your own sit beside it under other names.
- `mcp_config.json`: the server `mcpServers.igris`. `agy mcp add` or `agy mcp remove` rewrite this file without its comments.

Antigravity's user hooks fail open: when `igris hook` is missing, too slow (10 s), or crashes, the call goes through with Antigravity's own checks. Igris answers a block when it cannot decide (an invalid payload or policy), rather than exit with an error that would let the call through, and `igris doctor` lists the fail-open hook as a gap. A subagent is a conversation whose `conversationId` differs from its `rootConversationId`; a turn ends at `Stop` and the next call reopens the session.

Antigravity keeps its permission rules in one user `settings.json` for every project, so Igris never writes there: one organization's rules would then hold in another's projects. A task, which runs in its own worktree where the hook sees no project, gets its project's policies instead, for that session only. Igris writes `antigravity-settings.json` in the task folder and passes it with `--settings`:

- your whole `permissions` block from `~/.gemini/antigravity-cli/settings.json`, kept as it is, since Antigravity does not document whether `--settings` replaces or merges it; Igris reads no other key;
- then Igris's rules, added to `deny` and `ask`: a denied absolute file or folder (`C:/Projects/Other/**`) becomes `read_file(...)` and `write_file(...)` without the drive letter, `.` and `..` resolved; the project's own `.igris/policies/` are anchored at the task's worktree; a command pattern becomes a `command(regex:...)` that matches where Igris's own check does: on any segment between `&`, `|`, `;`, and line breaks, after leading `NAME=value` assignments, with any run of spaces.

Antigravity rules take no path pattern, so a pattern such as `**/.env*` stays with Igris's hook, and the task's log names each rule not passed and each project policy file not applied (invalid, a link, or too large). When Igris has no rule to add, `agy` runs without `--settings`. When your `settings.json` cannot be read, the task is refused rather than run without your rules. Igris passes `--settings` itself and refuses it from `[executors.antigravity]`.

Igris launches `agy` for tasks with the instruction on standard input, `--sandbox`, and `--output-format stream-json`, and reads the final `result` event. It passes no `--mode`: edits inside the task's worktree go through, and shell commands without an allow rule in your `settings.json` are denied, since nobody can answer a prompt. Igris refuses to run `agy` with `--dangerously-skip-permissions`, `--mode auto`, or a `--settings` of the owner's, even from `[executors.antigravity]` or another executor that runs `agy`, because they would bypass Igris's policies. Igris never reads Antigravity's credentials.

## Session records

Igris tells the agent how to keep its record without any instruction file: the MCP server returns the guidance in the `instructions` of its `initialize` response (Claude Code adds server instructions to the system prompt), and the context package ends with it, so it also arrives through the session-start hook and every `igris_context` call. For a harness that ignores server instructions and has no session-start hook (Hermes, possibly OpenCode), add this line to the instructions it loads (AGENTS.md or its equivalent):

> At the start of a session, call `igris_context`. Keep the session record current with `igris_session_save` as work evolves: after a decision, when the plan or next steps change, and when something is done. Each call is a partial update.

`igris_context` returns the latest record of the project as a handoff, with the commits and uncommitted changes since, so a session started in another harness resumes where the previous one stopped. Run `igris context resolve` in a project to see the same package.

### Context at session start

Harnesses whose session-start hook can add context for the model receive the package without a tool call, from `igris hook session-start --harness NAME`. The hook gives the package of the project the session focused on with `igris_focus`, so a resumed or compacted session keeps its project; without a focus it reads the `cwd` of the payload and prints nothing outside a registered project. `igris hook observe` forgets a session's focus at `SessionEnd`.

Claude Code (`hooks` in a settings file; `additionalContext` is capped at 10,000 characters; the hook keeps the package under it):

```json
{
  "hooks": {
    "SessionStart": [
      {
        "matcher": "startup|resume|clear|compact",
        "hooks": [{ "type": "command", "command": "C:/path/to/igris.exe hook session-start --harness claude-code" }]
      }
    ]
  }
}
```

Codex (`hooks.json` or inline `[hooks]` config). Above `additionalContextLimit` (about 2,500 tokens by default, per handler), Codex saves the added context to a file and sends the model a head-and-tail preview instead; the hook keeps the package to 8 KB so it arrives whole:

```toml
[[hooks.SessionStart]]
matcher = "startup|resume|clear|compact"
[[hooks.SessionStart.hooks]]
type = "command"
command = "C:/path/to/igris.exe hook session-start --harness codex"
```

Hermes cannot inject context at session start: `on_session_start` ignores its output, and `pre_llm_call` would add the package to every turn. Hermes sessions rely on the instruction line above.

The session id is created at the first save and named after the harness. Pass `--harness <name>` to `igris mcp serve` when the client name a harness sends is not the name you want in records.

## Context policies

A context policy restricts what harnesses may do in the projects of one organization. It lives outside this repository, in `policies/<context>.toml` next to the machine registry:

```toml
schema_version = 1

[paths]
deny = ["C:/Projects/OtherOrg/**", "**/.env*"]

[commands]
ask = ["git push*"]
deny = ["rm -rf*"]

[ssh]
ask = ["*"]          # igris ssh to any server of the workspace asks
deny = ["stalwart"]  # and to this one is denied
```

`[ssh]` names server ids, or `*` for all of them. The hook recognizes `igris ssh ID` however Igris is called (`igris`, a path to `igris.exe`, `$IGRIS_EXE`), and `igris ssh` itself refuses a server the place's policy denies. A harness's own `ssh` command is not Igris's: limit it with `[commands]`.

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

The command prints what OpenCode cannot enforce: `grep` and `glob` match their pattern rather than the searched path, shell commands are not path-checked, and an `ask` permission can be lifted by a later matching permission rule. Igris writes no `list` or `external_directory` rules: listing a denied folder and OpenCode's own check of paths outside the project are left to OpenCode's settings. As with Claude Code, writing is refused when Git would track the file; the file must be ignored even if the repository commits other `.opencode/` content. The file must be plain JSON: Igris refuses to rewrite a file it cannot parse.

### Codex

```powershell
igris policy apply --harness codex --project <registry project id>           # dry run
igris policy apply --harness codex --project <registry project id> --apply
```

Igris writes `.codex/rules/igris.rules`, a file it owns entirely: its first line carries the "Generated by Igris" marker, and Igris refuses to replace a file without it. Command rules become `prefix_rule` entries with `decision = "forbidden"` (deny) or `"prompt"` (ask); Codex applies the most restrictive matching rule. With no command rules, the file is removed.

Codex prefix rules compare whole words without wildcards. A trailing ` *` is what a prefix rule already means; a `*` glued to the last word (`git push*`) is matched as that whole word; a pattern with a wildcard elsewhere is not written and is reported. Path denials are not written: they need a permission profile, which must not be combined with `sandbox_mode`, and Igris does not replace your sandbox setting. Codex loads project rules only for trusted projects. The command reports each of these gaps. The generated syntax follows the Codex rules documentation; check it with `codex execpolicy check --rules .codex/rules/igris.rules -- <command>`.

### Doctor

`igris doctor` checks every registered project: the project path exists, the context policy is valid, and for each harness Igris has configured, the generated file is ignored by Git and still matches the policy. A file edited by hand or a policy changed since the last `apply` is reported as drift. It also lists what each configured harness cannot enforce.

It then checks the user setup of each harness found, or set up before: an entry `igris setup` installed that is missing or changed is a problem; a harness not set up yet, or an entry someone else set, is a note. For Claude Code it runs the read-only `claude mcp get igris` (not with `--home`). Hermes, set up by hand, is not verified. Last, it reports whether the daemon runs and runs the CLI's version (a different version is a problem), and checks its start at logon once set up. `igris doctor --json` prints the same report as JSON. `igris doctor` writes nothing and exits with status 1 when it finds a problem.

### Pre-tool hook

`igris hook pre-tool-use --harness <claude-code|codex|hermes|antigravity>` reads a hook payload on stdin and prints the harness's hook response. A path is judged by the policy of the project that contains it and by the policy of the project the harness works in (its `cwd`); the strictest wins. So a harness started outside every project still meets the policy of the project whose files it touches. A command is judged by the policy of the project the harness works in. When the session chose a project with `igris_focus`, that project's policy also judges every action, as if the harness worked in it. It adds a dynamic decision on top of the static rules; the static rules remain the guarantee.

- Deny becomes a block in every harness. Ask becomes a confirmation prompt in Claude Code and Antigravity; Codex and Hermes hooks cannot ask, so Igris blocks the call and says why.
- No objection prints nothing (Claude Code, Codex) or `{}` (Hermes, Antigravity): the harness follows its own permissions. Unknown tools get no objection.
- Without a registry, or for a path and a working folder both outside registered projects, Igris has no objection. An invalid payload or policy exits with status 1, so the harness's own failure setting decides; Antigravity, whose hooks fail open, gets a deny instead.
- Before any policy, the hook reads the stop signal of the session or subagent (`signals/<task id>.json` next to the registry). A stopped session gets the harness's deny with `stopped by <who>: <reason>`; Claude Code also gets `continue: false`, which ends the turn, or only the subagent when the call comes from one. Codex gets the deny alone and attributes no call to a subagent, so stopping a Codex subagent stops its whole session. The signal is a local file: a stop holds while the daemon is down.
- The hook reports a session or subagent the daemon has not recorded yet, within 1.5 s and without failing when the daemon is down. `igris hook session-start` reports each start, and `igris hook observe --harness <claude-code|codex>` reports `SubagentStart`, `SubagentStop`, and `SessionEnd`.

`igris setup` registers these hooks for you. To register them by hand, use each harness's documented hook configuration with the installed executable path:

Claude Code, in `~/.claude/settings.json` (global, since the context comes from `cwd`):

```json
{
  "hooks": {
    "PreToolUse": [
      { "matcher": "*",
        "hooks": [{ "type": "command", "command": "C:/path/to/igris.exe", "args": ["hook", "pre-tool-use", "--harness", "claude-code"] }] }
    ],
    "SubagentStart": [
      { "hooks": [{ "type": "command", "command": "C:/path/to/igris.exe", "args": ["hook", "observe", "--harness", "claude-code"] }] }
    ]
  }
}
```

Hermes Agent, in `config.yaml` under its home: `%LOCALAPPDATA%\hermes` on Windows, `~/.hermes` elsewhere, or `HERMES_HOME`. `fail_closed: true` makes an Igris failure block the call; Hermes has no path read denial, so this hook is its main control. The session hooks report sessions to the daemon and end a session's focus (Hermes's `on_session_end` counts as `SessionEnd`):

```yaml
hooks:
  pre_tool_call:
    - matcher: "terminal|write_file|patch|read_file|search_files"
      command: "C:/path/to/igris.exe hook pre-tool-use --harness hermes"
      timeout: 10
      fail_closed: true
  on_session_start:
    - command: "C:/path/to/igris.exe hook observe --harness hermes"
  on_session_end:
    - command: "C:/path/to/igris.exe hook observe --harness hermes"
```

Hermes runs a hook command only after the person approves it once in an interactive session (or with its own `hooks_auto_accept` setting); a run without a terminal, such as an Igris task, skips a hook not yet approved, and `fail_closed` does not apply to a hook that never ran. Start `hermes` once by hand after adding the entries. Hermes's `execute_code` tool runs Python that Igris cannot judge: Igris gives it no objection. Checked against Hermes Agent 1.0.8's source.

Codex reads hooks from `hooks.json` or `[hooks]` in `config.toml`, and runs a new or changed hook only after the person trusts it with `/hooks`. Igris registers `PreToolUse`, `SessionStart`, `SubagentStart`, `SubagentStop`, and `SessionEnd` (3 seconds, the most Codex allows; it ends the session's focus). Codex does not support an `ask` decision yet (it marks the hook failed and lets the tool run), so Igris answers deny where its policy says ask; a hook error, timeout, or malformed answer can let the tool run, so only Codex's own rules and sandbox are hard limits. Checked against codex-cli 0.180.0-alpha.5 and the Codex hooks documentation on 2026-12-23.

## Grants from chat

An agent asks for a grant on a peer node with `igris_node_grant` (spec 0010 G2); a person confirms every one, and the agent only ever acts for its project's organization. `control` and `shares` are granted in a terminal only. Chat grants end after 12 hours unless the owner sets `[nodes] chat_grant_hours` in the registry.

- Claude Code and OpenCode confirm through their own approval: `igris setup` adds an ask rule for the tool, which Igris owns and removes on `--remove` (`"mcp__igris__igris_node_grant"` and `"mcp__igris__igris_trust_session"` in Claude Code's `permissions.ask`; `{"action": "igris_igris_node_grant", "resource": "*", "effect": "ask"}` and the same for `igris_igris_trust_session` in OpenCode's `permissions`). The grant applies when the person approves the call. A session run with its approvals bypassed bypasses this one too.
- Every other harness (Codex, Hermes, Antigravity) gets a pending request: nothing is granted until a person runs `igris node confirm ID` in a terminal, which shows the request and asks; without a terminal, as in an agent's shell, it refuses. Requests expire after 10 minutes; `igris node pending` lists them and `--refuse` removes one. Hermes also gets `"mcp*igris_node_grant": ask` under `approvals.tools`, so it asks before the request is even made.
- `igris_node_revoke` needs no confirmation: it only takes access away.
- A trusted session grants without a prompt, within limits the person set (spec 0010 G3). The person runs `igris trust SESSION --ceiling ORG:context,workspace,tasks [--until 4h]` in a terminal, which says what it allows and asks. From Claude Code or OpenCode, `igris_trust_session` does the same for the asking session after the harness's own prompt (setup adds an ask rule for it too). Other harnesses get the command to give the person. While trusted, the session's grant requests within the ceiling apply as `automatic` and never outlive the trust; requests beyond it are refused, not queued. `control` and `shares` never go in a ceiling. Trust ends at its end, when the session ends, or with `igris trust off SESSION`, which lists what the session granted; `igris trust list` shows running trusts. With Claude Code and OpenCode, the harness's own prompt still appears for each grant: Igris does not override it.

Every grant and revocation made this way is in `igris node audit`, with who asked and how it was confirmed.

## Control capability matrix

What each harness can enforce through its documented configuration, verified against official documentation on 2026-12-22. "Not documented" means Igris must not rely on it. Igris reports a policy rule a harness cannot express instead of claiming it is enforced.

| Capability | Claude Code | OpenCode (V2 config) | Codex | Hermes Agent |
|---|---|---|---|---|
| Deny reading a path | Yes: `Read(...)` deny; best effort for Grep and Glob | Yes: `read` rule or `tool.use` policy; `grep`/`glob` match the pattern, not the path | Yes, through a permission profile (`permissions.<name>.filesystem`, `"deny"`), selected with `default_permissions`, which must not be combined with `sandbox_mode` | No general setting; only built-in protections (`.env` files, `~/.ssh`, ...) |
| Deny writing a path | Yes: `Edit(...)` covers all file-editing tools | Yes: `edit` rule or policy | Not documented for arbitrary workspace paths | Write denylist and `HERMES_WRITE_SAFE_ROOT` only |
| Command deny / ask | `Bash(...)` deny and ask, per subcommand | `shell` rules per extracted subcommand; policies deny only | `.rules` files, `prefix_rule` with `forbidden` / `prompt`; strictest match wins (experimental) | `approvals.deny` globs, applied before YOLO and `approvals.mode: off`; no ask |
| Rules that only tighten | Yes: permission lists merge, no allow lifts a deny | `policies` only tighten and outrank permissions; plain `permissions` use last match wins | Rules: strictest match wins | `approvals.deny` is unconditional |
| Project-local, uncommitted file | `.claude/settings.local.json` | Not documented; `.opencode/` must be ignored by Git | `.codex/` layer, loaded only for trusted projects; must be ignored by Git | None: configuration is global (`config.yaml` in the Hermes home) |
| Pre-tool hook | `PreToolUse`: deny, ask; fail open unless `onFailure: block` | Permission `evaluate` plugin hook can tighten; an explicit configured deny is final | `PreToolUse`: deny; `ask` not supported; errors fail open | `pre_tool_call` shell hook: block; `fail_closed: true` blocks on error and timeout |
| Hook input carries `cwd` | Yes | Not documented | Yes | Yes |

Consequences for Igris:

- Claude Code and Codex can carry a per-project static floor. OpenCode should receive Igris rules as `policies`, not plain `permissions`, so that a later rule cannot lift them.
- Hermes Agent has no per-project configuration and no path read denial. Its integration is a global `pre_tool_call` hook with `fail_closed: true`, where Igris resolves the context from the hook's `cwd`. Its terminal tool can still read files directly; this gap must be reported.
- Codex path denial through a permission profile conflicts with an existing `sandbox_mode`. Igris must report the conflict rather than replace the user's sandbox setting.
- Command patterns are not a security boundary in any harness.

## Model profiles

The current CLI can resolve a model profile but does not apply one to Codex or OpenCode. Model selection must be implemented using each harness's documented configuration or launch interface. Igris does not proxy model requests or store credential values.
