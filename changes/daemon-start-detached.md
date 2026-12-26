---
type: fixed
---

On Windows, `igris daemon start` returns at once when its output is read through a pipe, as an agent or a script does; before, the caller waited as long as the daemon ran.
