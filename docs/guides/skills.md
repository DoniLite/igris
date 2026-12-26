---
title: Skills
description: Keep the skills your agents use once, in your workspace, each with the scope it belongs to.
---

# Skills

A skill teaches an agent one way of working: when to use it, what to do, and the scripts or references it needs. Claude Code, Codex, OpenCode, Hermes, and Antigravity all read skills in the same open format, a folder holding a `SKILL.md`. Igris keeps your skills in your workspace, once, so every machine you use has them, and gives each one a scope, like your rules.

Igris then installs each skill into your harnesses where its scope applies, the way each harness reads skills natively.

## Before you start

- A workspace (see [the workspace guide](workspace.md)).
- A skill folder: a `SKILL.md` whose front matter has `name` (lowercase letters, digits, and `-`, at most 64 characters, the same as the folder's name) and `description` (at most 1024 characters), plus any files the skill uses.

```markdown
---
name: pdf-forms
description: Fill PDF forms from a table of values. Use when the user asks to fill or batch-fill a PDF form.
---
# Filling PDF forms
...
```

## Add a skill

```powershell
igris skill add C:/skills/pdf-forms                        # offered everywhere (scope all)
igris skill add C:/skills/acme-release --scope context:acme # only in Acme's projects
```

Igris copies the folder to `skills/<name>/` in your workspace and commits it. You can move it anywhere in the workspace afterwards: Igris finds a skill by its `SKILL.md`, wherever it is. It never changes `SKILL.md`; the scope goes in a `skill.toml` beside it:

```toml
type = "skill"
schema = 1
scope = "context:acme"
```

Nothing is copied when a file in the folder cannot enter a workspace: a link, a secret-like name or content (`.env`, a key), a file over 1 MB, a transcript or log. Igris names each one and why; remove them or keep them elsewhere, then add the skill again.

## Add a skill from a repository

Many skills are published in Git repositories. Give the address instead of a folder:

```powershell
igris skill add https://github.com/acme/skills --folder skills/pdf-forms
igris skill add git@github.com:acme/skills.git --folder skills/acme-release --ref v2 --scope context:acme
```

`--folder` names the skill's folder in the repository; leave it out when the repository is one skill. When it holds several, Igris lists them. `--ref` follows a branch or tag; without it, the repository's default branch. Igris fetches over https, ssh, or `file://` only, never plain http, `git://`, or a Git remote helper, and does not ask for a password: use an address your Git credentials already reach.

The skill is pinned to the commit it came from, recorded in its `skill.toml`:

```toml
type = "skill"
schema = 1
scope = "context:acme"

[source]
url = "git@github.com:acme/skills.git"
path = "skills/acme-release"
ref = "v2"
commit = "f8154eb5b6c44d1dec2d9617e76e3490441fffe7"
digest = "6a9554c0..."
```

Nothing changes until you ask:

```powershell
igris skill update acme-release           # fetch again and list the files that differ
igris skill update acme-release --apply   # replace the skill and commit
```

The update keeps `skill.toml` (the scope stays yours) and the skill's name: a source that renames its skill is added again, as a new one. A skill you edited in the workspace since it was fetched is not replaced; move your change upstream, or pass `--force` to drop it.

## Scope, list, remove

```powershell
igris skill scope acme-release organization:acme   # all, context:ID, organization:ID, or project:ID
igris skill list                                    # name, scope, folder, description
igris skill list --json
igris skill remove acme-release
```

A scope works as it does for rules: `all` is everywhere, a context or organization covers its projects, a project only itself.

## Bring the skills you already have

Import a folder of skills the way you import anything else:

```powershell
igris space import C:/Users/me/my-skills --label skills
```

Each folder holding a valid `SKILL.md` becomes one item of the plan: copied whole, `SKILL.md` unchanged, with a scope guessed from a parent folder named like one of your contexts, organizations, or projects. Change any scope in the plan before you apply it. A skill folder holding a file that cannot enter a workspace is skipped, with the reasons. Importing again shows only skills that changed; a changed skill is replaced whole.

## Install into your harnesses

```powershell
igris skill sync            # preview
igris skill sync --apply    # install
```

`igris setup` runs the same step, and the daemon runs it again whenever your workspace changes, so a skill you add on one machine reaches the others' harnesses on its own.

- A skill scoped `all` goes to the user skills folder of each harness you set up: `~/.claude/skills/`, Codex's `skills/`, OpenCode's `skills/`, Hermes's `skills/igris/`, Antigravity's `config/skills/`.
- A narrower scope goes to the project skills folders of the checkouts it covers, and nowhere else: `.claude/skills/` (Claude Code, OpenCode) and `.agents/skills/` (Codex, OpenCode, Antigravity). Hermes reads no project folder, so it gets only `all` skills; sync says so.
- `skill.toml` stays in the workspace; the copy holds the skill's files only.

Each skill is also a `/` command. Claude Code, Hermes, Codex, and Antigravity offer installed skills that way themselves. OpenCode offers commands from its `commands/` folder, so for each skill scoped `all` Igris writes `commands/<name>.md` there, which loads the skill and passes it your arguments. Set `command = false` in the skill's `skill.toml` to leave it out, or `command = "other-name"` to rename it. A name OpenCode uses for a built-in command is skipped and reported, and a command file of the same name that Igris did not write is left alone. `igris setup --remove` takes out Igris's command files with its skills.

Igris replaces or removes a copy only while it still holds what Igris wrote:

- A copy you edited in place is kept and reported. Move the change into the workspace, or replace the copy with `igris skill sync --apply --force`.
- A folder Igris did not write, such as a skill you installed another way under the same name, is left alone and reported.
- A folder the repository tracks is left alone. If you commit a copy Igris added, it becomes yours: Igris never updates or removes it again.

### In your repositories

A copy in a checkout is a new folder Git sees. Igris says so after each install, and `igris doctor` and your agent's session context remind you until you decide:

- commit it, so everyone working on the project gets the skill;
- add it to `.gitignore`;
- or keep it out of Git on this machine only:

```powershell
igris skill sync --hide C:/code/app     # writes .git/info/exclude, never .gitignore
igris skill sync --unhide C:/code/app   # takes those lines out again
```

Hidden checkouts stay hidden for skills installed later. `igris setup --remove --apply` takes out every copy Igris still owns.

## On every machine

A skill travels with your workspace. A machine that joined with `igris space start --join` receives each skill's whole folder, scripts and references included, at its next sync. `igris space check` reports a skill whose name does not match its folder, a repeated name, a scope that names nothing, or a link inside the folder.
