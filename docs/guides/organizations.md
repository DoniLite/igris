---
title: Organizations
description: Serve an organization's rules, documents, and kits to the people working on its projects.
---

# Organizations

An organization runs an Igris node that shares parts of its workspace with its contributors. Contributors join with an invitation, and what they receive is labeled with where it came from.

## Before you start

- On the organization's node: Igris with a node identity and a listener reachable by contributors, and the organization's workspace attached.
- On a contributor's machine: Igris with a node identity (`igris node init`, no listener needed) and a network path to the organization's node.

An organization runs an Igris node that serves parts of its workspace to the people working on its projects. On the organization's node, with its workspace attached and a listener:

```powershell
igris org init --id acme                       # serve acme and accept join requests
igris org invite --project billing --uses 1    # prints an invitation code to give out of band
igris org requests                             # join requests without an invitation
igris org approve laptop --share engineering   # or: igris org refuse laptop
igris org revoke laptop                        # at once
```

A share, `shares/<id>.toml` in the organization workspace, names the projects it serves, the workspace files it includes, and whether contributors may cache it. On a contributor's machine (`igris node init`, no listener needed):

```powershell
igris org join igris-invite:...    # pins and accepts the node, joins with the invitation
igris org request                  # from a checkout whose .igris/ names the node: asks an admin
igris org shares                   # what the node serves this checkout now
```

The context package of a checkout whose `.igris/project.toml` names the node then carries the shares granted for its project, labeled with the organization and the share, after the project's own instructions. Shares that allow caching are kept beside the registry, never in a workspace, and used when the node does not answer; a revoked share is dropped at the next request. A share can also offer kits (`kits/<name>` in `include`): contributors list them, accept each version once in a terminal, and run them like their own; a revoked version is refused at the next call. Skills a share includes (`skills/<name>`) are installed in the contributors' checkouts of its projects, in each harness's project skill folder, and taken out when the share no longer covers them; a contributor's own skill keeps its name, the shared one becoming `<organization>-<name>`. MCP servers a share includes (`mcp/<id>.toml`) reach a checkout once its contributor accepts that version with `igris org accept-mcp ID`; they run with the contributor's own secrets scoped to the organization. Model profiles a share includes (`models/<id>.toml`) can be named for tasks in its projects; a contributor's own profile of the same id comes first. Policies a share includes (`policies/<id>.toml`) are applied by the contributor's pre-tool hook in those checkouts, as strictly as the project's own: a decision they make names the share, and they keep applying from this machine's copy while the node is away. A node that does not serve an organization still refuses unknown nodes at the handshake; one that does lets them reach the join endpoint and nothing else.
