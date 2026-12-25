#!/usr/bin/env bash
set -euo pipefail

if [[ $# -lt 2 || $# -gt 3 ]]; then
  echo "usage: upgrade-test.sh OLD_IGRIS NEW_IGRIS [OLD_VERSION]" >&2
  exit 2
fi

old_igris=$(cd "$(dirname "$1")" && pwd)/$(basename "$1")
new_igris=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
old_version=${3:-0.1.0}
scratch=$(mktemp -d "${TMPDIR:-/tmp}/igris-upgrade.XXXXXX")
cleanup() {
  stop_daemon "$old_igris" "$scratch/old/config/igris/registry.toml"
  stop_daemon "$new_igris" "$scratch/new/config/igris/registry.toml"
  rm -rf "$scratch"
}
stop_daemon() {
  local executable=$1 registry=$2 runtime pid
  timeout 8 "$executable" daemon stop --path "$registry" >/dev/null 2>&1 || true
  runtime="$(dirname "$registry")/daemon/daemon.json"
  if [[ -f "$runtime" ]]; then
    pid=$(sed -n 's/^[[:space:]]*"pid"[[:space:]]*:[[:space:]]*\([0-9][0-9]*\).*/\1/p' "$runtime")
    if [[ "$pid" =~ ^[0-9]+$ ]]; then
      kill "$pid" >/dev/null 2>&1 || true
    fi
  fi
}
trap cleanup EXIT

mkdir -p "$scratch/old/home" "$scratch/new/home" \
  "$scratch/old/config" "$scratch/new/config" \
  "$scratch/old/local" "$scratch/new/local" "$scratch/tmp"
if command -v cygpath >/dev/null 2>&1; then
  export HOME="$(cygpath -w "$scratch/old/home")"
  export USERPROFILE="$(cygpath -w "$scratch/old/home")"
  export APPDATA="$(cygpath -w "$scratch/old/config")"
  export LOCALAPPDATA="$(cygpath -w "$scratch/old/local")"
  export XDG_CONFIG_HOME="$(cygpath -w "$scratch/old/config")"
  export XDG_DATA_HOME="$(cygpath -w "$scratch/old/local/share")"
  export XDG_STATE_HOME="$(cygpath -w "$scratch/old/local/state")"
  export TMPDIR="$(cygpath -w "$scratch/tmp")"
  export TEMP="$(cygpath -w "$scratch/tmp")"
  export TMP="$(cygpath -w "$scratch/tmp")"
else
  export HOME="$scratch/old/home"
  export USERPROFILE="$scratch/old/home"
  export APPDATA="$scratch/old/config"
  export LOCALAPPDATA="$scratch/old/local"
  export XDG_CONFIG_HOME="$scratch/old/config"
  export XDG_DATA_HOME="$scratch/old/local/share"
  export XDG_STATE_HOME="$scratch/old/local/state"
  export TMPDIR="$scratch/tmp"
  export TEMP="$scratch/tmp"
  export TMP="$scratch/tmp"
fi
cd "$scratch"

old_registry="$scratch/old/config/igris/registry.toml"
new_registry="$scratch/new/config/igris/registry.toml"
old_workspace="$scratch/old/workspace"
old_project="$scratch/old/project"

"$old_igris" registry init --apply --path "$old_registry"
"$old_igris" space init --owner upgrade-test --dir "$old_workspace" --path "$old_registry"
"$old_igris" kit new upgrade-check --runtime none --path "$old_registry"
mkdir -p "$old_workspace/secrets"
cat > "$old_workspace/secrets/upgrade-token.toml" <<'EOF'
type = "secret"
schema = 1
id = "upgrade-token"
env = "UPGRADE_TOKEN"
scope = "all"
description = "Declared for the upgrade test; no value is stored."
EOF
"$old_igris" project init "$old_project" --id upgrade-project --organization upgrade-test --path "$old_registry"
"$old_igris" node init --id old-node --listen 127.0.0.1:17843 --path "$old_registry"

"$new_igris" registry init --apply --path "$new_registry"
"$new_igris" node init --id new-node --listen 127.0.0.1:17844 --path "$new_registry"

# Both daemons use only paths below scratch. No setup command or autostart is used.
"$old_igris" daemon start --path "$old_registry" --state "$scratch/old/state" --policies "$scratch/old/policies"
"$new_igris" daemon start --path "$new_registry" --state "$scratch/new/state" --policies "$scratch/new/policies"

old_code=$("$old_igris" node pair --path "$old_registry" | sed -n 's/^[[:space:]]*igris-pair:/igris-pair:/p' | head -n 1)
new_code=$("$new_igris" node pair --path "$new_registry" | sed -n 's/^[[:space:]]*igris-pair:/igris-pair:/p' | head -n 1)
[[ -n "$old_code" && -n "$new_code" ]] || { echo "pairing code was not printed" >&2; exit 1; }
"$old_igris" node pair "$new_code" --path "$old_registry" --address 127.0.0.1:17844
"$new_igris" node pair "$old_code" --path "$new_registry" --address 127.0.0.1:17843

# Run the new build against the old machine data and verify user files survived.
"$new_igris" registry validate --path "$old_registry"
"$new_igris" doctor --path "$new_registry" --state "$scratch/new/state" --policies "$scratch/new/policies"
"$new_igris" space check --path "$old_registry" --dir "$old_workspace"
"$new_igris" project check "$old_project" --path "$old_registry"
"$new_igris" kit show upgrade-check --path "$old_registry"
test -f "$old_workspace/secrets/upgrade-token.toml"
grep -q 'id = "upgrade-token"' "$old_workspace/secrets/upgrade-token.toml"

fleet=$("$new_igris" fleet --json --path "$new_registry")
printf '%s\n' "$fleet"
printf '%s' "$fleet" | grep -Eq '"id"[[:space:]]*:[[:space:]]*"old-node"'
printf '%s' "$fleet" | grep -Fq "\"version\": \"$old_version\""

echo "upgrade scenario passed; scratch data was isolated and removed"
