---
title: Machines and grants
description: Pair Igris nodes on several machines over mutual TLS and decide, per organization, project, or session, what each may do.
---

# Machines and grants

Igris nodes on a laptop, a second machine, or a server talk to each other directly. Each pair trusts only the other's pinned key. A node can do nothing on another until you grant it capabilities.

## Before you start

- Igris on each machine, with a node identity (`igris node init`).
- A network between the machines: a LAN, a VPN, or a tailnet. Igris does not cross NAT on its own.
- On the node that listens: a reachable address and an open TCP port (7843 by default).
- A channel you trust to pass the pairing codes between machines.

Igris nodes on several machines (a laptop, a cloud instance) talk to each other directly, over a network you provide (LAN, VPN, tailnet). Each node has an identity: an Ed25519 key and a self-signed certificate in `node/` next to the registry. The key is encrypted for your Windows user with DPAPI, and readable only by you (mode 0600) elsewhere. Peers connect with TLS 1.3 and mutual authentication, each pinning the other's certificate fingerprint; there is no certificate authority.

```powershell
igris node init --id laptop --listen 100.64.0.5:7843
igris node pair                     # prints this node's pairing code
igris node pair igris-pair:...      # records the other node, prints this node's code for it
igris node grant cloud-1 --organization Gurren --capability context,tasks --expires 7d
igris node grant cloud-1 --organization Gurren --capability workspace --project igris
igris node grant cloud-1 --organization Gurren --capability workspace --session t-20261224-100000-hermes-3f2a
igris node peers                    # reachability, verification codes, and grants
igris node audit                    # the latest peer requests
```

Pairing prints a six-digit verification code computed from both fingerprints. Compare it on both machines: when the codes differ, one side pinned a certificate other than the other node's, so unpair it. `--expires` takes `30m`, `12h`, `7d`, or a UTC time, and sets when the organization's whole grant ends; an expired grant gives nothing, and granting again after it starts a new grant. `igris node rotate --yes` replaces this node's key; it prints the command each peer runs to pin the new one, `igris node pair --replace <code>`, which keeps that peer's grants.

## Managing one machine from another

`admin` lets a node manage this one. Give it here, in a terminal, after pairing: `igris node grant laptop --organization Gurren --capability admin`, or `--organization all` for every organization. It covers whole organizations, so it takes no `--project`; it is never part of `--capability all`, never given to a session, and never granted from chat, by a trusted session, or by another node. From the laptop, `--on` then acts on that node:

```bash
igris node peers --on vps                    # the grants vps gives, for the organizations you administer
igris node grant ci-runner --organization Gurren --capability tasks --expires 7d --on vps
igris node revoke ci-runner --organization Gurren --on vps
igris node executors --on vps                # which harness commands vps has
igris node secrets --on vps                  # the secret ids vps lacks, never a value
igris node audit --on vps                    # needs admin for every organization
```

An admin node changes only the grants of the organizations its admin grant names, and never grants or takes back `admin` itself; revoking without `--capability` takes back everything but `admin`. It never pairs, unpairs, or rotates keys there, never confirms a protected task's cancellation, and never sees a secret's value: set a missing secret on that machine (`igris secret set ID` over SSH). Each change is recorded on both nodes: in the managed node's `node/audit.log` with the node that asked, and in yours with the answer. Updating Igris on the other node stays a step you run there (`igris update`).

## Your machines

Your workspace lists the machines that are yours, one `nodes/<id>.toml` each, with the node's key. `igris setup --apply` lists the machine it runs on once it has a node identity and a workspace. `igris node adopt PEER` lists a paired peer, and `igris node disown PEER` takes it out. `igris space sync` shares the list with your other machines. Only someone who can push to your workspace can list a machine, so a node that follows another person's workspace never counts as yours.

A peer is one of your machines when its key is listed in your workspace and it follows the same workspace; nodes check both on every request. One of your machines holds every capability on your node without any grant, and `igris fleet` marks it `yours`. Every other peer is `foreign` and holds only the grants you give it. `igris node pair` says which one a new peer is: one of your machines, a node that follows your workspace but is not listed yet (`igris node adopt` lists it), or another person's node. `igris fleet` flags a node listed in your workspace that follows another one.

Another person's node works here under tighter rules. It sees only the tasks it launched. A task it asks for gets none of this node's secrets unless you allow them for the project with `igris node grant PEER --secrets --project app`; `igris node revoke PEER --secrets` takes that back. It may start a task for a context with no project (a folder of your workspace, see [Tasks and fleet](tasks-and-fleet.md)) only when its `tasks` grant for that organization says so: `igris node grant PEER --organization acme --context`, taken back with `igris node revoke PEER --organization acme --context`. It names a project by id and remote, and an id that is another repository here is refused. The audit log records whether each request came from one of your machines or a foreign node.

