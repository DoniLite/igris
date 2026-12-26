---
type: added
---

`igris ssh ID [-- COMMAND]` runs the system's `ssh` to a server of the workspace with its pinned host key and the key Igris keeps, given through a private `ssh-agent` on Unix and a file removed after the run on Windows. A context policy's `[ssh]` section asks or denies it per server.
