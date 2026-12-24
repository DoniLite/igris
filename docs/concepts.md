---
title: Concepts
description: The words Igris uses (workspace, project, kit, node, grant, task, and more), each explained once.
---

# Concepts

Each term below is used the same way across the docs.

## Harness

A coding agent tool you already use: Claude Code, Codex, OpenCode, Hermes Agent, or Antigravity CLI. Igris connects to a harness through its MCP server and hooks. The harness keeps its model, its tools, and its own permissions. See [harness setup](reference/harnesses.md).

## Registry

This machine's own file, `registry.toml`: the machine's id, where projects are checked out here, and local settings such as executors. It is never synced. `igris setup` creates it.

## Workspace

A Git repository of plain files that you own: your profile and rules, your contexts, projects, documents, kits, and ideas. Every machine you use joins it. Every file says what it is in its first lines, so folders can be arranged freely. See the [workspace guide](guides/workspace.md).

## Context

A group of work with its own rules, such as a company, a client, or personal projects. Rules and documents belong to a context and reach only that context's projects.

## Organization

The owner of projects and the boundary of sharing. Searches, tasks, and grants never cross from one organization to another. An organization can run its own node to serve its contributors. See [organizations](guides/organizations.md).

## Project

A repository you work on, recorded in the workspace with its remote. Each machine records where it has a checkout. A repository can also carry its own Igris files in `.igris/`: rules, policies, documents, and kits for everyone who works on it.

## Context package

What an agent receives about a project, 16 KB at most by default: the project's instruction files first, then your rules, the policy, documents in scope, and the last session's handoff. See [context and memory](guides/context-and-memory.md).

## Session record

A living summary a session keeps while it works: goal, what was done, decisions, next steps. Igris adds Git facts itself. Records never hold prompts, transcripts, or secrets.

## Policy

Per-context restrictions: denied paths, and commands that are denied or need a question. Igris answers deny, ask, or no objection, and never an allow, so a harness's own rules always stay in force.

## Kit

A script or program with a manifest (`kit.toml`) that says how to set it up and call it. Kits run in their own environment, with only the variables they declare, a time limit, and bounded output. A kit from someone else runs only after you accept its version. See [kits](guides/kits.md).

## Secret

A value such as an API token that you give each machine yourself. It stays in the system's credential store, is never synced, and reaches only processes Igris launches for a project in its scope. See [secrets](guides/secrets.md).

## Task

A harness run without a person at the keyboard, started by the daemon in its own Git worktree and branch. Sessions you start by hand also show up as observed tasks. See [tasks and fleet](guides/tasks-and-fleet.md).

## Group and board

Tasks started together share a group. The group's board holds notes and claims (the areas a task takes on), visible to every task of the group on every machine. Claims are signals, not locks.

## Daemon

The background process on each machine: it runs tasks, syncs the workspace, answers peers, and serves a loopback HTTP API for local tools. The MCP server and hooks work without it.

## Node and peer

A machine running Igris is a node. Two nodes become peers by pairing: each pins the other's key, and they talk over mutual TLS. See [machines and grants](guides/machines-and-grants.md).

## Grant

What a peer may do here, given per organization and optionally narrowed to projects or one session: `context`, `workspace`, `tasks`, `control`, `shares`, or `admin`. A peer can do nothing until you grant it something.

## Trust

A time-limited permission for one agent session to give grants within a ceiling you set, without asking you each time.

## Evolution

A change to Igris itself, made by an agent in Igris's source, saved in your workspace, and activated only when you confirm. Updates replay it onto each new release. See [updating and evolving Igris](guides/updating-and-evolving.md).
