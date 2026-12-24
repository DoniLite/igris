# Security policy

This file is the reporting policy; [docs/security.md](docs/security.md) explains the guarantees in more detail. Igris is not a sandbox and does not replace operating-system or harness permissions: agents run as your user, and a harness's own approvals remain the barrier around what an agent may run.

A process running as your user, an agent's shell command included, can do what you can: read the daemon's loopback token, edit the registry, or call the local API as you. The organization scoping of that API and of the MCP tools keeps well-behaved agents inside their project; it is not a barrier against code that runs as you. That barrier is the harness's approvals and sandbox, and the operating system.

What Igris does guarantee, and what a report against it is most useful for:

- It never reads harness credentials or proxies model conversations, and its generated harness configuration only adds deny or ask rules in entries it owns.
- Secrets stay on the machine, in the system's credential store or a file only you can read; they are never synced, sent to a peer or a model, or returned by an MCP tool or an API answer, and their values are redacted from the output of the processes Igris gives them to.
- Peer nodes authenticate with mutual TLS and pinned keys and may do nothing beyond the grants you give; the peer listener bounds connections, handshakes, request rates, and bodies; pairing, key rotation, and confirming a pending grant or a protected task's cancellation need a person at a terminal.
- Workspace reads stay inside the project, never follow symbolic links, and never return secret-like files; answers to a model are bounded.
- Kits and extensions run without a shell, in a cleared environment for kits, with their process trees ended at their time limits; a project's kit runs only after you accept its version.

## Reporting a vulnerability

Please use GitHub's private vulnerability reporting for this repository. Do not include credentials, private project files, or personal workbench data in a public issue.

Reports should include the affected version, the relevant harness and operating system, a minimal reproduction, and the impact. Allow time for assessment before public disclosure.
