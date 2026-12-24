---
title: Kits
description: Scripts and CLIs packaged with their runtime, which follow you to every machine and run for whoever needs them.
---

# Kits

A kit is a script or a program with a manifest that says how to set it up and call it. Agents call kits through Igris. Each runs in its own environment, with only the variables it declares, a time limit, and bounded output.

## Before you start

- Igris installed and set up ([getting started](../getting-started.md#prerequisites)).
- For a kit with the `mise` runtime: [mise](https://mise.jdx.dev) 2026.10.2 or newer on `PATH`. Igris uses its own mise folders, never your mise configuration.
- For a kit with the `docker` runtime: Docker or Podman, with its service running.
- For a kit with the `none` runtime: the programs its functions run, on `PATH` outside your projects.

A kit is a script and everything it needs, described by its author in a `kit.toml`: shell, PowerShell, Python, Rust, TypeScript, or any program, with its runtime (`mise` tools, a pinned or built Docker image that runs with no network and a read-only view of your folder, or what the machine has), its functions and their parameters, and what it uses. Kits live in the workspace (`kits/<name>/`) and follow you to every machine; a project's own kits live in its `.igris/kits/` and are offered only inside that project.

```powershell
igris kit new pdf-extract            # a starter kit with a Python script, using mise
igris kit list                       # the workspace's kits, and the project's here
igris kit show pdf-extract           # its functions, problems, and digest
```

Calling a kit runs its function in its own environment, set up once per version from its manifest, with only the variables it declares, its output bounded, and its processes ended at its time limit:

```sh
igris kit call pdf-extract run --args '{"text": "hi"}'
igris kit accept deploy              # a project kit runs once you accept its version
igris kit clean                      # remove kit environments; the next call rebuilds them
```

Agents list and call kits with the MCP tools `igris_kit_list` and `igris_kit_call`. The manifest format and the call rules are in [kit manifests](../reference/formats/kits.md). Publish a kit you wrote to take it to your other machines: `igris kit publish NAME` records its digest and pushes it; other machines list it at once and fetch it when it is first called; `igris kit revoke NAME [--version V]` withdraws a version everywhere. A version never published runs only on the machine where it was written. Kits also come from other people: an organization's share offers kits to its contributors, and `igris kit add URL NAME` adds a kit someone published in their workspace, pinned to its version; both run only once you accept that version. A kit can call other kits it declares (a kit from someone else, only kits from that same source) and the Igris features it lists in `uses.igris`, such as starting a task on this node or a peer: CI or issue handling becomes a kit, not an Igris feature: [the integrations guide](integrations.md) is the guide agents follow to set one up (a kit, a schedule entry with the machine's own tools, event content kept as data, never a merge), and the context package points them to it.
