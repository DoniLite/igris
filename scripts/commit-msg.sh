#!/bin/sh
# Checks that a commit message follows Conventional Commits:
#   type(scope)!: summary
# Merge, revert, fixup, and squash messages made by Git pass unchanged.
set -eu

file="${1:?usage: commit-msg.sh <message file>}"
subject=$(grep -v '^#' "$file" | sed -n '1p')

case "$subject" in
  "Merge "* | "Revert \""* | "fixup! "* | "squash! "* | "amend! "*) exit 0 ;;
esac

types='feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert'
if printf '%s\n' "$subject" | grep -Eq "^($types)(\([a-z0-9][a-z0-9._/-]*\))?!?: [^ ].{0,99}$"; then
  exit 0
fi

cat >&2 <<MSG
commit-msg: the subject does not follow Conventional Commits:
  $subject
Expected: <type>(<scope>)?!?: <summary>, at most 100 characters after the colon,
with <type> one of: $(printf '%s' "$types" | tr '|' ' ')
Example: feat(daemon): queue messages for tasks
MSG
exit 1
