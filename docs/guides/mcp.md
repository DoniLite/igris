---
title: MCP servers
description: Declare the MCP servers your agents use once, in your workspace, with their secrets kept on each machine and a scope like your rules.
---

# MCP servers

An MCP server gives an agent tools: a forge, a database, a documentation search. Igris keeps your servers in your workspace, once, and registers each one in your harnesses where its scope applies, the way each harness reads servers natively. A server's secrets never leave the machine's store: the entry Igris writes runs `igris mcp run`, which starts the server with them.

## Before you start

- A workspace (see [the workspace guide](workspace.md)).
- For a server that needs a token, the secret declared on this machine (see [the secrets guide](secrets.md)): `igris secret set github --env GITHUB_PERSONAL_ACCESS_TOKEN`.

## Declare a server

```powershell
igris mcp add github --secret github -- npx -y @modelcontextprotocol/server-github     # everywhere (scope all)
igris mcp add acme-db --scope context:acme --env LOG_LEVEL=info -- acme-db-mcp          # only in Acme's projects
igris mcp add docs --url https://mcp.example.com/mcp                                    # a remote server
igris mcp add coolify --scope context:acme --url https://coolify.example.com/mcp --header "Authorization=Bearer {secret:coolify}"
```

Igris writes `mcp/<id>.toml` in your workspace and commits it:

```toml
type = "mcp"
schema = 1
id = "github"
command = ["npx", "-y", "@modelcontextprotocol/server-github"]
secrets = ["github"]
```

`env` takes plain values only: Igris refuses a value that looks like a secret, so declare it as a secret instead.

A remote server that needs a token names its secret as `{secret:ID}` in a header or in its URL (for a server that takes the token in a query, such as `?token={secret:penpot}`):

```toml
type = "mcp"
schema = 1
id = "coolify"
url = "https://coolify.example.com/mcp"
scope = "context:acme"

[headers]
Authorization = "Bearer {secret:coolify}"
```

A header or URL holding what looks like a plain token is refused. Such a server needs `https://` (plain `http://` only to this machine). A remote server without secrets keeps a direct entry, and the harness handles its sign-in itself.

```powershell
igris mcp list          # scope, command or URL, and whether each secret is present on this machine
igris mcp remove docs
```

## Register them in your harnesses

```powershell
igris setup             # preview
igris setup --apply
```

- A server scoped `all` joins each harness's user configuration, beside Igris's own entry: Codex's `config.toml`, OpenCode's `opencode.json`, Antigravity's `mcp_config.json`, and Claude Code through `claude mcp add-json --scope user`. Hermes gets a snippet to paste in its `config.yaml`.
- A narrower scope goes to the project MCP files of the checkouts it covers, and nowhere else: `.mcp.json` (Claude Code), `.codex/config.toml` (Codex), `opencode.json` (OpenCode), `.agents/mcp_config.json` (Antigravity). Hermes reads no project file, so it gets only `all` servers; setup says so.
- A server scoped to a context or an organization also goes to the same files in that context's folder of your workspace (`contexts/<context>/`), so a harness started there gets it with no project. Those entries run `igris mcp run ID --context <context>`. The files belong to this machine: Igris lists them in the workspace's `.git/info/exclude`, so they are never committed or synced, and takes them out with its last entry.
- Each harness keeps its own approvals: Claude Code asks you to approve a project's servers, Codex reads a project's configuration only in projects you trust, Antigravity only in trusted workspaces. Igris never approves or trusts on your behalf.

Igris changes only the entries it wrote. An entry with the same name that you wrote is reported and left alone. A project MCP file your repository tracks is never written: add the server there yourself if every contributor should get it. A file Igris created in a checkout is announced, like skills: commit it, add it to `.gitignore`, or hide it with `igris skill sync --hide CHECKOUT`. It goes away when Igris's last entry in it does. `igris setup --remove --apply` takes out every entry Igris owns.

After you add, change, or remove a server, run `igris setup --apply` again.

## How a server starts

The harness runs `igris mcp run ID` (with `--project ID` in a project file). Igris reads the declaration, checks that the server's scope covers the project, adds each listed secret whose scope matches, and starts the command with the standard streams inherited: Igris is not between the harness and the server. When the scope does not cover the project, or a listed secret has no value here, it stops before starting and says which `igris secret set` to run.

A remote server with secrets is registered the same way, as `igris mcp run ID`, so its token is never written in a harness file. Igris then relays: it sends each message from the harness to the server with the headers filled in and the session id the server gave, and writes back the answers. It reads nothing else and follows no redirect. When the server refuses the token, the harness gets an error and Igris names the secret (`secret `coolify` refused by the server (HTTP 401)`), never its value.
