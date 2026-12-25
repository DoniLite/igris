---
type: added
---

Nodes now tell each other their version on every request. Two nodes more than one minor version apart refuse to work together and say which one to update and to which version, and `igris fleet` marks peers on another version.
