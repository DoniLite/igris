---
type: fixed
---

On macOS, `igris ssh` no longer fails with "ssh-agent did not start" when the path of its state folder is long: the private agent's socket now lives in a short folder under `/tmp`, readable only by you and removed after the run.
