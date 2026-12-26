---
title: Context and memory
description: How every harness gets the same project context, keeps a living session record, and searches past work.
---

# Context and memory

Igris runs as an MCP server inside each harness. It gives the agent one context package for the project: its instruction files, your rules, the policy, and where the last session stopped. Each session keeps a record that the next one, in any harness, can pick up.

## The MCP server

Run the server from the root of a project checkout:

```powershell
igris mcp serve
```

Igris finds the registered project that contains the current directory. To select the directory, the registry, or the harness name explicitly:

```powershell
igris mcp serve --root C:\work\example --path C:\igris\registry.toml --harness codex
```

Without `--harness`, the session is named after the client name the harness sends when it connects. One server process serves one harness session.

The MCP tools are:

- `igris_context`: where the project stands, in 16 KB at most by default: branch, the project's own instruction files (AGENTS.md, CLAUDE.md, ...) first and verbatim, then the workspace rules and documents of the project's context and your own, the context policy, the latest session handoff with the commits and uncommitted changes since, and earlier sessions. The same package is printed by `igris context resolve [--cwd PATH] [--json]`.
- `igris_session_save`: update this session's living record with a partial update. `done` and `decisions` are appended; `title`, `goal`, `status`, `next_steps`, `open_questions`, and `notes` replace their current value. Igris adds the harness, project, branch, start and current commits, and changed files itself.
- `igris_session_read`: read a record of the current project by id, to resume another session's work; with `node`, a record a peer shares.
- `igris_project_list` and `igris_focus`: work on any project from wherever the harness started. Outside a project, `igris_context` lists the projects; `igris_focus {project}` makes one the session's focus and returns its package, with the checkout path for the harness's own file tools. Context, records, memory search, and tasks then follow the focus, one project at a time; the session keeps one record per project and resumes it when it comes back. The focus is kept per harness session (`focus/` next to the registry), so it survives a restart of the server; `igris focus` shows it, and `igris focus --session ID PROJECT|--clear` changes it.
- `igris_idea_add` and `igris_idea_list`: keep an idea for later from the chat, out of the current work, and list those waiting (never their text). The scope defaults to the session's project. See [Ideas](ideas-and-focus.md#ideas).
- `igris_space_show`, `igris_space_check`, `igris_space_sync`: help the user shape their workspace. The agent sees what is filled, what is still empty, and each file type's schema; it edits the files with its own tools; Igris validates them and, when the user agrees, commits and pushes them. See [Workspace](workspace.md).
- `igris_memory_search`: search session records and documents of the current project's organization and the `shared` scope, never another organization's.
- `igris_task_spawn`, `igris_task_list`, `igris_task_read`, `igris_task_cancel`: start another harness on a task of the current project's organization, follow it, stop it. Listed only when the server can reach the daemon; never another organization's tasks.
- `igris_fleet`: the tasks of every node at once, this one and the reachable peers, filtered by `group`; tasks from other nodes are marked as remote content, and nodes that do not answer are named. `igris_task_spawn` takes `nodes` (several nodes, one task each, in one group) and `node: "auto"`.
- `igris_group_notes`, `igris_group_note`: the board of the group the task belongs to, shared with the group's tasks on every node: notes, and claims naming the areas a task takes on. Claims are signals, not locks. New entries from the other tasks come with every Igris tool result.
- `igris_task_message`: send a short message to a running task of the organization, here or on a peer. The receiving session reads it, with its sender, in the result of its next Igris tool call and in its context package, as data rather than an instruction. Messages are limited to 2000 bytes, refused when they look like a secret, and a task holds at most 20 unread.
- `igris_node_list`: the peer nodes and what they let this node do.
- `igris_node_grant`, `igris_node_revoke`, `igris_trust_session`: ask for a peer grant, take one back, or ask the person to trust this session. See [Grants from the chat](machines-and-grants.md#grants-from-the-chat).
- `igris_kit_list`, `igris_kit_call`: list and call the kits of the workspace and the project. See [Kits](kits.md).
- `igris_evolve_status`, `igris_evolve_start`, `igris_evolve_save`, `igris_evolve_build`, `igris_evolve_activate`: change Igris itself. The agent edits and commits in the source Igris sets up, saves the change to your workspace, builds and checks it, and asks to activate it. You confirm every activation: Claude Code and OpenCode ask you first (`igris setup` adds an ask rule for the tool); other harnesses get a request you confirm with `igris evolve confirm ID` in a terminal. See [source evolution](updating-and-evolving.md).
- `igris_workspace_files`, `igris_workspace_search`, `igris_file_read`: list, search, and read a project checkout on a peer node, with its `workspace` grant. `node` is required: a checkout on this machine is read with the harness's own tools.

Records live in the memory folder (`[memory] path` in the registry, `memory/` next to the registry by default), under `sessions/<organization>/<project>/<id>/`. They hold summaries only: never prompts, transcripts, tool output, or values that look like secrets.

## Working in a context folder

You can work for one of your contexts without a project checkout: start the harness in its folder of your workspace, `contexts/<context>/` (or `organizations/<organization>/` in an organization workspace), or any folder inside it. The folder must hold the context's own `context.toml`. A registered checkout still wins when you are inside one.

There the package says `Context <id> (from your workspace, no project)`. It carries your rules from `me/`, the context's rules, its documents and ideas, and its policy. It leaves out the other contexts' items and everything that belongs to a checkout: Git facts, repository instruction files, project kits. `igris_context` and `igris_session_save` work there, and the session records of that folder are filed under the context, so the next session there picks up where the last one stopped.

In that folder, or with `--context ID` from anywhere, `igris secret run` and `igris mcp run` work for the context. `igris setup` writes the context's MCP servers in the folder's project files for each harness, kept out of the workspace's Git, and the pre-tool hook applies the context's policy there. They get the secrets and MCP servers scoped `all` or to that context, never another context's.

Any other folder outside a checkout stays outside every project. The project id `_context` is reserved for these records; the registry refuses a project with that id.

## Memory index

Igris indexes session records and the document folders you declare, kept by the documentation convention (`README.md`, `CONTENT.md` or `DECISION.md`, `INDEX.md`):

```toml
[[memory.docs]]
path = "C:/Projects/.workspace/docs"
scope = "shared"        # or an organization id
```

The index (`index/memory.sqlite` next to the registry, SQLite FTS5) is derived data: it is refreshed incrementally before each search, reads only files whose time or size changed, skips hidden folders, symbolic links, and documents that look like they hold a credential, and is never synchronized.

```powershell
igris memory reindex
igris memory search "loopback token" --organization Gurren
```

## Notices at session start

When a session starts, Igris also tells you what is worth doing, each with the command that settles it: problems the daemon found in the background, a stopped daemon, no workspace yet, a checkout that is not an Igris project, a harness installed but not connected, a secret described but not set on this machine, a newer release, ideas waiting for review, a harness whose last run failed. The daemon runs its doctor in the background at start and after each change to the workspace (and checks for a newer release once a day), so the hook only reads the result and adds no delay. Claude Code and Codex show the notices to you as the hook's message; the agent gets them in a "Notices" section of the package, to mention once and never act on alone. Hermes gets the section through `igris_context`. A notice comes back only once it changed or a day passed, a session started by an Igris task gets none, and `igris notices mute ID` hides one until it changes.

## Igris in `/` and `@` menus

The Igris MCP server offers prompts, which harnesses that support MCP prompts list as slash commands: Claude Code as `/igris:doctor (MCP)` (typing `/mcp__igris__doctor` runs it too), OpenCode as `/igris:doctor`. Each tells the agent which Igris tool to call and to report back:

| Prompt | What it does |
|---|---|
| `doctor` | runs `igris doctor` and walks you through each fix, asking before any |
| `status` | where the session is: project, last session, notices |
| `sync` | syncs the workspace now |
| `idea` | captures an idea without leaving the flow |
| `focus` | works on another project |
| `fleet` | machines, harnesses, and running tasks |
| `task` | starts a task, after telling you the node, harness, and model |
| `setup` | the next setup step, never applied without your go |
| `save` | updates the session record |

It also offers resources, which harnesses that support resource mentions offer after `@`: the context package (`igris://context`), the catalog of workspace files in scope (`igris://catalog`), each document and idea in scope (`igris://space/<path>`, fetched from the remote when it stayed there, as `igris_space_read` does), and this project's session records (`igris://sessions/<id>`). Every read is bounded and labeled as data.

## Context package size

The package is 16 KB at most by default, about 4,000 tokens. For a model with a small context window, ask for less; for a large one, more (4 to 64):

```toml
[context]
package_kb = 8
```

Instructions, workspace rules, and session history shrink or grow with it; the project line and the policy keep their size. When instructions do not fit, the package says where to read the rest. The session-start hook also stays under the harness's own cap (10,000 characters for Claude Code, 2,500 tokens by default for Codex).
