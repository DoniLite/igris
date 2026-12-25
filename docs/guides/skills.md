---
title: Skills
description: Keep the skills your agents use once, in your workspace, each with the scope it belongs to.
---

# Skills

A skill teaches an agent one way of working: when to use it, what to do, and the scripts or references it needs. Claude Code, Codex, OpenCode, Hermes, and Antigravity all read skills in the same open format, a folder holding a `SKILL.md`. Igris keeps your skills in your workspace, once, so every machine you use has them, and gives each one a scope, like your rules.

Installing workspace skills into each harness, per scope, comes in the next release. For now Igris keeps, checks, and syncs them.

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

## On every machine

A skill travels with your workspace. A machine that joined with `igris space start --join` receives each skill's whole folder, scripts and references included, at its next sync. `igris space check` reports a skill whose name does not match its folder, a repeated name, a scope that names nothing, or a link inside the folder.
