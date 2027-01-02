#!/usr/bin/env bash
# Runs a share of the tests of the server, as CI does on several machines.
# Usage: .github/test-server.sh 1/3, for the first of three shares
set -euo pipefail
cd "$(dirname "$0")/../backend"

share=${1%/*} shares=${1#*/}
all=$(cargo test --locked -- --list --format terse | sed -n 's/: test$//p')
mapfile -t mine < <(awk -v n="$shares" -v i="$share" 'NR % n == i % n' <<<"$all")
# Without a name, all of them would run.
if [ ${#mine[@]} -eq 0 ]; then echo "there is no test in the share $1" && exit 1; fi
echo "${#mine[@]} of $(wc -l <<<"$all") tests"
cargo test --locked -- --exact "${mine[@]}"
