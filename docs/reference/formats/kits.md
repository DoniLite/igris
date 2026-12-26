---
title: Kit manifests
description: The kit.toml format: runtimes, functions, parameters, and what a kit may use.
---

# Kits

A kit is a folder holding a script or program and a manifest, `kit.toml`, that says everything needed to set it up and call it (spec 0009).

## Where kits live

- `kits/<name>/` in the Igris workspace: the owner's kits, on every machine of the workspace.
- `.igris/kits/<name>/` in a project repository: the project's kits, offered only when working inside that project (a registered project containing the current folder).

Igris reads kits from those two folders only, never from another folder of a checkout or from the current folder, and never through symbolic links: a linked kit folder, `.igris` folder, or `kit.toml` is ignored or reported.

## The manifest

```toml
type = "kit"
schema = 1
name = "pdf-extract"            # plain name, equal to the kit's folder name
version = "0.2.0"               # MAJOR.MINOR.PATCH
description = "Extract text and tables from PDF files."
organizations = ["*"]           # "*" or plain organization ids; left out: any

[runtime]
kind = "mise"                   # mise | docker | none
tools = { python = "3.12", uv = "0.5" }  # mise only
setup = [["uv", "sync", "--frozen"]]    # mise only: argv lists run once per version
# docker only, exactly one of:
# image = "python@sha256:<64 hex>"      # pinned by digest
# build = "Dockerfile"                  # a relative path inside the kit

[docker]                        # docker only; these are the defaults
workspace = "read"              # the caller's folder at /work: read, write, or none
network = false                 # true lets the container reach the network

[[functions]]
name = "extract"                # plain, unique in the kit
description = "Text of a PDF file, page by page."
run = ["uv", "run", "{kit}/extract.py"]   # argv, run without a shell; {kit} is the kit's folder
input = "json"                  # json (parameters on standard input) or args
parameters = { type = "object", required = ["path"], properties = { path = { type = "string" } } }
time_limit = 300                # seconds, 1 to 86400, default 300

[uses]
kits = ["ocr"]                  # kits it may call
igris = ["context", "tasks"]    # Igris features it may call: context, memory.search, tasks, ideas, ssh
env = ["OCR_LANG"]              # variables passed through; reserved names (PATH, HOME, IGRIS_*, LD_*, ...) are refused; so are model provider credentials (ANTHROPIC_*, OPENAI_*, GEMINI_*, ...): use an Igris secret under another name
secrets = ["coolify-gurren"]    # Igris secrets it receives, under each secret's variable, where their scope covers the call
servers = ["stalwart"]          # servers of the workspace it reaches with `$IGRIS_EXE ssh`; needs "ssh" in igris
```

Unknown fields are refused, and every problem of a manifest is reported at once. `igris space check` reports an invalid `kit.toml` as a problem of that file; `igris kit list` lists an invalid kit with its problems rather than hiding it.

## The digest

`igris kit show NAME` prints the kit's digest, `sha256:<hex>`. The files of the kit folder are taken in order of their relative path (with `/`); for each one the hash receives the path's length in bytes (unsigned 64-bit, big-endian), the path, the content's length in the same encoding, and the content. `.git` folders are left out; a symbolic link anywhere in the kit makes the digest fail. The digest covers bytes as they are on disk: a checkout that converts line endings changes it, which publishing (K3) takes into account.

## Commands

- `igris kit new NAME [--runtime mise|none|docker] [--dir DIR]`: a starter kit in the workspace, with a script that reads its parameters as JSON.
- `igris kit list [--json] [--dir DIR]`: the workspace's kits, then the current project's.
- `igris kit show NAME [--json] [--dir DIR]`: one kit, the workspace's before the project's, with its manifest, problems, and digest.
- `igris kit call NAME FUNCTION [--args JSON] [--json]`: runs a function here (see below), printing its output.
- `igris kit publish NAME`: publishes a workspace kit as its manifest's version (see below).
- `igris kit revoke NAME [--version V]`: revokes one published version, or every one.
- `igris kit add URL NAME [--version V] [--as ALIAS]`: adds a kit published in another person's workspace, pinned (see below); `igris kit remove ALIAS` forgets it.
- `igris kit accept NAME`: a person accepts the current version of a project kit, a kit an organization shares, or an added kit, in a terminal, after seeing what it sets up and runs, the variables it receives, and the secrets it lists.
- `igris kit clean [NAME]`: removes kit environments; the next call rebuilds them.

