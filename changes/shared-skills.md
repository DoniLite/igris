---
type: added
---

An organization share can include skills (`skills/<name>` in `include`), installed in the harness project skill folders of the contributors' checkouts of the covered projects and never in a user folder. `igris skill sync`, `igris setup`, and the background reconcile keep them up to date and remove them when the share no longer covers the project. A shared skill named like one of the person's own is installed as `<organization>-<name>`.