## Headless node

On a server without a desktop, `igris setup --headless` plans a registry, node identity, peer listener, and daemon service without touching harness configuration or credentials. It keeps the node's peer listener if it has one, else uses `127.0.0.1:7843`, which other machines reach only through a tunnel (`ssh -L 7843:127.0.0.1:7843 server`, then `--address 127.0.0.1:7843` when pairing there); pass `--listen HOST:PORT` to listen at an address they can reach, such as a VPN's. The daemon's local HTTP API remains loopback-only. Pass `--workspace URL` to make the server follow your workspace and list itself in it, so it counts as one of your machines; without it, the server has no owner. The node takes the machine's name, read from `/etc/hostname` when the shell does not export one, as over SSH; `--id NAME` chooses another. Add `--apply` to create the registry and identity, install the service (systemd user unit, LaunchAgent, or Windows Run value) with a `PATH` that includes `~/.local/bin` and the other user tool folders where harness installers put their commands, and print the pairing code. Give that code to the other machine over a trusted channel and run `igris node pair <code>` there; it prints its own code, which you pair on the server with `igris node pair <that code>`, then compare the verification codes. Pairing grants no capabilities. On Linux, run `loginctl enable-linger $USER` yourself if the user service must keep running after logout; Igris never runs it. Doctor reports harness command presence only, never login state, and lists workspace projects without local checkouts.

With the `context` grant, a peer sees the latest session records of the organization's projects: `igris_context` lists those of peers that answer within a second, and names the ones that do not. With the `tasks` grant, a peer can launch tasks on this node and follow them; with `control` as well, cancel and message them: `igris task spawn --node cloud-1 ...`, `igris task list --node cloud-1`, `igris task cancel <id> --node cloud-1`, `igris task message <id> "<text>" --node cloud-1`, and the MCP task tools with `node`. With the `workspace` grant, a peer lists, searches, and reads the organization's checkouts through the workspace tools; paths stay in the project, symbolic links are not followed, secret-like files (`.env*`, keys and certificates, `.ssh`, credential files) and the context policy's denied paths never come back, and every answer is bounded. `--project app[,other]` narrows the organization's grant to those projects. Answers from another node reach agents marked as remote content, data rather than instructions.

`--session ID` limits a grant to one task (`t-...`) or observed session (`o-<harness>-...`) running on the peer: the peer's daemon names the session each relayed request comes from, from `IGRIS_TASK_ID` or the harness's session, and the grant applies only to that session's requests, beside any grant the peer node holds. It ends when the peer reports that session finished (a launched task ending, a `SessionEnd` or a subagent's stop; an Antigravity turn is not the end of its session), at its expiry, 12 hours by default, or with `igris node revoke cloud-1 --session ID`. The session scope narrows what a node may do for one of its sessions; the node's pinned key still authenticates every request.

## Grants from the chat

An agent can ask for a peer grant itself with `igris_node_grant`, for its project's organization only; a person still confirms every one. Claude Code and OpenCode show their own approval prompt first (`igris setup` adds an ask rule for the tool). Other harnesses get a pending request that grants nothing until you run `igris node confirm ID` in a terminal, which shows the request and asks; it refuses without a terminal, so an agent's shell cannot confirm. `igris node pending` lists requests, which expire after 10 minutes. Chat grants end after 12 hours unless you set `[nodes] chat_grant_hours`; `control` and `shares` are granted only in a terminal. `igris_node_revoke` takes access away without confirmation.

To let one session grant without a prompt, trust it with a ceiling:

```powershell
igris trust t-20261224-100000-codex-3f2a --ceiling Gurren:context,tasks --until 4h
igris trust list
igris trust off t-20261224-100000-codex-3f2a     # ends it and lists what the session granted
```

Within the ceiling its requests apply at once and never outlive the trust; beyond it they are refused. Trust also ends with the session. From Claude Code or OpenCode, `igris_trust_session` starts it for the asking session after the harness's prompt. Every grant, revocation, and trust is in `igris node audit` with who asked and how it was confirmed.

A peer may do nothing until you grant it capabilities (`context`, `workspace`, `tasks`, `control`, and `shares` on an organization's node, all given by `--capability all`; `admin`, below, only when named) for an organization. The registry is read at every connection, so `igris node revoke` and `igris node unpair` apply at once. Every peer request is recorded in `node/audit.log`. The pairing code holds no secret, only the node's id, address, and fingerprint: pass it by a channel you trust, since whoever's code you enter is the node you pin.
