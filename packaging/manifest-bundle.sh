#!/usr/bin/env bash
# Prints the driver manifest's top-level bundle, true or false (driver design rev 3, sections 2.8
# and 3.9): the one line `bundle = true` or `bundle = false` among the keys before the first table,
# a comment after the value allowed, as the manifest's own header and its TOML readers allow.
# Anything else (no such line, two of them, another value) is an error, exit status 1.
#
# The same rule as payload-checks.ps1's Get-ManifestBundle, which packages.yml's "Driver or not"
# step calls; release.yml's "The driver or not" step runs this script. The two are held to the same
# cases by packaging/test-check-release-assets.sh and packaging/windows/test-payload-checks.ps1.
#
# Usage: packaging/manifest-bundle.sh [<manifest.toml>]
set -euo pipefail

manifest=${1:-$(cd "$(dirname "$0")" && pwd)/windows/fxvad/manifest.toml}
[[ -f "$manifest" ]] || { echo "no manifest $manifest" >&2; exit 1; }

mapfile -t values < <(awk '
    { line = $0; sub(/\r$/, "", line) }
    line ~ /^[ \t]*\[/ { exit }
    line ~ /^[ \t]*bundle[ \t]*=/ {
        v = line
        sub(/^[ \t]*bundle[ \t]*=[ \t]*/, "", v)
        sub(/[ \t]*(#.*)?$/, "", v)
        print v
    }
' "$manifest")
if [[ ${#values[@]} -ne 1 || ( "${values[0]}" != true && "${values[0]}" != false ) ]]; then
    echo "$manifest has no single top-level 'bundle = true|false' line (found: ${values[*]:-none})" >&2
    exit 1
fi
echo "${values[0]}"
