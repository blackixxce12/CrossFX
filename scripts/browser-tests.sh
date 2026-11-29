#!/usr/bin/env bash
# The browser script's tests (assets/browser/tests, design 1.1.0 item 3.10 §8.2), the same run on a
# developer's PC and in CI's `userscript` job: a syntax check of the template and of every file in
# the tests' directory, then the whole suite under Node.
#
# NODE names the Node.js binary (default: `node` on PATH). CI pins one exact version; on Windows
# the portable one is called by its full path, for example from Git Bash:
#   NODE="$(cygpath "$USERPROFILE")/crossfx-build/tools/node/node.exe" scripts/browser-tests.sh
# The tests need no package and no network: run-node.js uses only Node's own fs and vm.
set -euo pipefail

cd "$(dirname "$0")/.."
node="${NODE:-node}"

"$node" --version

# `node --check` refuses a file by its .in extension, so the template goes through stdin, where it
# is checked as the classic script it is.
"$node" --check - < assets/browser/crossfx.user.js.in
# The landing page's own script, served by CrossFX beside the page (crates/crossfx-app/src/browser).
"$node" --check assets/browser/page.js
for file in assets/browser/tests/*.js; do
  "$node" --check "$file"
done
# The end-to-end tests (assets/browser/e2e) run in CI only, under Playwright (ci.yml, job
# browser-e2e); here only their syntax is checked, which needs no package.
for file in assets/browser/e2e/*.js; do
  "$node" --check "$file"
done

"$node" assets/browser/tests/run-node.js
