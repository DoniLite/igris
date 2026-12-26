---
bump: minor
---

Igris 0.3.0 works for more than your projects and keeps your machines in step without you. A harness can now work for a context with no project, the daemon syncs your workspace and harnesses by itself, agents reach your servers over SSH with keys Igris keeps, and an organization can share its skills, MCP servers, model profiles, and policies with the people working on its projects.

- Start a harness in a context folder of your workspace, or spawn a task with `--context ID`, to work for that context without a project: its rules, documents, secrets, MCP servers, and policy, and nothing from your other contexts.
- The daemon commits and pushes your workspace changes seconds after you make them, takes your other machines' changes, and updates each connected harness when an MCP server is added or removed. Each machine keeps only the workspace's essential files and reads documents on demand.
- `igris ssh ID` reaches a server declared in your workspace with its pinned host key and an SSH key kept as an Igris secret. Kits can use these servers and secrets, and a context policy can ask or deny per server.
- An organization's shares now carry skills, installed in contributors' checkouts, MCP servers each contributor accepts and runs with their own secrets, model profiles for tasks, and policies the pre-tool hook applies.
- At session start, Claude Code and Codex show what Igris thinks is worth doing; `igris doctor` and `igris fleet` report a harness that is signed out, out of quota, or does not start.
