---
type: added
---

The daemon now commits and pushes your workspace changes by itself a few seconds after you make them, and takes your other machines' changes every two minutes, so `igris space sync` is no longer needed after each edit. Invalid files stay out until fixed, a conflict stops and waits for `igris space sync`, each reaction is written to the daemon's `activity.log`, and `auto_sync = false` under `[workspace]` turns it off.
