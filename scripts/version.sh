#!/usr/bin/env bash
# Bump a release version and commit it on a release branch, retaining worktree changes.
#
#   scripts/version.sh desktop 0.4.3
#   scripts/version.sh engine  0.4.3
set -euo pipefail

APP="${1:-}"
VERSION="${2:-}"
[[ -n "$APP" && -n "$VERSION" ]] || { echo "usage: scripts/version.sh desktop|engine VERSION" >&2; exit 2; }
[[ "$APP" == desktop || "$APP" == engine ]] || { echo "unknown app: $APP" >&2; exit 2; }
[[ "$VERSION" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]] || { echo "version must be a stable version such as 0.4.3" >&2; exit 2; }

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

case "$APP" in
  desktop) TAG="desktop-v${VERSION}"; BRANCH="release/${TAG}"; NAME="Dial Desktop" ;;
  engine)  TAG="v${VERSION}"; BRANCH="release/engine-${VERSION}"; NAME="Dial Engine" ;;
esac

# Check everything that can refuse the release before any file changes, so a refusal leaves the
# checkout as it was and the command can simply be run again.
git symbolic-ref -q HEAD >/dev/null || { echo "detached HEAD; check out a branch first" >&2; exit 1; }
if git rev-parse -q --verify "refs/heads/$BRANCH" >/dev/null; then
  echo "branch $BRANCH already exists; review it before reusing it" >&2
  exit 1
fi

# Bump the version in every area this app's release flow touches. The script validates its inputs
# before it writes, so a refusal here also leaves the files untouched.
python3 "$ROOT/scripts/version_bump.py" "$APP" "$VERSION"

# Create the release branch from the current branch, carrying the worktree changes along.
git checkout -b "$BRANCH"

# Retain the worktree changes (staged and unstaged) and the version bump in one commit.
git add -A
git commit -m "Prepare ${NAME} v${VERSION}"

echo "Prepared ${NAME} v${VERSION} on branch ${BRANCH}."
echo "Next: review the commit, then push the branch and tag ${TAG} to release."
