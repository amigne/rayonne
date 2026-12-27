#!/usr/bin/env bash
# Looks for security problems. CI runs the same checks: see AGENTS.md.
# Usage: .github/security-checks.sh [dependencies|code|secrets|scripts]...
# Without argument, runs them all. Needs Docker, cargo-audit and pnpm.
set -euo pipefail
cd "$(dirname "$0")/.."

# Each tool reads the sources, in a version that only changes here.
actionlint=rhysd/actionlint:1.7.12@sha256:b1934ee5f1c509618f2508e6eb47ee0d3520686341fec936f3b79331f9315667
gitleaks=ghcr.io/gitleaks/gitleaks:v8.30.1@sha256:c00b6bd0aeb3071cbcb79009cb16a60dd9e0a7c60e2be9ab65d25e6bc8abbb7f
hadolint=hadolint/hadolint:v2.17.0@sha256:fcfb13bca1f605f3eb57d6afe57feb3451d1d4cbdfee1d3bdeeb3e7275b0f569
semgrep=semgrep/semgrep:1.189.0@sha256:2408c330d17e5454690bb878ecbe48161ca20dca131c763128f0dc4b01e27d40
shellcheck=koalaman/shellcheck:v0.12.0@sha256:c9a9cafadb136460fb5a362f6d111427486be1762adb3493d80a56a53c1cc00f
zizmor=ghcr.io/zizmorcore/zizmor:1.33.1@sha256:ecd3ffe6158de1322e05a044ed43749bee12b1dccb7e1a7859bc6ac4b2a1c516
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
  target=$(rustc -vV | sed -n 's/^host: //p')
  (cd backend && cargo metadata --format-version 1 --locked --filter-platform "$target") |
    node frontend/notices.ts >/dev/null
}

# Dangerous code, and workflows that could be abused. The rules of ESLint complete
# them, above all for Svelte, which Semgrep does not read.
code() {
  tool "$semgrep" semgrep scan --metrics off --error --severity WARNING --severity ERROR \
    --exclude node_modules --exclude target --exclude dist \
    --config p/default --config p/rust --config p/typescript --config p/security-audit .
  tool "$zizmor" --offline --min-severity medium .github/workflows
}

# Secrets in any commit. Their values are not printed.
secrets() {
  # Mounted by itself: in a worktree, it is elsewhere.
  tool --volume "$(git rev-parse --path-format=absolute --git-common-dir):/history:ro" \
    "$gitleaks" git --no-banner --redact --verbose /history
}

# Mistakes in the scripts, the Dockerfile and the workflows.
scripts() {
  tool "$shellcheck" .github/*.sh
  tool "$hadolint" hadolint --failure-threshold warning Dockerfile
  tool "$actionlint"
}

if [ $# -eq 0 ]; then set -- dependencies code secrets scripts; fi
for check; do
  case $check in
    dependencies | code | secrets | scripts) echo "== $check" && "$check" ;;
    *) echo "unknown check: $check" && exit 2 ;;
  esac
done
