---
title: Workspace
description: Your rules, contexts, projects, documents, and kits, in a Git repository of plain files that follows you to every machine.
---

# Workspace

The workspace is a Git repository you own. It holds your rules for agents, the contexts you group work in, your projects, documents, and kits. Every machine you use joins it.

## Before you start

- Git on `PATH`.
- A Git remote you can push to (GitHub, GitLab, Gitea, a bare repository...), to reach your workspace from other machines. Igris uses the remote's own authentication and stores no credential.
- To create the remote on GitHub from Igris (`--create github`): the GitHub CLI, signed in with `gh auth login`.

Your workspace is where everything you shape with Igris lives: your rules for agents, the contexts you group your work in (a company, a client, personal projects), your projects, documents, and kits. It is a folder of plain files; every file Igris reads says what it is in its first lines, so you can arrange folders as you like.

Start with the guided first run. In a terminal it asks for each step; every step is also an option, and any can be skipped:

```powershell
igris space start                                       # asks: join or create, owner, remote, contexts, project folders
igris space start --owner "Your Name" --remote <git URL> --context "Acme:employer" --projects C:/Projects --yes
igris space start --join <git URL> --projects C:/Projects --yes   # another machine
```

Igris looks for Git checkouts up to three folders down under each folder you name, without following links or entering dependency folders. A checkout whose `origin` matches a workspace project (`git@github.com:me/app` and `https://github.com/me/app.git` are the same) is recorded for this machine; any other becomes a new project under the context its remote owner or parent folder names, or under `personal`, marked as guessed so you can move its file. Checkouts without a remote are skipped: another machine could not find them. So are a second checkout of a remote already proposed in the same scan, and linked Git worktrees: the main checkout is the project. You can run `igris space start` again: a context or organization already in the workspace is kept, and checkouts already recorded are skipped. `--create github --name NAME` creates the private repository with `gh` (you log in with `gh auth login`; Igris keeps no token); for other forges, create it yourself and pass `--remote`.

Bring in what you already have (notes, an old workbench, instruction files) with an import plan. Igris writes the plan to this machine and nothing else; you read it, change any action, then apply it:

```powershell
igris space import C:/Projects/notes --label notes   # writes imports/notes.plan.toml, imports nothing
igris space import --apply <plan file>              # one workspace commit
igris space import --undo notes                     # reverts that commit
```

The plan classifies each file: typed files keep their type, `AGENTS.md`, `CLAUDE.md`, and `GEMINI.md` become rules, files in an `ideas/` folder become ideas waiting for review, other Markdown becomes documents, with a scope guessed from a folder named like a context, an organization, or a project. A nested Git repository becomes a project and this machine's checkout, never copied. Secret-like files, transcripts, logs, files over 1 MB, hidden folders, dependencies, and builds are never stored; the plan says why, and `--apply` refuses a plan edited to copy one. Each imported file records `imported_from: <label>:<path in the source>`. Importing the same folder again shows only what changed; a file changed on both sides is a conflict with four choices: `keep` the workspace's version, `take` the imported one, `both` (the imported copy beside it, the default for content), or `merge` (both versions in one file with conflict markers, which `igris space check` reports until you resolve them). The source folder is never changed. `igris space start --import DIR` writes the same plan during the first run.

Keep anything else with `igris space add`: a small file is stored as is; a large one becomes a reference to where it lives, or a recipe that produces it on each machine; a secret is refused and only where it lives is kept:

```powershell
igris space add notes/glossary.md                                # as is, under assets/
igris space add .env --id coolify --location env:COOLIFY_TOKEN   # a reference: never the value
igris space add model.bin --recipe -- curl -L -o model.bin https://example.com/model.bin
igris space resolve model                                        # runs the recipe into this machine's cache
```

A repository can share rules, policies, and documents with everyone who works on it, open source or not, in `.igris/`:

