---
type: fixed
---

`igris setup --headless` over SSH on Linux names the node after the machine (from `/etc/hostname`) instead of `this-machine`, and takes `--id NODE` to choose another name. The daemon's systemd unit or LaunchAgent now gets a `PATH` with `~/.local/bin` and the other user tool folders, so it finds harnesses their installers put there.
