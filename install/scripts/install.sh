#!/bin/sh
# Installs the latest Igris release for the current user on Linux or macOS.
#
#   curl -fsSL https://github.com/DoniLite/igris/releases/latest/download/install.sh | sh
#
# Environment overrides:
#   IGRIS_INSTALL_DIR      install directory (default: $HOME/.local/bin)
#   IGRIS_RELEASE_SOURCE   release download prefix (default: the latest GitHub release)
#   IGRIS_TARGET           release target, when detection is not wanted

set -eu

default_source="https://github.com/DoniLite/igris/releases/latest/download"
source="${IGRIS_RELEASE_SOURCE:-$default_source}"
source="${source%/}"
install_dir="${IGRIS_INSTALL_DIR:-$HOME/.local/bin}"

fail() { echo "igris install: $*" >&2; exit 1; }

if [ -n "${IGRIS_TARGET:-}" ]; then
    target="$IGRIS_TARGET"
else
    case "$(uname -s)-$(uname -m)" in
        Linux-x86_64 | Linux-amd64) target="x86_64-unknown-linux-musl" ;;
        Linux-aarch64 | Linux-arm64) target="aarch64-unknown-linux-musl" ;;
        Darwin-arm64) target="aarch64-apple-darwin" ;;
        Darwin-x86_64) target="x86_64-apple-darwin" ;;
        *) fail "releases do not cover $(uname -s) $(uname -m)" ;;
    esac
fi
asset="igris-$target"

if command -v curl >/dev/null 2>&1; then
    fetch() { curl -fsSL "$1" -o "$2"; }
elif command -v wget >/dev/null 2>&1; then
    fetch() { wget -q "$1" -O "$2"; }
else
    fail "curl or wget is required"
fi
if command -v sha256sum >/dev/null 2>&1; then
    digest() { sha256sum "$1" | cut -d ' ' -f 1; }
elif command -v shasum >/dev/null 2>&1; then
    digest() { shasum -a 256 "$1" | cut -d ' ' -f 1; }
else
    fail "sha256sum or shasum is required"
fi

work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT INT TERM

for name in SHA256SUMS VERSION "$asset"; do
    fetch "$source/$name" "$work/$name" || fail "cannot download $source/$name"
done
for name in VERSION "$asset"; do
    expected="$(awk -v name="$name" '{ file = $2; sub(/^\*/, "", file); if (file == name) print tolower($1) }' "$work/SHA256SUMS")"
    [ -n "$expected" ] || fail "SHA256SUMS does not list $name"
    [ "$(digest "$work/$name")" = "$expected" ] || fail "$name does not match its checksum in SHA256SUMS; refusing it"
done
version="$(head -n 1 "$work/VERSION")"
echo "Checksums of Igris $version verified."

if [ "$source" = "$default_source" ]; then
    if command -v gh >/dev/null 2>&1 && ! gh auth status >/dev/null 2>&1; then
        echo "Note: build provenance not checked (gh is not signed in; run 'gh auth login' to check it)."
    elif command -v gh >/dev/null 2>&1; then
        gh attestation verify "$work/$asset" --repo DoniLite/igris >/dev/null \
            || fail "gh could not verify the build provenance of $asset; refusing it"
        echo "Build provenance verified with gh."
    else
        echo "Note: build provenance not checked (install the GitHub CLI 'gh' to check it)."
    fi
fi

mkdir -p "$install_dir"
chmod 755 "$work/$asset"
mv -f "$work/$asset" "$install_dir/igris"
echo "Installed Igris $version at $install_dir/igris"

case ":$PATH:" in
    *":$install_dir:"*) ;;
    *) echo "Add $install_dir to your PATH to run igris." ;;
esac
echo "Next: igris setup (preview), igris setup --apply, then igris space start."
