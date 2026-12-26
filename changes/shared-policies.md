---
type: added
---

Policies an organization share includes are now applied by the contributor's pre-tool hook in the checkouts of its projects, the strictest decision winning, with a message naming the share (`denied by acme / engineering share`). The hook reads the copy kept on the machine at session start, so the policies keep applying while the node is away, and the package warns when none could ever be loaded.
