---
title: Secrets
description: Give Igris the tokens your work needs; they stay on the machine and reach only the processes Igris launches for the right project.
---

# Secrets

You give each machine its secrets yourself. Igris keeps them in the system's credential store, never syncs them, and never sends them to a model. It passes a secret only to processes it launches for a project in the secret's scope.

## Before you start

- A system credential store: Windows Credential Manager, the macOS login Keychain, or the Secret Service on Linux (GNOME Keyring, KWallet). Without one, Igris keeps values in a file of its own state readable only by you, and says so.

Give Igris the secrets your work needs, such as each organization's Coolify token, on each machine yourself. Igris keeps the value in the system's credential store (Windows Credential Manager, the macOS login Keychain, the Secret Service on Linux). On a machine without one, such as a server with no desktop session, it keeps the value in a file of its own state readable only by you, and says so. The workspace keeps only a description, next to the organization or context it concerns, so your other machines know which secrets exist:

```powershell
igris secret set acme.coolify --scope organization:acme --env COOLIFY_TOKEN --description "Coolify API token"
#   asks for the value without showing it; or pipe it in with --stdin
igris secret list              # ids, scopes, variables, and present / missing on this machine; never a value
igris secret remove acme.coolify [--description]
```

Igris gives a secret only to processes it launches for a project in the secret's scope (the project, its context or organization, or `all`): the tasks it runs, and commands you or a harness run through it:

```powershell
# The variable is read inside the launched process, so let that process expand it:
igris secret run --project billing -- pwsh -NoProfile -Command 'curl -H "Authorization: Bearer $env:COOLIFY_TOKEN" https://coolify.acme.example/api/v1/deploy'
# In a POSIX shell: igris secret run --project billing -- sh -c 'curl -H "Authorization: Bearer $COOLIFY_TOKEN" https://coolify.acme.example/api/v1/deploy'
```

Without `--project`, `secret run` uses the project of the Igris task it runs in, or the one containing the current folder; inside a task, another project is refused. A project's context or organization is the one its workspace file names. A secret is given under the scope and variable its description had when you set the value: if a change in the workspace widens the scope or renames the variable, the secret is no longer given, and a note says to run `igris secret set ID` again to agree to it. A variable Igris or a program loader relies on (`IGRIS_*`, `PATH`, `LD_*`, `DYLD_*`, `*_PROXY`, `NODE_OPTIONS`...) is refused, and so is a value under 4 bytes, too short to hide. Whatever comes back (a task's log and result, the harness's result file on disk, `secret run` output) has every value replaced by `[secret ID]` before it reaches a model or a record, in its base64, percent-encoded (either case, `+` for spaces), and JSON-escaped forms too, and so does any value overlapping it. `secret run` keeps the program and everything it starts together, in a Job Object on Windows and a process group elsewhere: Ctrl+C reaches the program, `SIGINT`, `SIGTERM`, `SIGHUP`, and `SIGQUIT` sent to Igris are passed to the whole group, and nothing it started outlives it with the values. Igris is no sandbox: a program running as you can still read your credential store.

On a server without a terminal, the daemon's loopback API does the same behind its token: `POST /v1/secrets/{id}` keeps a value, `GET /v1/secrets` lists, `DELETE /v1/secrets/{id}` removes; no answer carries a value, and peers never reach it ([the HTTP API reference](../reference/api.md#secrets)). A harness calling `secret run` from its own shell goes through its own approval. Igris injects nothing into a harness's own process.

## SSH keys and servers

An SSH key is a secret of its own kind: it never becomes a variable, and Igris shows only its public half.

```powershell
igris secret set mail.ssh --kind ssh-key --scope context:infra --generate
#   makes an ed25519 key and prints the public key for the server's authorized_keys
igris secret set mail.ssh --kind ssh-key --stdin < key   # or keep a key you have (no passphrase)
```

The server itself goes in the workspace, as `servers/<id>.toml` (see [the format](../reference/formats/workspace.md#servers)), naming the key. Pin its host key once, from a terminal, after checking the fingerprint against the one the server shows (`ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` there):

```powershell
igris server pin stalwart
igris server list
```

Then you, a task, or a harness reach it through the system's `ssh`, with the pinned host key and the kept key, never written to disk on Unix:

```powershell
igris ssh stalwart -- uptime     # a command; its output comes back with the key redacted
igris ssh stalwart               # a terminal session
```

A context policy can ask before or deny `igris ssh` per server (`[ssh]` in [the policy](../reference/harnesses.md#context-policies)). Give the server's account only the rights your agents need: a dedicated user, not root.

A value is never typed as an argument, never written to the workspace, synced, sent to a peer or a model, or printed. No MCP tool creates or reads one.
