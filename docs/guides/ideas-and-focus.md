---
title: Ideas and focus
description: Keep ideas out of the current work, and point a session at any project from wherever the harness started.
---

# Ideas and focus

Two small tools keep work on track. Ideas park what comes up while working, for later review. The focus lets a session started anywhere work on one chosen project.

## Ideas

An idea that comes while working is not a task: keep it for later instead of letting it into the current work. `igris idea add "TITLE" [--text TEXT] [--scope SCOPE]` saves it in the workspace with status `review`, in an `ideas/` folder next to its scope (by default the project of the current folder, else its context); `igris idea list` shows those waiting, grouped by scope; `igris idea show ID` reads one; `igris idea ripe ID`, `igris idea promote ID --to SPEC`, and `igris idea drop ID --reason TEXT` move it on. The context package only counts the ideas waiting in the project's scopes. Ideas are refused when they look like a secret, and hold at most 4 KB. From any harness, ask the agent to note an idea: it calls `igris_idea_add`, with the session's project as the default scope.

## Focus

A harness started outside every project can still work on one. `igris_context` then lists your projects, and `igris_focus {project}` makes one the session's focus and returns its context package, with the checkout path for the harness's own file tools. Context, records, memory search, and tasks follow the focus, one project at a time. The session keeps one record per project and resumes it when it comes back.

The focus is kept per harness session (`focus/` next to the registry), so it survives a restart of the MCP server. Hooks follow it too: the session-start hook gives the focused project's package after a resume or compaction, and the policy hook judges actions with the focused project's policy as well. It ends with the session.

```sh
igris focus                                   # the focus of each session
igris focus --session ID PROJECT              # set it
igris focus --session ID --clear              # clear it
```
