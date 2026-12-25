---
title: HTTP API
description: The daemon's loopback HTTP API: authentication, scoping, and every endpoint.
---

# Igris HTTP API

The Igris daemon serves a versioned HTTP API on the loopback interface. It is a first-class surface for dashboards, a TUI, or a web UI that a harness generates: clients read and drive Igris through it without touching the daemon's code.

## Connection

- Start the daemon with `igris daemon start` (or `igris daemon run` in the foreground). `igris daemon status` prints its address.
- The daemon listens on `127.0.0.1` only. The port is chosen by the system unless `[daemon] port` is set in the registry.
- Runtime files live in `daemon/` next to the registry: `daemon.json` (`pid`, `port`, `version`, `started`, and optionally `peer_address`, `state_dir`, `policies_dir`) and `token`. The token is regenerated at every start and readable by the user only.
- Every endpoint except `GET /v1/health` requires `Authorization: Bearer <token>`.
- The `Host` header must be `127.0.0.1:<port>` or `localhost:<port>`; other hosts get `403`, which stops DNS-rebinding pages in a browser.

## Versioning

Paths start with `/v1`. Additive changes (new endpoints, new fields) keep `v1`; a breaking change adds `/v2` alongside. Clients ignore fields they do not know.

## Errors

Errors are JSON objects `{"error": "<message>"}` with a 4xx or 5xx status: `401` without a valid token, `403` for a foreign host, `404` for an unknown endpoint or resource.

## Peer API

When `[node] listen` is set, the daemon also serves `/peer/v1` on that address to paired nodes only: TLS 1.3, mutual authentication, certificates pinned by fingerprint. Each request is checked against the grants of the calling peer and recorded in `node/audit.log`, with the caller's `relation` (`mine` or `foreign`).

Every request and answer carries an `Igris-Version` header with the sender's version; a request or answer without it comes from 0.1.2 or earlier. Two nodes work together when they share the major version and, before 1.0, their minor versions are at most one apart. Otherwise the serving node answers `409` with `{"error", "version", "update": {"node", "to"}}`, naming the node to update and the lowest version that works, and the calling node reports the same; only `/peer/v1/health` answers whatever the gap. A `404` for an endpoint an older node does not have yet says to update that node.

A node that follows a workspace also sends `Igris-Workspace` with its workspace identity (the root commit of the workspace repository) on every request and answer. A peer is one of the owner's machines when its key is listed in the serving node's workspace (`nodes/<id>.toml`) and it sends the same identity. Such a peer holds every capability on the node's organizations, computed for each request and never stored. Any other peer is foreign and holds only its grants.

- `GET /peer/v1/health`: `{"status", "node", "version", "api", "peer", "grants", "relation", "workspace"}`, where `peer` is the caller as this node knows it and `grants` what it may do here: its grants that have not expired, each with `expires` (a UTC time, or `null`). `relation` is `mine` or `foreign`, how this node sees the caller, and `workspace` this node's workspace identity, or `null`. `offers`, only for a caller holding `tasks` somewhere here (otherwise `null`), maps each harness this node runs to the model profiles it offers for it (spec 0023).
- `POST /peer/v1/tasks`: launches a task here, like `POST /v1/tasks`. Needs the `tasks` grant for the project's organization; `created_by` becomes `peer:<id>`. The body may carry `remote`, the project's remote as the caller knows it; a project id that is another repository here is refused (`409`). The task gets this node's secrets when the caller is one of the owner's machines; for a foreign caller only on the projects `igris node grant PEER --secrets --project IDS` allows, and otherwise its log says it started without them.
- `GET /peer/v1/tasks?organization=`, `GET /peer/v1/tasks/{id}?organization=`: tasks of the organizations the caller holds `tasks` for. A foreign caller sees, cancels, and messages only the tasks it launched; one of the owner's machines sees them all.
- `DELETE /peer/v1/tasks/{id}?organization=&by=`: needs `control` as well (`403` without it). A protected task stays pending; no peer can confirm.
- `POST /peer/v1/tasks/{id}/messages?organization=&by=` with `{"text": "..."}`: needs `tasks` and `control`; the sender is recorded as `peer:<node>/<by>`.
- Admin (spec 0014 M3), for a peer holding `admin` (a node grant; `404` for any other peer):
  - `GET /peer/v1/admin/grants`: `{"node", "peers": [{"id", "address", "grants"}]}`, each peer's grants for the organizations the admin grant covers (all with `organization = "all"`).
  - `POST /peer/v1/admin/grants` with `{"peer", "organization", "capabilities", "projects"?, "expires"?}`: grants on this node; `expires` is a duration or UTC time read on this node's clock. `403` for `admin` or an organization the admin grant does not cover, `400` for `all` or an invalid name, `404` for an unknown peer.
  - `POST /peer/v1/admin/revoke` with `{"peer", "organization", "capabilities"?}`: without capabilities, all but `admin`; `admin` is refused (`403`).
  - `GET /peer/v1/admin/executors`: `{"node", "executors": [{"harness", "program", "found"}]}`.
  - `GET /peer/v1/admin/secrets`: `{"node", "missing": [{"id", "scope", "env"}]}`, the described secrets this node holds no value for, in the covered organizations' scopes (scopes of every organization or of a context need admin for all). Never a value.
  - `GET /peer/v1/admin/audit?limit=`: the last entries of this node's audit log (at most 200), only with admin for every organization (`403` otherwise).
  Grants and revocations are recorded in the audit log with `requested_by: peer:<id>`.
