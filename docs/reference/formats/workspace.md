---
title: Workspace formats
description: The typed files of an Igris workspace and a repository's .igris/ files, field by field.
---

# Workspace file formats

An Igris workspace is a folder (a Git repository once synchronization lands) whose root holds `igris.toml`. Igris reads every **typed file** below the root, wherever it is: a file is typed when it declares `type` and `schema`. Folders can be arranged and rearranged freely. Folders named `.git`, symbolic links, and paths ignored by `.gitignore` are skipped.

## Declaring a type

TOML files declare it at the top level:

```toml
type = "project"
schema = 1
```

Markdown files declare it in front matter: `---` lines around flat `key: value` pairs.

```markdown
---
type: rules
schema: 1
scope: context:gurren
---
# Rules for Gurren work
```

Files without a type are ignored: READMEs, notes, and assets can sit next to typed files. A file with a type this Igris does not know, a schema it does not read, or a missing required field is reported by `igris space check` with its path (and line, for TOML syntax errors); every other file keeps working.

## Types, schema 1

| Type | Format | Required | Optional |
|---|---|---|---|
| `workspace` | TOML, only `igris.toml` at the root | `kind` (`personal` or `organization`), `owner` | |
| `profile` | TOML | `name` | `languages`, anything else for your own use |
| `context` | TOML | `id` | `kind` (`employer`, `client`, `personal`, `community`, `other`), `name` |
| `organization` | TOML | `id` | `name`, `[node]` (`id`, `address`, `fingerprint`) |
| `project` | TOML | `id`, `remote`, `context` or `organization` | `branch` (default `main`), `assets` |
| `rules` | Markdown | | `scope` (default `all`) |
| `policy` | TOML | | `scope` (default `all`) |
| `document` | Markdown | | `scope` (default `all`), `audience` |
| `reference` | TOML | `id`, `kind`, `location` (never a secret value) | `name`, `sha256`, `size`, `note` |
| `recipe` | TOML | `id`, `command` (a list) or `kit` | `output`, `sha256`, `size`, `note` |
| `share` | TOML | `id`, `audience` | |
| `kit` | TOML | `id` (or `name`) | see spec 0009 |
| `idea` | Markdown | `id`, `status` (`review`, `ripe`, `promoted`, `dropped`) | `scope` (default `all`), `captured`, `from`, `promoted_to`, `reason` |
| `secret` | TOML | `id`, `env` (a variable name); `kind = "ssh-key"` instead of `env` for an SSH key | `scope` (default `all`), `description`; never a value |
| `server` | TOML | `id`, `host`, `user`, `key` (an ssh-key secret) | `port` (default 22), `host_key` (pinned with `igris server pin`), `scope` (default `all`), `description` |
| `skill` | a folder: `SKILL.md` and its files | `SKILL.md` with `name` and `description` | `skill.toml` beside it: `scope` (default `all`), `imported_from`, `command`, `[source]` |
| `mcp` | TOML | `id`, `command` (a list) or `url` | `secrets` (ids of declared secrets), `env` (plain values), `headers` (a remote server's, may name `{secret:ID}`), `scope` (default `all`); never a secret value |
| `node` | TOML | `id` (the node id), `fingerprint` (`sha256:` and 64 lowercase hex digits) | `name` |

- Ids are plain names: letters, digits, `-`, `_`, `.`, at most 64 characters, not starting with a dot. An id is defined once per type.
- A scope is `all`, `context:<id>`, `organization:<id>`, or `project:<id>`, and must name a file that exists.

## Skills

A skill is a folder holding a `SKILL.md` in the open Agent Skills format, plus the scripts, references, and assets it uses. It needs no `type` line: Igris recognizes a `SKILL.md` wherever it sits.

- `SKILL.md` front matter (YAML): `name`, lowercase letters, digits, and `-`, at most 64 characters, equal to the folder's name; `description`, at most 1024 characters. Other keys are left to the harnesses. Igris never changes this file.
- `skill.toml` beside it, optional: `type = "skill"`, `schema = 1`, `scope` (default `all`), `imported_from` for an imported skill, `command` (`true`, the default, offers it as `/<name>`; `false` does not; a name renames the command), and a `[source]` table for a skill added from a Git repository (`url`, `path`, `ref`, `commit`, and `digest`, the skill's content when fetched; `igris skill update` reads it). A `skill.toml` without a `SKILL.md` beside it is reported.
- The catalog lists a skill with type `skill`, its name as id, its scope, and its `SKILL.md` path. Names are unique across the workspace.
- A symbolic link anywhere in the folder makes the skill invalid; Igris never follows or copies it.
- A machine with a partial clone holds each skill's whole folder, not only `SKILL.md`.

## MCP servers

An `mcp` file declares one MCP server. `igris mcp add` writes it to `mcp/<id>.toml`; you may move it anywhere in the workspace.

```toml
type = "mcp"
schema = 1
id = "github"
command = ["npx", "-y", "@modelcontextprotocol/server-github"]   # or url = "https://..."
secrets = ["github"]          # declared secrets; each gives its own variable
env = { LOG_LEVEL = "info" }  # plain values only
scope = "context:acme"        # default all
```

- `command` (a stdio server) or `url` (a remote one), never both. The id `igris` is Igris's own.
- `secrets` names secrets declared with `igris secret set`; their values stay in each machine's store. A remote server takes no `secrets`: it names them as `{secret:ID}` in `[headers]` values or in its `url`, and `igris mcp run` relays to it with the values filled in. Such a server needs `https://` (plain `http://` only to this machine). Igris sets `Host`, `Accept`, `Content-Type`, `Content-Length`, `Mcp-Session-Id`, `Transfer-Encoding` and `Connection` itself.
- A header value or a URL query holding what looks like a plain token makes the file invalid.
- An `env` value or a `command` word that looks like a secret makes the file invalid, as does a variable Igris or the system relies on (`PATH`, `IGRIS_*`, `LD_*`, ...).

## Servers

A `server` file declares a machine your agents may reach over SSH. Write it to `servers/<id>.toml`:

```toml
type = "server"
schema = 1
id = "stalwart"
host = "mail.example.com"
port = 22                      # default 22
user = "igris-audit"
key = "mail.ssh"               # a secret of kind ssh-key
scope = "context:infra"        # default all
host_key = "ssh-ed25519 AAAA..."   # written by igris server pin
```

- `host` is a name or an address, and neither `host` nor `user` may start with `-`.
- `host_key` is one public host key, `<type> <base64>`, of type `ssh-ed25519`, `ecdsa-sha2-nistp256`, `ecdsa-sha2-nistp384`, `ecdsa-sha2-nistp521`, or `ssh-rsa`. Only `igris server pin` should write it, after a person checked the fingerprint.
- `key` names a secret declared with `igris secret set ID --kind ssh-key`. Its description holds `kind = "ssh-key"` and no `env`: an SSH key never becomes a variable.

## Your machines

A `node` file lists one of the workspace owner's machines by its node id and key. `igris node adopt` writes it to `nodes/<id>.toml`, and `igris setup --apply` writes the machine's own file.

```toml
type = "node"
schema = 1
id = "laptop"
fingerprint = "sha256:0f0f…"   # the node's key, as `igris node show` prints it
name = "Work laptop"           # optional
```

- A node id and a key are listed once each.
- Only someone who can push to the workspace can list a machine. With the workspace identity (its root commit), this is how two nodes know they belong to the same person.

## Model profiles

A `model` file names a profile for launched tasks and maps each harness to the model string that harness takes. Requests name the profile, never the model string, so each node runs only the models its owner listed.

```toml
type = "model"
schema = 1
id = "kimi"
description = "Kimi K2 for long refactors"   # optional
[harnesses]
opencode = "moonshotai/kimi-k2"
hermes = "kimi-k2"
```

- A model string has 1 to 200 characters, starts with neither `-` nor a space, and holds no control character. `igris space check` reports any other.
- A node offers a profile for a harness when the profile names that harness and the harness is installed there. `igris models list` shows both.
- These profiles are separate from the registry's `[model_profiles]`, which `igris models show` reads and launched tasks do not use.

## Rules and documents in the context package

The context package of a project carries, after the project's own instruction files:

- the `rules` files whose scope is the project, its context or organization, or `all`, in that order, verbatim without front matter and labeled with their path;
- the `document` files of the same scopes, listed with their path and first `# ` heading, not copied.

- the number of `idea` files of the same scopes waiting for review (`review` or `ripe`), never their content.

A file scoped to another context, organization, or project never reaches the package. A file without `scope` is `all`: it reaches every project, so give company material its scope. The package tells the agent to follow the project's own instructions where a workspace rule disagrees, and to say so.

The package also names the workspace and the tools a harness uses to help shape it (`igris_space_show`, `igris_space_check`, `igris_space_sync`). `igris_space_show` counts a rules or document file as still empty while its body holds only headings and the starting text of `igris space init`.

## Catalog

`igris space check` writes `catalog.json` at the root: the valid typed files with their type, id, scope, and path, sorted, without timestamps. Machines read it to know what exists without scanning; Igris rebuilds it, nobody edits it.

## Sharing classes

`igris space add FILE` stores a file under `assets/` in one of three classes and says why:

- **as is**: the file itself, when it is under 1 MB and neither its name nor its content looks like a secret;
- **reference** (`--location WHERE`): `assets/<id>.reference.toml` records where the asset lives and how to check it. The location carries its kind (`https://` becomes `url`, `s3://`, `env:NAME`, `keychain:NAME`, any other scheme); a machine path (`C:\…`, `/…`, `~/…`, `file:`) is refused, since the workspace travels. `sha256` and `size` are recorded, except for a secret, whose hash would let anyone check a guess;
- **recipe** (`--recipe -- COMMAND ARGS...`): `assets/<id>.recipe.toml` records the command that produces the file, its `output` name, `sha256`, and `size`.

A secret-like file is refused unless you give a reference to where it lives (`env:NAME` or `keychain:NAME`); it is never stored or produced by a recipe. Transcripts and logs are refused in every class. The id defaults to the file name without its extension (`--id` to choose).

`igris space resolve ID` resolves a recipe into this machine's cache (`cache/<id>/` beside the registry, never the workspace): it runs the command there, with no shell and a program found on `PATH` outside the workspace and the cache, unless the output is already there with the recorded hash, and reports a hash that does not match. A reference copies nothing: Igris says where the asset lives and, for `env:NAME`, whether it is set on this machine. Recipes that use a kit wait for spec 0009.

## Imported files

`igris space import` adds `imported_from: <label>:<path>` to each file it brings in: the source label the person chose and the path inside that source, never a machine path. Markdown that had no front matter gets one (`type: rules`, `document`, or `idea`, `schema: 1`, a `scope`); a typed TOML file gets `imported_from = "..."` as its first line. A file holding both ends of a merge (a line starting with `<<<<<<< ` and a later one starting with `>>>>>>> `) is reported by `igris space check` and stays out of the catalog and the context package until resolved. The plan and what each import wrote stay in machine state, in `imports/` next to the registry.

## Synchronization

The workspace is a Git repository (`igris space init` creates it; `igris space remote URL` names its remote).

- **Joining**: `igris space clone URL` makes a partial clone (`--filter=blob:none`) with a non-cone sparse checkout. The machine holds `igris.toml`, `catalog.json`, `README.md`, `.gitignore`, and every typed file but `document` files. Documents stay on the remote; the catalog still lists them. `igris space fetch PATH` adds one to the sparse checkout, which downloads it. A remote without partial clone support gives a full clone.
- **Catalog on a partial machine**: `igris space check` keeps the catalog entries of tracked files this machine does not hold, so a partial machine never drops them. Entries are sorted by path.
- **Sync**: `igris space sync` commits this machine's changes, except files that are invalid, have a secret-like name, look like they hold a secret, or exceed 1 MB; each is reported with its reason. It then fetches, rebases on the remote (or merges when the rebase stops), regenerates the catalog, and pushes. A file changed on both sides keeps this machine's version in place and the remote's as `<name>.from-remote.<ext>`; the catalog is never merged by hand.
- **Offline**: a sync without the remote commits locally; the next sync pushes.
- **In the background**: the daemon fetches every 15 minutes and fast-forwards only when the working tree is clean and nothing is ahead. It never prompts for credentials.
- **Commits**: under the person's Git identity, or "Igris on <machine>" when Git has none.

## Projects and checkouts

A project is defined once, in the workspace. Each machine's registry says where it is checked out:

```toml
[workspace]
path = "C:/Users/me/AppData/Roaming/igris/workspace"
keep_days = 30   # optional: days a file fetched on demand stays here unread
auto_sync = true # optional: false leaves local changes to `igris space sync`

[[checkouts]]
project = "app"
path = "C:/Projects/Gurren/app"
```

`igris space start --projects DIR` fills both: it recognizes a checkout by its `origin` remote, compared as `host/owner/repo` in lowercase whatever the URL form, records the checkout of a known project, and writes a project file for a new one (`contexts/<context>/projects/<id>.toml`, `organizations/<organization>/projects/<id>.toml` for an organization you work with, or `projects/<id>.toml` in an organization workspace).

The registry's own `[[projects]]` still work; `igris space migrate --apply` moves them into the workspace (a project file under the context named by its organization) and records their checkouts.

## Project files: `.igris/`

A repository can carry its own Igris files, read from the checkout so they follow the branch you are on. Nothing in them grants anything or runs:

```text
.igris/
  project.toml        type = "project", schema = 1, id; optional organization, [organization_node], [context] shares
  AGENTS.md           rules for agents, shown with the project's instruction files, first and verbatim
  policies/*.toml     deny and ask rules (the policy format); every path pattern is relative to the repository root, `**/x` included; an absolute pattern, or one with a `..` segment, makes the file invalid
  documents/*.md      listed in the context package with their title
  references/*.toml   typed references (see sharing classes)
```

```toml
type = "project"
schema = 1
id = "billing-api"
organization = "acme"

[organization_node]
id = "acme-hq"
address = "igris.acme.example:7443"
fingerprint = "sha256:..."   # optional; pinned at first contact otherwise

[context]
shares = ["engineering"]
```

- `igris project init [DIR] [--share]` writes `project.toml` (and with `--share` the `AGENTS.md`, `documents/`, and `policies/` skeleton) without overwriting anything; `igris project check [DIR]` reports each problem with its file (invalid project file, policy, or reference; a secret-like file or content; a link, never followed) and fails when there is one, for CI.
- The project's policies add to the context policy for actions in that project; the strictest decision wins. An invalid policy file is left out and reported by `igris project check`; the others still apply.
- A `.igris` that is a link (or a file) is never read or written; `igris project check` reports it. `.igris/AGENTS.md` content that looks like a secret is left out of the context package.
- **First contact**: when a checkout names an organization node this machine has not met, `igris project check` and `igris space start` show the organization, node, address, fingerprint, and the shares asked for, and ask once in a terminal. The answer is kept per node in `nodes.toml` beside the registry; a node whose address or fingerprint changed is asked about again. Without a terminal nothing is contacted, and `igris project node accept|refuse [DIR]` decides. A refused node is never contacted.

## Shares

In an organization workspace, `shares/<id>.toml` says what the organization's node serves, and to whom:

```toml
type = "share"
schema = 1
id = "engineering"
audience = "contributors"          # the people working on the projects below
projects = ["billing-api"]
include = ["AGENTS.md", "documents/glossary.md", "policies/engineering.toml", "skills/review"]
cache = true                       # contributors may keep a copy on their machine
```

- Only `audience = "contributors"` is served for now; members, roles, and named people come later.
- `include` names typed rules, documents, and policies of the workspace; other files, secret-like files or content, links, and paths outside the workspace are left out. Each file is cut at 16 KB and an answer at 64 KB.
- `include` may also name a skill folder of the workspace (`skills/review`). Each contributor's machine installs it in the harness project skill folders of its checkouts of the covered projects, never in a user folder. It is renamed `<organization>-<name>` when the person has a skill of that name, and the package says so. Its `skill.toml` stays in the organization workspace, and a skill holding a file that may not leave the workspace is not offered. `igris skill sync`, `igris setup`, and the background reconcile bring the copies up to date when the skill changes, and remove them when the share no longer covers the project. Copies stay as they are while the node does not answer.
- `include` may also name an MCP server declaration (`mcp/penpot.toml`). Contributors see it in `igris setup` and accept each version with `igris org accept-mcp ID`, in a terminal in the checkout; only then does `igris setup --apply` add an `igris mcp run ID --project ID` entry to that checkout's project MCP files. The server runs with the contributor's own values of the secrets it lists, scoped to the organization (`igris secret set ID --env NAME --scope organization:ORG`), in the variables the organization's secret descriptions name; the organization never sends a value. A server named like one of the contributor's own is not installed.
- `include` may also name a model profile (`models/kimi.toml`). A task started on a contributor's machine for a covered project may name it with `--model`, like one of the contributor's own profiles; a profile of the contributor's with the same id comes first, and the package says so.
- A contributor receives a share only with a `shares` grant of the organization's node for the project (`igris org invite`, `igris org approve`), narrowed to named shares or covering every share of the project.
- A shared policy (`policies/engineering.toml`) holds the policy format (`[paths] deny`, `[commands] ask` and `deny`, `[ssh]`) besides `type`, `schema`, and `scope`; its path patterns are relative to the repository, as a project's own policies are. The pre-tool hook applies it in the contributor's checkouts of the covered projects, together with the context's and the project's policies: the strictest decision wins, and a decision it makes names it (`denied by acme / engineering share: ...`). The hook reads the policies this machine kept at the last session start or `igris org shares`, never asking the node on a tool call; when none were ever kept, it applies none and the package says the organization's policies could not be loaded. A revoked share's policies go at the next session start. Harnesses configured with `igris policy apply` rather than a pre-tool hook do not receive shared policies.
- Without `cache = true`, the rules and documents are not kept on the contributor's machine; the skills, MCP server offers, and policies are, since they keep working without the node. A cache keeps the end of the grant it came with and is dropped once it has passed. One answer carries at most 50 shares.
