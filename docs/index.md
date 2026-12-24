---
title: Overview
description: What Igris adds to the coding harnesses you already use, and how its pieces fit together.
---

# Overview

Igris is a local control plane for AI coding harnesses. It gives Claude Code, Codex, OpenCode, Hermes Agent, and Antigravity CLI one shared place for your project context, your rules, and the work they hand to each other. Each harness keeps its own model, tools, and permissions.

## What it adds to a harness

- **The same context everywhere.** Every connected harness reads one context package for the project: its instruction files, your rules, the policy, and where the last session stopped.
- **Sessions that hand over.** Each session keeps a living record, so the next one, in any harness, picks up from there.
- **Your workspace.** Rules, contexts, projects, documents, and kits live in a Git repository you own, on every machine you use.
- **Work in parallel.** An agent can start another harness on a task in its own worktree, here or on another machine, and follow it.
- **Kits.** Scripts and CLIs packaged with their runtime, called by any agent, each in its own environment.
- **Secrets kept local.** Tokens you give Igris reach only the processes it launches for the right project, and never a model.

## How the pieces fit

```text
 harness (Claude Code, Codex, ...)
   |  MCP tools          hooks (session start, before each tool)
   v                     v
 igris mcp serve       igris hook ...           <- one process per session
   \                    /
    the registry + your workspace (Git)         <- your rules, projects, kits
          |
     igris daemon  (loopback API, tasks, sync) <---> peer nodes (mutual TLS)
```

- The **MCP server** runs inside each harness session and serves the tools.
- **Hooks** add the context at session start and give a policy answer before each tool: deny, ask, or no objection, never an allow.
- The **daemon** runs tasks, syncs the workspace, and talks to your other machines.
- The **workspace** is plain files in Git; the **registry** is this machine's list of projects and settings.

Igris never proxies model conversations, never reads a harness's credentials, and never routes a harness's own tools through itself. [Security](security.md) says exactly what it guarantees.

## Where to go next

- [Getting started](getting-started.md): install, connect your harnesses, and run a first task.
- [Concepts](concepts.md): the words Igris uses, explained once.
- The guides, one per task, from [context and memory](guides/context-and-memory.md) to [updating and evolving Igris](guides/updating-and-evolving.md).
- The reference: [CLI](reference/cli.md), [MCP tools](reference/mcp.md), [HTTP API](reference/api.md), [harness setup](reference/harnesses.md), and the [file formats](reference/formats/workspace.md).