- `GET /peer/v1/groups/{group}/notes?organization=`: `{"group", "active", "entries"}`, the group's board of that organization here and how many of the caller's tasks of the group are active. `POST` with `{"entries": [...]}` merges entries by id (`{"added"}`). Only for the node that launched a task of the group in that organization here, while its `tasks` grant covers that task; `404` for any other.
- `GET /peer/v1/projects/{id}/sessions`, `GET /peer/v1/projects/{id}/sessions/{session}`: the project's five latest session records, or one record. Needs the `context` grant for the project's organization.
- `GET /peer/v1/projects/{id}/files?path=&glob=&limit=`: `{"files": [path], "truncated"}`, files under `path` (the whole checkout by default) whose name, or path when the glob holds `/`, matches `glob`; at most 200.
- `GET /peer/v1/projects/{id}/search?query=&regex=&glob=&limit=`: `{"hits": [{"path", "line", "text"}], "truncated"}`, matching lines in path order (a literal unless `regex=true`, smart case), at most 200 and 64 KB; binary files are skipped, files are streamed whatever their size.
- `GET /peer/v1/projects/{id}/file?path=&offset=&lines=`: `{"path", "offset", "lines", "text", "more"}`, at most 500 lines and 128 KB from line `offset`.
- `POST /peer/v1/join` with `{"node", "person", "project", "address"?, "invitation"?}`: on a node serving an organization (`igris org init`), the one endpoint a node it does not know may reach; the caller's fingerprint comes from the handshake. A valid invitation for the project admits the node and grants its shares: `200 {"status": "joined", "organization", "project", "shares"}`. Otherwise the request waits for an admin: `202 {"status": "waiting", "organization", "note"}`. Unknown callers share one budget of 120 requests a minute; at most 100 requests wait.
- `GET /peer/v1/shares?project=`: `{"organization", "project", "shares": [{"id", "cache", "rules", "documents", "policies"}]}`, each item `{"path", "text"}`, the shares the caller's `shares` grant covers for the project; at most 16 KB a file and 64 KB an answer. `403` without the grant. Each share also lists `kits`: `{"name", "version", "digest", "publisher", "at", "manifest"}` for the published, unrevoked kits it includes.
- `GET /peer/v1/kits/{name}?project=`: `{"kit": {...as above}, "files": [{"path", "data"}]}`, the files of a kit a granted share offers for the project, `data` in base64, at most 5 MB together; `404` when no granted share offers a published version, `403` without the grant.
- The workspace endpoints need the `workspace` grant. Paths stay in the project (`400` otherwise), symbolic links are not followed, and secret-like files and the context policy's denied paths are neither listed, found, nor read.
- Every project endpoint takes `organization`, the requester's scope: another organization's project answers `404`. A grant with `projects` covers only those projects.

