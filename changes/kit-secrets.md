---
type: added
---

A kit lists the Igris secrets it needs in `uses.secrets`. Each call receives them under their variables where their scope covers the caller's project, context folder, or task, and the kit's output and `calls.log` show `[secret <id>]` instead of the values. `igris kit accept` shows the secrets a kit wants; a kit shared by an organization receives only that organization's secrets.