## Calling a kit

`igris kit call`, `POST /v1/kits/{name}/call` on the daemon (`{"function", "arguments", "cwd", "chain"}`), and the MCP tool `igris_kit_call` run a function the same way:

- The kit is found from the caller's folder: the workspace's kit first, else the kit of the registered project holding that folder. A kit with problems is refused, and so is a kit whose `organizations` does not include the project's organization.
- A project kit runs only once a person accepted its version on this machine (`igris kit accept`, which needs a terminal); any change to the kit's files is a new version, asked again. Workspace kits are the owner's and need no acceptance.
- Each version is copied once into the machine's cache, `cache/kits/<name>/<first 16 hex of the digest>/kit`, and set up there: for `mise`, `mise install` of its tools, then its `setup` steps, in that copy. The `ready` marker holds the whole digest. mise runs with its own folders under the cache, never the user's configuration; tool installs are shared by every kit (`cache/kits/.mise`), since versions are pinned. For `docker`, the pinned `image` is pulled, or the kit's `build` file is built as `igris-kit-<name>:<digest start>`, with the kit copy as its build context; `igris kit clean` also removes the images it built (pulled images stay, other programs may use them).
- The function runs in the caller's folder with `{kit}` replaced by the copy's path, without a shell. Arguments are checked against `parameters` (at most 64 KB); `input = "json"` sends them on standard input, `input = "args"` as `--name value` pairs in name order.
- The environment is cleared: only system variables a program needs (such as `PATH`, `SystemRoot`, `TEMP`), the variables the kit lists in `uses.env`, and `IGRIS_KIT` (its name), `IGRIS_EXE` (the Igris program), `IGRIS_CALL` (the kits already calling), `IGRIS_USES` (its `uses.igris`), `IGRIS_SERVERS` (its `uses.servers`), `IGRIS_KIT_PLACE` (the call's place, `project:ID` or `context:ID`, when it lists secrets or servers), `IGRIS_REGISTRY`, `IGRIS_ORGANIZATION`, and, for a kit from someone else, `IGRIS_KIT_SOURCE` (its organization or the workspace it was added from) are passed.
- Each secret the kit lists in `uses.secrets` is given under the secret's own variable, read from this machine's store, when its scope covers the call's place: the project holding the caller's folder, the context folder of the workspace it is in, or the task it runs in (`igris_kit_call` passes the session's place). A listed secret that is not declared, has no value on this machine, or is scoped elsewhere stops the call and says which `igris secret set` to run or which scope it has. The kit's output and `calls.log` show `[secret <id>]` in place of each value. A kit an organization shares may receive only secrets scoped to that organization (`organization:ID` or `context:ID`); a kit added from another workspace never receives a secret scoped `all`.
- Each server the kit lists in `uses.servers` must be declared in the workspace and scoped to cover the call's place, or the call stops; the same origin rule applies as for secrets. `igris ssh` then checks the server's key and pinned host key as for a person, and a context policy's `[ssh]` rules still apply.
- A kit may call another kit only if it lists it in `uses.kits`; a kit already in the chain is refused, and chains go at most 4 deep.
- A kit shared by an organization or added from another person's workspace calls kits from that same source only, by the names they have there: another kit the organization shares, or another kit of that workspace that you added too (`igris kit add URL NAME`). Your own kits, and kits from any other source, are never reached from it, even under the same name. Each kit it calls runs only once you accepted that version, as when you call it yourself.
- A kit calls Igris through `$IGRIS_EXE` (the same registry as its caller, from `IGRIS_REGISTRY`), and only for the features it lists in `uses.igris`: `context` (`igris context resolve`), `memory.search` (`igris memory search`), `tasks` (`igris task spawn|list|show|cancel|message`, here or on a peer with `--node`), `ideas` (`igris idea add|list|show`), and `ssh` (`igris ssh ID -- COMMAND`, for the servers in `uses.servers` only, from the call's place: no `--project` or `--context`). Anything else is refused inside a kit, and so is what only a person does: pairing, grants, trust, secrets, setup, publishing, confirming a protected cancel. Its tasks and searches stay in the caller's organization (`IGRIS_ORGANIZATION`, set when the caller works in a registered project, required for `tasks` and `memory.search`), and a task it starts records `kit:<chain>` as its creator (`peer:<node>/kit:<chain>` on a peer). These checks prevent mistakes on one user account; trust rests on the workspace and revocation. CI, issue handling, or deploys become kits this way: a kit that receives a webhook or polls a forge starts a task with the harness of your choice.
- A `docker` kit runs in a container of its image, through `docker`, or `podman` when docker is absent: the kit copy read-only at `/kit` (`{kit}` is `/kit`), the caller's folder at `/work` (read-only unless `[docker] workspace = "write"`, absent with `"none"`), no network unless `[docker] network = true`, every capability dropped and no privilege gain, and only `IGRIS_KIT`, `IGRIS_CALL`, the `uses.env` variables, and the variables of its `uses.secrets` inside. A container left at the time limit is removed. A docker kit cannot list `uses.kits` or `uses.igris`, since the container does not reach the machine's Igris. Write the Dockerfile for the tools only: the kit's files are mounted when a function runs.
- Its process tree is contained and ended at `time_limit`. Standard output comes back, cut at 32 KB; standard error goes to the environment's `calls.log`, never to the model.

## Publishing and revoking

A workspace kit goes to your other machines through the workspace's Git remote, as a published version:

- `igris kit publish NAME` (or `igris_kit_publish` from an agent, or `POST /v1/kits/{name}/publish`) checks the kit, refuses it when a file looks like a secret (by name or content) or exceeds 1 MB, records `{version, digest, machine, session, at}` in `kits/<name>.versions.json`, commits the kit and that file as one change, and pushes. Changed content needs a new `version`; the same version with the same content is already published.
- Every machine holds each `kits/<name>.versions.json` and each `kit.toml`, so `igris kit list` and `igris_kit_list` show every kit with its standing (`published`, `draft`, or `revoked`) without downloading its other files. A kit's files are fetched from the remote when it is first called there, and its digest is checked against the published versions before it runs.
- A draft, content never published, runs only on the machine where it was last changed (not committed yet, or committed by that machine's sync); elsewhere it is refused until it is published.
- `igris kit revoke NAME [--version V]` marks the version, or every version, revoked, commits, and pushes. Each machine refuses a revoked version after its next sync and removes its environment.
- Project kits (`.igris/kits/`) are not published this way: they come with their repository and run after a person accepts each version.

## Kits an organization shares

An organization offers kits to the contributors of its projects through its node (spec 0008 §9), next to its shared rules and documents:

- A share lists a kit as `kits/<name>` in `include`. Its node offers the kit only while the files in its workspace are a published, unrevoked version, with that version, digest, publishing machine, and date.
- On a contributor's machine, inside a checkout whose `.igris/project.toml` names the node, `igris kit list` and `igris_kit_list` show the offered kits with `origin = "organization"` and who shares them. A local kit of the same name comes first.
- The first call of a version fetches its files from the node (`GET /peer/v1/kits/{name}?project=`), writes them under `cache/kits/.shared/<organization>/<name>/` beside the registry (never in a workspace), and checks them against the offered digest. A file path that is not plainly inside the kit is refused.
- A shared kit runs only after a person accepts that version on this machine, in a terminal: `igris kit accept NAME` inside the project shows the organization, the version, the digest, and what it sets up and runs. A new version is asked again.
- Offers are asked at each call (3 seconds at most). When the node answers without the kit (its version revoked, or the share or grant withdrawn), the call is refused and the kit's copies and environments on the machine are removed. When the node does not answer, the last offers it gave are used.
- A shared kit runs with the same limits as any kit; for isolation from the machine, its author gives it the `docker` runtime.

## Kits from another person

A kit someone published in their own workspace can be added by that workspace's Git URL:

- `igris kit add URL NAME [--version V] [--as ALIAS]` clones the workspace sparsely into the machine's cache (`cache/kits/.sources/`, never a workspace), takes its latest unrevoked version (or `V`), copies its files to `cache/kits/.added/<alias>/`, and checks them against the published digest. The remote's own authentication applies; a URL holding a password is refused, since Igris keeps no credential. Only the version whose files the remote holds now can be added.
- The kit is pinned: `igris kit list` and `igris_kit_list` show it with `origin = "added"`, its URL, publisher, and date, and it keeps that version until you add it again, which pins its current one.
- It runs only after a person accepts that version, in a terminal (`igris kit accept ALIAS`). Each call fetches the workspace first: a version its publisher revoked is refused and its copy removed; when the remote does not answer, the copy already here runs.
- `igris kit remove ALIAS` forgets it and removes its copies.
