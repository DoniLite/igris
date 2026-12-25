---
title: Igris
description: Memory, shared context, parallel tasks, and safety rules for the coding harnesses you already use.
---

# Igris

## Hero

**Why use one coding agent when you can use _them all_?**

Igris gives Claude Code, Codex, Hermes, OpenCode, and Antigravity one shared memory of your projects. They pick up each other's work, hand tasks across your machines, and stay inside your rules.

```sh
curl -fsSL https://github.com/DoniLite/igris/releases/latest/download/install.sh | sh
```

## What it does

### Pick up where another agent stopped

Every session keeps a living record of goals, decisions, and next steps, kept current as work goes. Open Codex tomorrow and it continues what Claude Code started tonight. [Context and memory](guides/context-and-memory.md)

### Run tasks in parallel, on any machine

Hand work to a harness that runs in its own worktree, here, on your mini PC, or on a server, with the model profile you choose, and follow everything in one view. [Tasks and fleet](guides/tasks-and-fleet.md)

### Every agent knows the project

Each harness starts with the project's instructions, your rules, its documents, and where the last session stopped, from a workspace you keep in Git. [Workspace](guides/workspace.md)

### Your rules, in every harness

Igris adds deny and ask rules through each harness's own configuration. It never silences a harness's or a repository's rules, and never reads a harness's credentials. [Security](security.md)

### Your tools follow you

Kits package your scripts with their runtime, so any agent on any of your machines can call them; share them with your team, one accepted version at a time. [Kits](guides/kits.md)

### Secrets that stay put

Keys you give Igris stay on the machine, are never synced or shown to a model, and reach only the processes Igris starts for them. [Secrets](guides/secrets.md)

## How it works

1. **Install and connect.** `igris setup --apply` adds the Igris MCP server and hooks to the harnesses it finds.
2. **Create your workspace.** `igris space start` gathers your projects, rules, and notes in a Git repository of your own.
3. **Work as usual.** Your harnesses read the context, keep their records, and start tasks through Igris; you stay in the harness you like.

## Works with

- Claude Code
- Codex
- OpenCode
- Hermes Agent
- Antigravity CLI

## Safe by design

- Never reads a harness's credentials and never proxies model conversations.
- Rules are deny, ask, or no objection, never a silent allow.
- Machines talk over mutual TLS with pinned keys, and only within the grants you give.
- Workspace reads stay inside the project, skip secret-like files, and never follow symbolic links.
- Releases are checksummed and carry build provenance; updates keep your data and can be rolled back.

## Get started

Install Igris, then follow [Getting started](getting-started.md) to reach a first result in a few minutes.
