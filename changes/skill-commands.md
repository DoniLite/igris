---
type: added
---

Your workspace skills are now `/` commands in OpenCode too: Igris writes a command file per skill in OpenCode's `commands/` folder, which loads the skill. `command = false` in a skill's `skill.toml` leaves it out, and `command = "name"` renames it. Built-in OpenCode commands and command files you wrote are never replaced.