Without the grant an endpoint needs for an organization, its projects, sessions, and tasks answer `404`: a peer learns nothing of what it may not use. Bodies are limited to 256 KB, each peer to 120 requests a minute (`429` beyond), and a connection to two minutes.

## Endpoints

### `GET /v1/health`

No token. `{"status": "ok", "version": "0.1.0", "api": "v1"}`.

### `POST /v1/shutdown`

Stops the daemon after answering `{"status": "stopping"}`.

### `GET /v1/projects`

The registered projects: `{"projects": [{"id", "organization", "remote", "revision", "path", "active"}]}`. Empty without a registry. The registry is read on every request.

### `GET /v1/projects/{id}/context`

The context package of the project, resolved from its root: `{"project", "organization", "sections": [{"title", "lines", "omitted"}]}`. It is the output of `igris context resolve --json` run in the project root, plus a section with the sessions peers share (below). `404` for an unknown project.

### `GET /v1/projects/{id}/organization`

What the organization node named by the project's `.igris/project.toml` serves it, for the MCP server: `{"organization": null}` when it names none or one the person has not accepted, otherwise `{"organization": {"organization", "note", "items": [{"path", "label", "text"}]}}`. The node is asked with a three-second limit; shares that allow it are cached in `cache/organizations/<organization>/<project>.json` beside the registry and used, with a note, when the node does not answer; a refusal removes the cache.

### `GET /v1/projects/{id}/peer-sessions`

The latest session records of project `id` that peers granting `context` share with this node, asked of every peer in parallel with a one-second limit: `{"sessions": [{"node", "id", "updated", "harness", "title", "status"}], "silent": [peer id]}`, at most three per peer, newest first. `silent` names the peers that did not answer in time or failed; peers that answer `404` (no grant, or no such project) are left out.

### `GET /v1/projects/{id}/sessions`

The project's session records, most recently updated first: `{"sessions": [record]}`. A record has `id`, `title`, `goal`, `status` (`in_progress`, `blocked`, `done`), `done`, `decisions`, `next_steps`, `open_questions`, `notes`, `created`, `updated`, `updates`, and `facts`.

### `GET /v1/projects/{id}/sessions/{session}`

One record, or `404`.

With `node=<peer id>`, both session endpoints are relayed to that peer's API; the records are the peer's, each marked with `"node"`.

### `GET /v1/projects/{id}/files`, `/search`, `/file`

