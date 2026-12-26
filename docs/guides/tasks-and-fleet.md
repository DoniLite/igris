---
title: Tasks and fleet
description: Start another harness on a task in its own worktree, here or on another machine, and follow many tasks at once.
---

# Tasks and fleet

A task is a harness run without a person at the keyboard, started by the daemon in its own Git worktree. Tasks can run on this machine or on a peer, alone or as a group that shares a board of notes.

## Before you start

- The daemon running: `igris daemon start` (`igris setup --apply` also starts it at logon).
- The harness you start, installed on the machine that runs the task and signed in there with your account. A task runs it with your own credentials.
- Git, and the project registered on that machine (`igris project clone ID` on a machine that has the workspace but not the checkout).
- For tasks on another machine: a paired peer that grants `tasks` ([machines and grants](machines-and-grants.md)).

A task is a harness run without a person at the keyboard: Codex (`codex exec`), Claude Code (`claude -p`), Hermes Agent (`hermes chat`), OpenCode (`opencode run`), or Antigravity CLI (`agy`, alias of `--harness antigravity`), started by the daemon on this machine with your own credentials.

```powershell
igris daemon start
igris task spawn --harness codex --project app --title "Fix the build" --instruction "Make CI green"
igris task list
igris task show t-20261222-183005-codex-3f2a
igris task cancel t-20261222-183005-codex-3f2a
```

Each task runs in its own Git worktree on branch `igris/task/<id>`, created from the current head (or `--base`), never in your checkout; the worktree and branch stay when the task ends, for you to review and merge. The harness and every process it starts run as one group (a Job Object on Windows, a process group elsewhere): cancelling a task, reaching its time limit (two hours by default), or stopping the daemon ends the whole tree. The harness inherits your environment as if you had started it; Igris adds `IGRIS_TASK_ID`, `IGRIS_PROJECT`, and, for a task of a group, `IGRIS_GROUP`.

A task can also work for a context with no project: `igris task spawn --harness codex --context obaas --title "Draft the offer" --instruction "..."` (or `context` in `igris_task_spawn`; a session in a context folder uses its context by default). It runs in a fresh folder, `tasks/<id>/place/`, holding only the MCP files `igris setup` wrote in the context's folder of the workspace. It has no worktree or branch. It gets the context's secrets and policy, and its Igris MCP server gives it the context's package. Igris sets `IGRIS_PROJECT` to `_context` and `IGRIS_CONTEXT` to the context. With `--node`, the task runs for that context of the other node's workspace: one of your machines may always ask for it; another person's node needs `context` on its `tasks` grant for the organization (`igris node grant PEER --organization obaas --context`, see [Machines and grants](machines-and-grants.md)).

Igris passes no flag that skips approvals or widens a sandbox. If you want one, set it yourself, per harness, in the registry; a task request can never add arguments:

```toml
[executors.codex]
args = ["--sandbox", "workspace-write"]
time_limit = 3600      # seconds
```

Without a person at the keyboard, a harness cannot ask: OpenCode's `run` approves nothing that its settings leave to a question unless you add `args = ["--auto"]` under `[executors.opencode]` (it then approves everything not explicitly denied), and Hermes denies the commands it flags as dangerous in one-shot runs (its `approvals.single_query_mode` setting). Igris leaves both choices to you.

Any other harness or script becomes an executor without rebuilding Igris: define it in the registry, which the daemon reads at each request. A `command` on a built-in name replaces that harness's command, for instance to follow a CLI change:

```toml
[executors.aider]
command = ["aider", "--yes-always", "--message"]   # the program, then its arguments
input = "argument"     # the instruction as the last argument; default "stdin"
output = "text"        # the last lines printed; or "result-file" ({result_file}), "result-event"
time_limit = 1800
```

`{workdir}` and `{result_file}` in the arguments are filled at launch. The program is a name looked up on `PATH` or an absolute path; Igris never starts one from a project folder, from a relative `PATH` entry, or from the current folder.

