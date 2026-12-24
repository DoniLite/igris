---
title: Getting started
description: Install Igris, connect your harnesses, create your workspace, and see it work in a few minutes.
---

# Getting started

This page takes you from nothing to a harness that knows your project, keeps a record another harness can resume, and runs a task in the background.

## Prerequisites

Required:

- **A supported system**: Windows on x86_64, Linux on x86_64 or ARM64, or macOS on Apple silicon or Intel.
- **A shell to run the installer**: PowerShell on Windows (Windows PowerShell 5.1 or PowerShell 7; not the Command Prompt), or a POSIX shell with `curl` or `wget` and `sha256sum` or `shasum` on Linux and macOS.
- **Git**, on `PATH`. Your workspace is a Git repository, and tasks run in Git worktrees.
- **At least one supported harness**, installed and signed in with your own account: Claude Code, Codex, OpenCode, Hermes Agent, or Antigravity CLI. Igris never signs in for you and never reads a harness's credentials.

Recommended:

- **The GitHub CLI (`gh`)**, signed in with `gh auth login`. The installer and `igris update` then also check each release's build provenance. `igris space start --create github` uses it to create your workspace repository.
- **A Git remote for your workspace**, on any forge or server you can push to, so your other machines can join it. You can add it later.

Only for some features:

- **Kits** with the `mise` runtime need [mise](https://mise.jdx.dev) 2026.10.2 or newer on `PATH`; kits with the `docker` runtime need Docker or Podman. Kits with the `none` runtime use what the machine has.
- **Several machines** need a network between them (a LAN, a VPN, or a tailnet) and an open port for the node that listens.
- **Rust** is needed only to build Igris from source, or to let agents evolve Igris itself.

## 1. Install

Windows (PowerShell):

```powershell
irm https://github.com/DoniLite/igris/releases/latest/download/install.ps1 | iex
```

Linux and macOS:

```sh
curl -fsSL https://github.com/DoniLite/igris/releases/latest/download/install.sh | sh
```

The script checks the download against the release's checksums (and its build provenance when the GitHub CLI is signed in), then installs `igris` for your user: `%LOCALAPPDATA%\Programs\Igris` on Windows, `~/.local/bin` elsewhere. Open a new terminal and check:

```sh
igris --version
```

## 2. Connect your harnesses

```sh
igris setup              # shows what it would add to each harness it finds
igris setup --apply      # adds the Igris MCP server, hooks, and policies; starts the daemon at logon
```

Igris adds its own entries to each harness's configuration and never changes your rules. `igris doctor` tells you if something is missing, and `igris setup --remove --apply` takes everything out again.

## 3. Create your workspace

```sh
igris space start
```

The guided first run creates your workspace (a Git repository of your own, on any remote or only on this machine), finds the projects on your disk, and can import the instruction files and notes you already have. Each question has a default; nothing is written before you confirm.

## 4. Ask your harness about a project

Open your harness in one of your projects and ask:

> What is this project about, and where did we leave off?

The harness calls `igris_context` and receives the project's context package: its instruction files, your rules for it, the documents in scope, and the latest session record. You can see the same package yourself:

```sh
igris context resolve
```

## 5. Keep a record another harness can resume

As you work, the harness saves its session record with `igris_session_save`: the goal, what is done, decisions, and next steps. Start another harness in the same project, even a different one, and ask it to continue: it reads that record and picks up where the first one stopped.

## 6. Run a task in the background

Hand a piece of work to a harness that runs on its own, in its own Git worktree and branch, never in your checkout:

```sh
igris task spawn --harness codex --project app --title "Fix the flaky login test" --instruction "Find why the login test fails one run in ten, fix it, and commit."
igris task list
igris task show <id>
```

When it ends, review its branch (`igris/task/<id>`) and merge it if you like it. Your harness can do the same with the `igris_task_*` tools.

## Next

- [Concepts](concepts.md), then the guides: [kits](guides/kits.md), [secrets](guides/secrets.md), [tasks and fleet](guides/tasks-and-fleet.md), [machines and grants](guides/machines-and-grants.md), [organizations](guides/organizations.md), and [ideas and focus](guides/ideas-and-focus.md).
- [CLI reference](reference/cli.md) and [MCP tools reference](reference/mcp.md).
- [Releases and compatibility](releases.md): what an update keeps and how changes ship.
