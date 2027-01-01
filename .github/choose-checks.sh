#!/usr/bin/env bash
# Chooses what CI runs, and writes it as outputs of a job: `full`, `server`, `interface`,
# `browser` and `image`, each `true` or `false`. AGENTS.md describes the rules.
#
# Work on a version only runs what its changed files concern, and not what already passed
# on the same files. Everything runs for `dev`, `master`, tags, and in case of doubt.
#
# Environment: EVENT, the event of GitHub; REF, the name of the branch or of the tag; BASE, the
# branch that a pull request is for; BEFORE, the commit that a push replaces; REPOSITORY, and
# GH_TOKEN for `gh`. The whole history is needed.
set -euo pipefail

full=false server=false interface=false browser=false image=false
everything() { full=true server=true interface=true browser=true image=true; }

# The checks that a file concerns. Tests read files of other parts: search for
# `include_str!` in `backend/src`, and for `readFileSync` in `frontend/tests`.
concern() {
  case $1 in
    backend/Cargo.toml | backend/Cargo.lock | frontend/package.json | frontend/pnpm-*) everything ;;
    frontend/index.html | backend/*) server=true interface=true browser=true image=true ;;
    frontend/tests/*) interface=true ;;
    frontend/e2e/*) interface=true browser=true ;;
    frontend/*) interface=true browser=true image=true ;;
    docs/api.md | docs/api-v1.json | docs/source-modules/*) server=true interface=true ;;
    docs/* | README.md | AGENTS.md | CHANGELOG.md) interface=true ;;
    *) everything ;;
  esac
}

# The commit that the work starts from. Nothing when everything has to run.
start() {
  local version
  case $EVENT:$REF in
    pull_request:*)
      if [[ $BASE == dev-* ]]; then git rev-parse HEAD^1; fi ;;
    push:issue/*)
      version=$(sed 's/-.*//' VERSION)
      git merge-base HEAD "refs/remotes/origin/dev-$version" 2>/dev/null || true ;;
    push:dev-*)
      git rev-parse --quiet --verify "$BEFORE^{commit}" 2>/dev/null || true ;;
  esac
}

# Whether this check already passed on a commit, the last time that it ended.
passed() {
  local last
  last=$(jq -r --arg name "$2" '[.check_runs[]
    | select(.name == $name and (.conclusion == "success" or .conclusion == "failure"))]
    | sort_by(.completed_at) | last | .conclusion' <<<"$1")
  [ "$last" = success ]
}

# Leaves out what passed on the branch that was merged, if the merge gives the same files.
leave_out_what_passed() {
  local work runs
  work=$(git rev-parse --quiet --verify 'HEAD^2^{commit}') || return 0
  [ "$(git rev-parse "$work^{tree}")" = "$(git rev-parse 'HEAD^{tree}')" ] || return 0
  # Without an answer, the checks run again.
  runs=$(gh api "repos/$REPOSITORY/commits/$work/check-runs?per_page=100") || return 0
  echo "The same files were checked in $work"
  if passed "$runs" 'Backend (Rust)'; then server=false; fi
  if passed "$runs" 'Frontend (Svelte)'; then interface=false; fi
  if passed "$runs" 'End-to-end (browser)'; then browser=false; fi
}

from=$(start)
if [ -z "$from" ]; then
  everything
else
  files=$(git diff --name-only --no-renames "$from" HEAD)
  while IFS= read -r file; do
    if [ -n "$file" ]; then concern "$file"; fi
  done <<<"$files"
  leave_out_what_passed
fi

cat <<END | tee -a "${GITHUB_OUTPUT:-/dev/null}"
full=$full
server=$server
interface=$interface
browser=$browser
image=$image
END
