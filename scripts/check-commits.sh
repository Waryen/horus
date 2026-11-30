#!/usr/bin/env bash
# Flags commit messages that are not conventional commits (the release changelog is built from them).
# Usage: scripts/check-commits.sh <range>
set -euo pipefail

range=$1
# A new branch or force push gives no usable base: check what is not on main.
git rev-parse -q --verify "${range%%..*}^{commit}" >/dev/null || range=origin/main..HEAD

subjects=$(git log --no-merges --format='%h %s' "$range")
bad=$(grep -vE '^[0-9a-f]+ (feat|fix|docs|style|refactor|perf|test|build|ci|chore|revert)(\([^)]+\))?!?: .+' <<<"$subjects" || true)
if [[ -n $bad ]]; then
  printf 'Not conventional commits:\n%s\n' "$bad" >&2
  exit 1
fi
