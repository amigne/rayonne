#!/usr/bin/env bash
# Looks for security problems. CI runs the same checks: see AGENTS.md.
# Usage: .github/security-checks.sh [dependencies|code|secrets|scripts]...
# Without argument, runs them all. Needs Docker, cargo-audit and pnpm.
set -euo pipefail
cd "$(dirname "$0")/.."

# The image of a tool, in the version that this file gives.
image() { sed -n "s/^FROM \(.*\) AS $1$/\1/p" .github/images/Dockerfile; }
tool() { docker run --rm --volume "$PWD:/repo:ro" --workdir /repo "$@"; }

# Known advisories, of medium severity or above for JavaScript, and any for Rust.
dependencies() {
  (cd backend && cargo audit)
  (cd frontend && pnpm audit --audit-level moderate)
  licences
}

# Licences of what the server is made of. The build of the interface checks its own.
licences() {
  local target
  target=$(rustc --print host-tuple)
  (cd backend && cargo metadata --format-version 1 --locked --filter-platform "$target") |
    node frontend/notices.ts >/dev/null
}

# Dangerous code, and workflows that could be abused. The rules of ESLint complete
# them, above all for Svelte, which Semgrep does not read.
code() {
  tool "$(image semgrep)" semgrep scan --metrics off --error --severity WARNING --severity ERROR \
    --exclude node_modules --exclude target --exclude dist \
    --config p/default --config p/rust --config p/typescript --config p/security-audit .
  tool "$(image zizmor)" --offline --min-severity medium .github/workflows
}

# Secrets in any commit. Their values are not printed.
secrets() {
  # Mounted by itself: in a worktree, it is elsewhere.
  tool --volume "$(git rev-parse --path-format=absolute --git-common-dir):/history:ro" \
    "$(image gitleaks)" git --no-banner --redact --verbose /history
}

# A tag can lead to another image later: each one has its digest, the same everywhere.
images() {
  local found
  found=$(sed -nE 's/^(FROM (--platform=[^ ]+ )?| *image: |# syntax=)([^ ]+[:@][^ ]+).*/\3/p' \
    Dockerfile docker-compose.yml .github/images/Dockerfile .github/workflows/*.yml |
    grep -v '^ghcr.io/amigne/rayonne:' | sort -u)
  if grep -vE '^[^@]+:[^@]+@sha256:[0-9a-f]{64}$' <<<"$found"; then
    echo "these images have no digest" && return 1
  fi
  if sed 's/:[^:/]*@.*//' <<<"$found" | uniq -d | grep .; then
    echo "these images have more than one version" && return 1
  fi
}

# Mistakes in the scripts, the Dockerfile and the workflows.
scripts() {
  images
  tool "$(image shellcheck)" .github/*.sh
  tool "$(image hadolint)" hadolint --failure-threshold warning Dockerfile
  tool "$(image actionlint)"
}

if [ $# -eq 0 ]; then set -- dependencies code secrets scripts; fi
for check; do
  case $check in
    dependencies | code | secrets | scripts) echo "== $check" && "$check" ;;
    *) echo "unknown check: $check" && exit 2 ;;
  esac
done