Relayed to the peer named by `node` (required, `400` without it: a local checkout is read with the harness's own tools), with the query of the peer endpoints below and `organization`. The answer is the peer's, marked with `"node"`.

### `POST /v1/decide`

The policy decision on the actions of one tool call, as hooks get it. Request:

```json
{"cwd": "C:/Projects/Gurren/app", "actions": [{"read": "src/main.rs"}, {"write": ".env"}, {"command": "git push"}]}
```

Answer: `{"decision": "no_objection"}`, or `{"decision": "ask" | "deny", "reason": "..."}`. The strictest decision of all actions wins. Igris never answers with an explicit allow: the harness's own rules still apply. `400` for a malformed request.

### Secrets

This node's local secrets (spec 0012). Write-only: no answer carries a value, and the peer listener never serves them, so each node's secrets are created on that node. Without a workspace, every call answers `409`.

- `POST /v1/secrets/{id}` with `{"value", "scope"?, "env"?, "description"?}` keeps the value in the system's credential store (or the file store where there is none) and, for a new secret, writes and commits its description; `scope` defaults to `all` and `env` is required for a new secret. Replacing a value keeps the description and agrees to its current scope and variable. Any other field is refused. `201` with `{"id", "store": "os" | "file", "described", "commit"}`; `400` with the reason, never the value.
- `GET /v1/secrets` gives `{"secrets": [{"id", "scope", "env", "description", "path", "state": "present" | "missing" | "file_store"}]}`, like `igris secret list --json`.
- `DELETE /v1/secrets/{id}[?description=true]` deletes the value on this node and, with `description=true`, removes and commits its description. `{"id", "removed": true, "commit"}`.

### `GET /v1/doctor`

The report of `igris doctor --json`: `{"registry", "problems", "findings": [{"severity", "scope", "harness", "message"}]}`, with severity `problem`, `gap`, `notice`, or `ok`. It runs the same checks, including read-only calls to harness CLIs.

### `GET /v1/memory/search?q=&organization=&limit=`

Hits from the memory index, best first: `{"hits": [{"title", "path", "kind", "scope", "project", "updated", "snippet"}]}`. `kind` is `session` or `doc`; `scope` is an organization id or `shared`. With `organization`, only that organization's and the shared scope are searched. `limit` defaults to 10, at most 50. Every word of `q` must match, each also as a prefix. The index is refreshed before the search.

### Jobs

Background work runs as jobs: `{"id", "kind", "status", "created", "started", "ended", "result", "error"}`, with `status` one of `queued`, `running`, `succeeded`, `failed`, `cancelled`. Jobs do not survive a daemon restart. The only kind so far is `memory-reindex`, which the daemon also queues when it starts.

- `GET /v1/jobs`: every job still kept (the last 50 finished ones, and any running).
- `POST /v1/jobs` with `{"kind": "memory-reindex"}`: starts a job, `202` with the job. `409` with the running job when one of that kind already runs.
- `GET /v1/jobs/{id}`: the job with its `log` (last 500 lines) and `log_dropped`.
- `DELETE /v1/jobs/{id}`: asks the job to stop. Cancellation is cooperative: the job ends as `cancelled` at its next check, keeping the work it finished.

### Tasks

A task runs a harness CLI in its own Git worktree: `{"id", "kind", "harness", "project", "organization", "title", "protected", "created_by", "worktree", "branch", "status", "created", "started", "ended", "result", "exit_code", "error"}`, with `status` one of `queued`, `running`, `stopping`, `succeeded`, `failed`, `cancelled`. `result` is the harness's final message, at most 8 KB. A task found unfinished when the daemon starts is `failed` with `error: "node restarted"`.

Every task endpoint takes an optional `organization`: with it, the request sees only that organization's tasks and projects, and anything else answers `404`. Agents pass their own.

- `POST /v1/tasks` with `{"harness", "project", "title", "instruction", "base"?, "organization"?, "created_by"?}`: creates the worktree on branch `igris/task/<id>` from `base` (default `HEAD`) and starts the harness, `201` with the task. `harness` is a built-in executor (`claude-code`, `codex`, `hermes`, `opencode`) or one defined in the registry (`[executors.<name>] command`), read at each request. `400` for a malformed request, an unknown harness (the message lists the known ones), an empty instruction, or one over 64 KB; `404` for an unknown project. The request cannot add harness arguments: those come only from `[executors.<harness>]` in the registry.
- `POST /v1/tasks` also takes `model`, a model profile id from this node's workspace (`models/<id>.toml`). The node passes the model string the profile maps to the harness with the harness's model flag, and records `model` on the task. `400` when this node does not offer the profile for that harness (the message lists the ones it offers), when the harness has no model flag, or when `model` is not a plain profile id. The same holds for `POST /peer/v1/tasks`.
- `POST /v1/tasks` also takes `group` (1 to 64 letters, digits, `-`, `_`, `.`, not starting with `.`) and `route` (a note on why the task was sent there, cut at 300 bytes); both are kept on the task. With `node=auto`, the daemon picks the node: candidates are this node (when the project is registered here) and the peers that answer within three seconds, fewest active tasks first (counting only the caller's organization), this node first on a tie. Only nodes that run the harness are candidates, and with `model` only those offering that profile for it; a node that does not list what it runs (an older version) is tried only without `model`. When no node offers the profile, `409` says what each offers: `no node offers `kimi` for opencode (a: sonnet; c: none)`. A refusal moves on to the next candidate; the task's `route` says which node was chosen, why, and which refused first. `409` with each node's reason when none accepts.
- `GET /v1/tasks?organization=`: the tasks, oldest first.
- `GET /v1/fleet?group=&organization=`: `{"group", "nodes": [{"id", "here", "reachable", "version", "compatible", "relation", "listed", "error", "tasks", "omitted"}], "active", "time"}`: this node's tasks and those of each peer (asked in parallel, three seconds each), limited to `group` when given, each task with `last_line`, its last log line cut short. A node shows at most 200 tasks, its active ones first kept, then the newest; `omitted` counts the others. `active` counts the queued, running, and stopping tasks across the nodes that answered; a node that does not answer has `reachable: false` and its `error`. `compatible` is `false` for a peer too far in version (its `error` says which node to update), `null` when its version is unknown. `relation` is `mine` for one of your machines, `foreign` otherwise, `null` when the peer does not answer; `listed` says whether its key is in your workspace's `nodes/`. `offers` maps each harness the node runs to the model profiles it offers (`null` for a peer that did not say).
- With `node=<peer id>`, `POST /v1/tasks`, `GET /v1/tasks`, `GET /v1/tasks/{id}`, `DELETE /v1/tasks/{id}`, and `POST /v1/tasks/{id}/messages` are relayed to that peer's API with this node's identity, carrying `organization` and `by`; the answer is the peer's, each task marked with `"node"`. Confirm, resume, and protect act on this node only.
- `GET /v1/peers?organization=`: `{"peers": [{"id", "reachable", "grants_given", "relation"}]}`, where `grants_given` is what each peer lets this node do there, limited to `organization` when given, and `relation` how the peer sees this node: `mine` (one of its owner's machines), `foreign`, or `null` when it does not answer. `offers` is what the peer runs for this node's tasks: each harness with its model profiles.
- `GET|POST /v1/peers/{peer}/admin/grants`, `POST /v1/peers/{peer}/admin/revoke`, `GET /v1/peers/{peer}/admin/executors|secrets|audit`: relays the person's request to the peer's admin endpoints with this node's key, answering what the peer answered; each is recorded in this node's audit log with the peer's status. Refused (`403`) to requests scoped to an organization: agents never manage another node.

- `GET /v1/tasks/{id}?organization=`: the task with its `log` (last 500 lines, standard output and error) and `log_dropped`.
- `DELETE /v1/tasks/{id}?organization=&by=`: asks the task to stop; `by` names who asks, for the audit log. The answer is the task with `cancel`: `stopping` (a launched task: on Unix the process group gets SIGTERM, then SIGKILL after 10 s; on Windows the Job Object is terminated at once; the task ends as `cancelled`, its worktree and branch stay), `signalled` (an observed session or subagent: a stop signal is written, see below), `pending` (a protected task: the request is recorded in `cancel_request` and the task keeps running), or `finished`. A `note` says when a stop reaches further than asked.
- `POST /v1/tasks/{id}/protect?organization=&by=`: protects the task.
- `POST /v1/tasks/{id}/messages?organization=&by=` with `{"text": "..."}`: queues a message for a running task; `202` with `to` (the task whose inbox holds it: a subagent's session) and an optional `note`. `400` when the text is empty, over 2000 bytes, holds control characters, or looks like a secret; `409` when the task has ended or holds 20 unread messages; `404` outside the organization. The audit log records the sender and size, never the text.
- `GET /v1/groups/{group}/notes?organization=&by=`: `{"group", "entries"}`, the group's board: entries `{id, node, author, at, kind, text, areas}` in time order. `POST` with `{"text", "areas"}` adds a note, or a claim when `areas` is given, and sends it right after, without waiting, to the nodes the group's tasks were launched on (`201` with the entry). A scoped request must come from one of the group's tasks here (`by` = its task id), else `403`; unscoped is the owner, whose request names the organization with `within=` when the group has boards in several (`409` otherwise; `404` when the group has no task or board here). The answer names the board's `organization`. `400` for an empty note, a claim without areas, oversize text, or a secret; `409` when the board holds 500 entries.
- `POST /v1/tasks/{id}/confirm?by=`: confirms the cancellation of a protected task. Person only: `403` with `organization`.
- `POST /v1/tasks/{id}/resume?by=`: lifts the stop signal of an observed session or subagent; `409` for a launched task. Person only: `403` with `organization`.
- `POST /v1/observe` with `{"harness", "session", "agent"?, "agent_type"?, "cwd"?, "event"}`: what a hook saw. Records the session as an observed task `o-<harness>-<session>` (project and organization from `cwd`), and a subagent as its child `o-<harness>-<session>.<agent>`. `SubagentStop` ends the child, `SessionEnd` the session and its children: `succeeded`, or `cancelled` after a stop. Observed tasks keep their status across daemon restarts.

Stop signals are files `signals/<task id>.json` next to the registry, `{"by", "reason", "at"}`. Pre-tool hooks read them locally, so a stop holds while the daemon is down; ending the session or a resume removes them. Task ids are letters, digits, `-`, `_`, and `.`; anything else answers `400`.

### Peer grants from chat

An agent may ask for a peer grant on the loopback API; a person still confirms every grant. Both endpoints answer `404` for an unknown or unpaired peer and `400` for malformed requests. `control` and `shares` are refused here (`400`): only a person grants them with `igris node grant` in a terminal.

- `POST /v1/peers/{peer}/grants` with `{"organization", "capabilities", "projects"?, "session"?, "expires"?, "requested_by", "confirmation"}`; `capabilities` is a list of `context`, `workspace`, `tasks`; `requested_by` names the requester (from the MCP server's `actor()`). `confirmation` is either `"harness-ask"` (the harness's own approval just happened) or `"pending"` (the request waits for a person). Grants made here end after 12 hours unless `expires` asks for less; a longer `expires` is refused. The owner may set `[nodes] chat_grant_hours = N` (1 to 720, default 12) in the registry to raise the default and maximum.
  - `"harness-ask"` applies the grant at once and answers `200 {"status": "granted", "peer", "organization", "capabilities", "projects", "session", "expires", "requested_by", "confirmed": "harness-ask"}`.
  - `"pending"` grants nothing and stores one user-only JSON file in `pending-grants/` beside the registry with a random 8-character id (lowercase letters and digits), expiring after 10 minutes; it answers `202 {"status": "pending", "id", "expires", "grant_expires", "note"}`. A person lists and applies or refuses it with `igris node pending` and `igris node confirm ID [--refuse]` in a terminal (confirming shows the request and asks; it refuses without a terminal, so an agent's shell cannot confirm); expired pending requests are refused and deleted. There is no HTTP or MCP route to confirm a pending grant.
- `DELETE /v1/peers/{peer}/grants?organization=&capabilities=&session=&by=`: always allowed, with no confirmation; `capabilities` is a comma-separated list, `by` (or `requested_by`) names the requester for the audit log. With `session`, removes only that session's grants (`node::end_session`); otherwise revokes the named organization/capabilities or all of the peer's grants (`node::revoke`).
- A request with `"from": "<task or session id>"` from a session the person trusts (G3) applies without a prompt when the ceiling holds the organization and every capability, as `"confirmed": "automatic"`, its end capped at the trust's; beyond the ceiling a `pending` request answers `403` instead of waiting.
- `POST /v1/trusts` with `{"session", "ceiling": ["ORG:caps"], "until", "requested_by", "confirmation": "harness-ask"}` starts a trust after the harness asked the person; any other confirmation answers `400` with the terminal command (`igris trust`). Trusts are kept in `trusts.json` beside the registry and end with their session.
- Every grant applied through this endpoint (including one confirmed from pending in a terminal) and every revocation through this endpoint appends a line to `node/audit.log` with `time`, `peer`, `request`, `requested_by`, `confirmed` (`"harness-ask"`, `"terminal"`, or `"none"` for revocations), and `status`; `igris node audit` shows it.

### Kits

- `GET /v1/kits?cwd=`: `{"kits": [...]}`, the workspace's kits and, when `cwd` is inside a registered project, that project's, each with its origin, functions, and problems.
- `POST /v1/kits/{name}/publish` with an optional `{"session"}`: publishes a workspace kit as its manifest's version and answers `{"published": {"version", "digest", "machine", "session", "at"}, "new", "notes"}`; a refusal (problems, a secret-like or large file, a version already published with other content) answers `422`.
- `POST /v1/kits/{name}/call` with `{"function", "arguments"?, "cwd", "chain"?}`: runs the function as [docs/formats/kits.md](formats/kits.md) describes and answers `{"exit_code", "output", "truncated", "timed_out"}`; a refusal (unknown kit, problems, a project kit not accepted for this version, another organization, an undeclared or looping caller, bad arguments) answers `422` with the reason.
