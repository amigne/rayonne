#!/usr/bin/env bash
# Tests choose-checks.sh in a repository made for it, with answers of GitHub made up.
set -euo pipefail
script=$(realpath "$(dirname "$0")/choose-checks.sh")
folder=$(mktemp -d)
trap 'rm -rf "$folder"' EXIT
cd "$folder"

mkdir bin
# Answers with the file `answer`, or fails without it.
printf '#!/bin/sh\ncat "%s/answer" 2>/dev/null\n' "$folder" >bin/gh
chmod +x bin/gh
export PATH="$folder/bin:$PATH" REPOSITORY=someone/something
unset GITHUB_OUTPUT
git init -q -b dev-1.2.0 work && cd work
git config user.name Test && git config user.email test@example.org
git config commit.gpgsign false

save() { git add -A && git commit -q -m "$1" && git rev-parse HEAD; }
change() { mkdir -p "$(dirname "$1")" && echo "$RANDOM $RANDOM" >>"$1"; }
echo 1.2.0-dev >VERSION
first=$(save first)
git update-ref refs/remotes/origin/dev-1.2.0 "$first"

failed=0
# expect WHAT "the checks that run", with the event in the environment
expect() {
  local found
  found=$("$script" | sed -n 's/=true$//p' | paste -sd' ')
  if [ "$found" != "$2" ]; then
    echo "$1: '$found' instead of '$2'" && failed=1
  fi
}
work_on() {
  git checkout -q -B issue/1-work "$first"
  for file; do change "$file"; done
  save work >/dev/null
}
push() { EVENT=push REF=issue/1-work BASE='' BEFORE='' expect "$@"; }

all='full server interface browser image'
code='server interface browser image'
work_on backend/src/main.rs && push 'the server' "$code"
work_on frontend/index.html && push 'the page that the server reads' "$code"
work_on frontend/src/App.svelte && push 'the interface' 'interface browser image'
work_on frontend/tests/a.test.ts && push 'tests of the interface' 'interface'
work_on frontend/e2e/a.spec.ts && push 'browser tests' 'interface browser'
work_on docs/search.md CHANGELOG.md && push 'documentation' 'interface'
work_on docs/api-v1.json && push 'the contract of the API' 'server interface'
work_on docs/search.md backend/src/main.rs && push 'two parts' "$code"
for file in .github/workflows/ci.yml Dockerfile docker-compose.yml VERSION unknown \
  backend/Cargo.lock frontend/pnpm-lock.yaml frontend/package.json; do
  work_on "$file" && push "$file" "$all"
done
# Files that were moved concern the place that they left too.
work_on backend/src/a.rs docs/b.md && git mv backend/src/a.rs docs/a.rs && save moved >/dev/null
git update-ref refs/remotes/origin/dev-1.2.0 HEAD^
push 'a file that was moved' "$code"
git update-ref refs/remotes/origin/dev-1.2.0 "$first"
work_on docs/a.md && echo 9.9.9-dev >VERSION && save version >/dev/null
push 'a version without a branch' "$all"

# A pull request, and its merge: the same files as the branch.
work_on backend/src/main.rs
git checkout -q -B merged "$first" && git merge -q --no-ff -m merge issue/1-work
request() { EVENT=pull_request REF=1/merge BASE=$1 BEFORE='' expect "$2" "$3"; }
merged() { EVENT=push REF=$1 BASE='' BEFORE=$first expect "$2" "$3"; }
answer() {
  jq -n '{check_runs: [$ARGS.positional[] | split("=") | {name: .[0], conclusion: .[1],
    completed_at: .[2]}]}' --args "$@" >"$folder/answer"
}
request dev-1.2.0 'a pull request without an answer' "$code"
answer 'Backend (Rust)=success=1' 'Frontend (Svelte)=success=1' 'End-to-end (browser)=success=1'
request dev-1.2.0 'a pull request whose checks passed' 'image'
merged dev-1.2.0 'a merge whose checks passed' 'image'
request dev 'a pull request to dev' "$all"
request master 'a pull request to master' "$all"
merged dev 'a merge into dev' "$all"
merged master 'a merge into master' "$all"
EVENT=push REF=v1.2.0 BASE='' BEFORE='' expect 'a tag' "$all"
EVENT=push REF=dev-1.2.0 BASE='' BEFORE=0000000000000000 expect 'a new branch' "$all"
answer 'Backend (Rust)=success=1' 'Backend (Rust)=failure=2' 'Frontend (Svelte)=failure=1' \
  'Frontend (Svelte)=success=2' 'End-to-end (browser)=skipped=1'
request dev-1.2.0 'the last result counts' 'server browser image'
answer 'Backend (Rust)=cancelled=1' 'Frontend (Svelte)=null=1'
request dev-1.2.0 'checks that did not end' "$code"

# The branch of the version went on: the files are not the same.
answer 'Backend (Rust)=success=1' 'Frontend (Svelte)=success=1' 'End-to-end (browser)=success=1'
git checkout -q -B ahead "$first" && change docs/b.md && save ahead >/dev/null
git merge -q --no-ff -m merge issue/1-work
request dev-1.2.0 'a branch that is not up to date' "$code"

if [ $failed -eq 0 ]; then echo "The choice of the checks is right"; fi
exit $failed
