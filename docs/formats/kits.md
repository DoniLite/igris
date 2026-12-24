# Kits

A kit is a folder holding a script or program and a manifest, `kit.toml`, that says everything needed to set it up and call it (spec 0009).

## Where kits live

- `kits/<name>/` in the Igris workspace: the owner's kits, on every machine of the workspace.
- `.igris/kits/<name>/` in a project repository: the project's kits, offered only when working inside that project (a registered project containing the current folder).

Igris reads kits from those two folders only, never from another folder of a checkout or from the current folder, and never through symbolic links: a linked kit folder, `.igris` folder, or `kit.toml` is ignored or reported.

## The manifest

```toml
type = "kit"
schema = 1
name = "pdf-extract"            # plain name, equal to the kit's folder name
version = "0.2.0"               # MAJOR.MINOR.PATCH
description = "Extract text and tables from PDF files."
organizations = ["*"]           # "*" or plain organization ids

[runtime]
kind = "mise"                   # mise | docker | none
tools = { python = "3.12", uv = "0.5" }  # mise only
setup = [["uv", "sync", "--frozen"]]    # mise only: argv lists run once per version
# docker only, exactly one of:
# image = "python@sha256:<64 hex>"      # pinned by digest
# build = "Dockerfile"                  # a relative path inside the kit

[[functions]]
name = "extract"                # plain, unique in the kit
description = "Text of a PDF file, page by page."
run = ["uv", "run", "extract.py"]   # argv, run without a shell
input = "json"                  # json (parameters on standard input) or args
parameters = { type = "object", required = ["path"], properties = { path = { type = "string" } } }
time_limit = 300                # seconds, 1 to 86400, default 300

[uses]
kits = ["ocr"]                  # kits it may call
igris = ["context"]             # Igris features it may call
env = ["OCR_LANG"]              # variables passed through; reserved names (PATH, HOME, IGRIS_*, LD_*, ...) are refused
```

Unknown fields are refused, and every problem of a manifest is reported at once. `igris space check` reports an invalid `kit.toml` as a problem of that file; `igris kit list` lists an invalid kit with its problems rather than hiding it.

## The digest

`igris kit show NAME` prints the kit's digest, `sha256:<hex>`. The files of the kit folder are taken in order of their relative path (with `/`); for each one the hash receives the path's length in bytes (unsigned 64-bit, big-endian), the path, the content's length in the same encoding, and the content. `.git` folders are left out; a symbolic link anywhere in the kit makes the digest fail. The digest covers bytes as they are on disk: a checkout that converts line endings changes it, which publishing (K3) takes into account.

## Commands

- `igris kit new NAME [--runtime mise|none|docker] [--dir DIR]`: a starter kit in the workspace, with a script that reads its parameters as JSON.
- `igris kit list [--json] [--dir DIR]`: the workspace's kits, then the current project's.
- `igris kit show NAME [--json] [--dir DIR]`: one kit, the workspace's before the project's, with its manifest, problems, and digest.