To run a task with a chosen model, name a model profile: `igris task spawn ... --model kimi`. Profiles live in the workspace as `models/<id>.toml` ([formats](../reference/formats/workspace.md#model-profiles)) and map each harness to the model string it takes. The machine that runs the task reads its own copy of the profile and passes the string with the harness's model flag (`--model` for Claude Code, Codex, OpenCode, Hermes Agent, and Antigravity CLI 1.2 or later), next to your `[executors.<harness>]` arguments. A request names only the profile, so a peer can never make your machine run a model you did not list, and no model flag is added when no profile is named. An executor you define in the registry takes profiles once you set `model_flag = "--model"` (or its own flag) under `[executors.<name>]`; without it, its tasks refuse a profile. `igris models list` shows the profiles and which ones this machine offers. `igris fleet` and `igris_node_list` show what each machine runs and with which profiles, and `--node auto` only picks a machine that offers the profile for the harness.

Task records live in `tasks/<id>/` next to the registry, with the last 500 log lines; the instruction is not recorded.

Sessions you start by hand show up too, as observed tasks, once the hooks `igris setup` installs see them (Claude Code, Codex, Hermes Agent), with their subagents as child tasks. `igris task cancel <id>` stops one: Igris writes a stop signal that the session's pre-tool hook reads at its next tool call and answers with the harness's deny; Claude Code then ends the turn, or only the subagent. Stopping a Codex subagent stops its whole session, since Codex hooks do not say which subagent makes a call. `igris task resume <id>` lifts the stop.

`igris task message <id> "<text>"` (or `igris_task_message` from an agent) queues a message for a running task. Igris keeps it in `messages/` next to the registry until the task's own Igris MCP server returns it with its next tool result, or the session-start hook adds it to the context package; each message is delivered once, with its sender. The MCP server knows which session it serves from the harness: Claude Code gives it `CLAUDE_CODE_SESSION_ID`, Codex `CODEX_THREAD_ID`, and a launched task `IGRIS_TASK_ID`. A message to a subagent goes to its session, which shares one Igris server. Messages to a task that has ended are refused.

## Fleet

One instruction can go to several nodes at once, and `igris fleet` follows them together:

```powershell
igris task spawn --harness codex --project app --title "Port the parser" --instruction "..." --nodes here,cloud-1,auto
igris fleet --group g-20261224-111338 --follow
igris task spawn --harness codex --project app --title "Fix the build" --instruction "..." --node auto
```

Each node named in `--nodes` (or repeated `--node`) gets one task, in the order given; `here` is this machine. The tasks share a group, named after the time unless you give `--group NAME`, and the spawn prints the command that follows them. `--node auto` picks the node with the fewest active tasks among this machine (when the project is registered here) and the peers that answer, this machine first on a tie; when a node refuses, the next one is tried, and the task records in `route` why it landed where it did. When none accepts, the spawn fails with each node's reason.

A harness that is installed may still be unable to run: a login that expired, a model the account refuses, a virtual environment an OS upgrade broke. When a task fails, the node that ran it reads the end of its result and log for the cause (`auth`, `model`, `quota`, `install`, or an ordinary failure) and keeps the last one per harness, and per profile for a refused model, in `harness-health.json` next to its registry. `igris fleet`, `igris_node_list`, and `igris doctor` show it with what to do there, such as `claude auth login`. `--node auto` then leaves that node out for that harness (or profile) until a run of it succeeds; a quota and an ordinary failure do not count. Send the task with `--node NODE` to retry there anyway, or run `igris fleet --clear HARNESS` on that machine once fixed. `igris doctor` also starts each harness command with `--version` and reports the one that does not start. No login or credential file is read for any of this.

On a machine that has your workspace but not yet a project's checkout, such as a server you just set up, `igris project clone ID [--dir DIR]` clones the remote and branch the workspace gives for that project into `DIR` (default: a folder named after the project in the current folder) and registers it, so tasks and kits can run there. It refuses a folder that is not empty, a remote holding a password, and a project already registered on this machine, saying where.

`igris fleet [--group NAME] [--json]` lists the tasks of this node and of every peer granting `tasks`, each with its last log line, and names the nodes that do not answer within three seconds. With `--follow` it then prints only what changes, every two seconds, until no task of the group is active: new tasks, status changes, new last lines, and nodes that stop or start answering. A node that stops answering is reported as unreachable; its tasks go on there. A peer on another minor version is marked `older` or `newer`; one too far apart (beyond one minor version before 1.0) shows `update needed:` with the node to update and the version to reach, since nodes that far apart refuse each other's requests. Igris never updates another machine: run `igris update` there.

The tasks of a group share a board of notes and claims. A task adds a note with `igris_group_note`, or a claim when it names the areas it takes on (paths, modules, topics): a signal to the others, not a lock. Every Igris tool result of the group's tasks carries, as data, what the other tasks added since the last one, and `igris_group_notes` reads the whole board. `igris group notes GROUP` and `igris group note GROUP [TEXT] [--area AREA]...` do the same for you; add `--organization ORG` when the group name has boards in several organizations. A board belongs to the organization of the group's tasks, so the same group name in two organizations is two boards; each node keeps them in `groups/<organization>/` next to the registry, at most 500 entries of 4 KB each, refused when they look like a secret. The node that launched the group's tasks on peers keeps the board in step with them: it fetches and sends entries every 15 seconds while a task of the group runs, and right after something is written there, using the `tasks` grant it already holds; a node behind NAT therefore starts every exchange itself, and a slow peer never holds a note back. From a peer it takes only the entries that peer's own tasks wrote. A peer shares a group's board only with the node that launched that group's tasks of the same organization on it, while that node's `tasks` grant still covers them. Launched tasks get `IGRIS_GROUP` along with `IGRIS_TASK_ID`.

`igris task protect <id>` (or `--protected` at spawn) protects a task: a cancel then only records the request, and the task runs on until you confirm with `igris task cancel <id> --confirm` in an interactive terminal, typing the id back. No MCP tool can confirm or lift a stop. Every stop, request, confirmation, and resume is appended to `tasks/audit.log`. Agents run as your user: one with a shell can still reach the daemon's token, so your harness's own command approvals remain the barrier around the `igris` CLI.

## Daemon and HTTP API

`igris daemon start` runs a user-level daemon that serves a versioned HTTP API on 127.0.0.1 for dashboards and other local clients: projects, context, sessions, policy decisions, doctor, memory search, background jobs, and tasks. Requests need the bearer token the daemon writes next to the registry. `igris daemon status` and `igris daemon stop` manage it. The MCP server and hooks never depend on it. See [the HTTP API reference](../reference/api.md).