```powershell
igris project init --share     # .igris/project.toml, AGENTS.md, documents/, policies/; commit them
igris project check            # validates .igris/, in CI too
```

Igris reads them from the checkout: `.igris/AGENTS.md` comes with the project's instruction files, documents are listed in the context package, and the policies apply in that project. A project that names an organization node is asked about once; Igris never contacts a node you have not accepted.

Any harness connected to Igris can help you fill and reorganize the workspace: ask it "help me write my rules for Acme". It calls `igris_space_show` to see what is there and what is still empty, edits the files with its own tools (under its own approvals), checks them with `igris_space_check`, and syncs them with `igris_space_sync` when you agree.

The same steps one by one:

```powershell
igris space init --owner "Your Name"        # or --kind organization for a company
igris space show
igris space check                           # validates every file, updates the catalog
igris space migrate --apply                 # moves the registry's projects into the workspace
igris space remote <git URL>                # any Git remote: GitHub, GitLab, Gitea, a bare repository
igris space sync                            # commits this machine's changes, takes the remote's, pushes
igris space clone <git URL>                 # on another machine: join the workspace
igris space fetch <path>                    # bring a document that stayed on the remote
```

`igris space init` creates the folder next to the registry (or `--dir`), with a README, your profile and rules in `me/`, and a `personal` context. A file with a problem is reported with its path and line; the others keep working. Each machine's registry keeps only where projects are checked out there. See [workspace formats](../reference/formats/workspace.md) for the file formats.

The workspace is a Git repository; Igris uses the remote's own authentication and stores no credential. Each machine holds only the essential files: settings, rules, skills, MCP servers, model profiles, secret descriptions, kit manifests, and the folder READMEs. Documents, ideas, references, and recipes stay on the remote, listed in the catalog with their title, until you or an agent reads one: `igris space fetch PATH`, or an agent's `igris_space_search` and `igris_space_read`, which fetches the file first. The context package lists at most 12 documents, the most related to the project first, and says how many there are in all. A machine that joins with `igris space clone` starts that way; the machine that created the workspace holds everything until you run `igris space slim` (or `igris setup --slim --apply`), which never takes out a file you changed and have not synced. A file fetched on demand goes back to the remote once it has not been read through Igris for 30 days (`keep_days` under `[workspace]` in the registry). `igris space sync` leaves out files that are invalid, look like secrets, or are larger than 1 MB, and says why. When a file changed on both machines, your version stays and the remote's sits beside it as `<name>.from-remote.<ext>`; nothing is overwritten. Without the remote, the work is committed locally and goes out at the next sync. You rarely need `igris space sync` yourself: the daemon watches the workspace folder, and a few seconds after your changes stop it checks them, commits the valid ones as `igris: <machine> — <files>`, and pushes them. A file that fails `igris space check` stays out and waits for you to fix it. Every two minutes the daemon takes the remote's new commits, replaying this machine's commits on top when both moved. When the same file changed on both sides, it stops and leaves everything as it was: run `igris space sync`, which keeps both versions. Each of these reactions is one line of `activity.log` in the daemon's state folder. Set `auto_sync = false` under `[workspace]` in the registry to commit only when you run `igris space sync`; the remote is still followed. When the workspace moves, and once when the daemon starts, the daemon also brings the harnesses you connected in step with it (`igris setup --reconcile`): an MCP server added to the workspace reaches each of them, one removed leaves them, and their hooks follow the Igris program when it moves. It never connects a harness by itself: a harness installed since setup, or a line Hermes needs by hand, is kept as a problem with the command that fixes it. Every problem the daemon finds in the background shows in `igris daemon status`, in `igris doctor`, and in a short "Workspace problems" section of the context package, so the agent of your next session can mention it and help: a file that does not go out, a conflict, a failed push, a harness to connect, lines Hermes needs by hand. Each clears as soon as the daemon no longer finds it. `igris daemon log` prints the last lines of `activity.log`.
