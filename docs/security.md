---
title: Security
description: What Igris guarantees, what it does not, and where the real barriers are.
---

# Security

Igris adds structure around your agents. It is not a sandbox. This page says what it guarantees and what stays with your harness and your operating system. To report a vulnerability, follow [SECURITY.md](../SECURITY.md).

## The barrier is your harness and your system

Agents run as your user. A process running as you, an agent's shell command included, can do what you can: read the daemon's loopback token, edit the registry, or call the local API. Igris's organization scoping keeps well-behaved agents inside their project. It does not stop code that runs as you. The barriers against that are your harness's approvals and sandbox, and the operating system.

## What Igris guarantees

- **It never takes over a harness.** It never reads harness credentials, never proxies model conversations, and never routes a harness's own tools through itself. Its generated configuration adds only deny or ask rules, in entries it owns. It never writes an allow.
- **Secrets stay on the machine.** They live in the system's credential store, or a file only you can read. They are never synced, sent to a peer or a model, or returned by an MCP tool or an API answer. Their values are replaced by `[secret ID]` in what comes back from the processes Igris gives them to.
- **Peers get only what you grant.** Nodes authenticate with mutual TLS and pinned keys. A peer can do nothing beyond its grants. The listener bounds connections, handshakes, request rates, and request sizes.
- **A person stays in the loop.** Pairing, key rotation, and confirming a protected task's cancellation need a person at a terminal; no MCP tool does them. A grant asked from the chat, and activating a change to Igris, need your confirmation too: in a terminal, or, for Claude Code and OpenCode, through the harness's own approval prompt, which `igris setup` adds as an ask rule.
- **Workspace reads stay inside.** Reads stay in the project, never follow symbolic links, and never return secret-like files such as `.env` or keys. What goes back to a model is bounded.
- **Code from elsewhere runs only with your consent.** A project's kit, or one from someone else, runs only after you accept its version. Kits and extensions run without a shell, kits in a cleared environment, with time limits. They are not isolated: a kit with the `mise` or `none` runtime, and every extension, runs with your privileges and can reach your files and the network. Only the `docker` runtime keeps a kit apart from your machine. Text from peers and organizations reaches agents marked as data, not instructions.

## What to keep in mind

- Review what `igris setup` will write before you apply it: it shows every entry.
- Give grants the narrowest scope that works, with an expiry.
- Give a kit from someone else the `docker` runtime when you want it isolated from your machine.
- Keep your harness's own approvals on for shell commands: they are what guards the `igris` CLI from an agent.
