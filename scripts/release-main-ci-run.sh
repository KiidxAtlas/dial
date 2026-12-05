#!/usr/bin/env bash
# Print the exact-commit main push CI run ID, but only if full checks actually ran.
set -euo pipefail

commit="${1:?usage: $0 <commit> <runs.json>}"
runs="${2:?usage: $0 <commit> <runs.json>}"
policy="$(dirname "$0")/release-policy.py"
run="$(python3 "$policy" ci-run "$commit" "$runs" 2>/dev/null)" || exit 1
args=()
if [[ -n "${GITHUB_REPOSITORY:-}" ]]; then
  args+=(-R "$GITHUB_REPOSITORY")
fi
full="$(gh run view "$run" ${args[@]+"${args[@]}"} --json jobs --jq \
  'any(.jobs[]; .name == "Logic & contracts" and .conclusion == "success")')" || exit 1
[[ "$full" == true ]] || exit 1
printf '%s\n' "$run"
