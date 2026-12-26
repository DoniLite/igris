---
type: added
---

SSH keys are a secret kind: `igris secret set ID --kind ssh-key` keeps one (or makes one with `--generate`) and shows only its public half and fingerprint. The workspace declares servers in `servers/<id>.toml`, and `igris server pin ID` pins a server's host key once a person has checked its fingerprint.
