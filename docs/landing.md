---
title: Igris
description: Memory, shared context, parallel tasks, and safety rules for the coding harnesses you already use.
---

# Igris

## Hero

**Your coding agents, coordinated.**

Igris gives Claude Code, Codex, and the other harnesses you use a shared memory of your projects, tasks that run in parallel on any of your machines, and rules that keep them out of what they should not touch, without replacing any of them.

```sh
curl -fsSL https://github.com/DoniLite/igris/releases/latest/download/install.sh | sh
```

## What it adds

- **Context that follows the project.** Every harness starts with the project's instructions, your rules, its documents, and where the last session stopped.
- **Sessions any harness can resume.** A living record of goals, decisions, and next steps, kept current as work goes, so Codex picks up what Claude Code started.
- **Tasks in parallel, on any machine.** Hand work to a harness that runs in its own worktree, here, on a second machine, or on a server, and follow everything in one view.
- **Kits.** Your scripts, with their tools, follow you to every machine and run where they are needed; share them with your team, one accepted version at a time.
- **Rules without overrides.** Igris adds deny and ask rules through each harness's own configuration and never silences the harness's or the repository's rules.
- **Secrets that stay put.** Keys you give Igris stay on the machine, are never synced or shown to a model, and reach only the processes Igris starts for them.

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

Install Igris and reach a first result in a few minutes: [Getting started](getting-started.md).
