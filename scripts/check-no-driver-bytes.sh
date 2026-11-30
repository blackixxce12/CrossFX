#!/usr/bin/env bash
# T-R1 (driver design rev 3 §2.5, as rev 2 §2.5): the repository carries no byte of FxSound LLC's
# driver package. The package is fetched at build time by packaging/windows/fetch-fxvad.ps1 and
# lives only inside CrossFX's two Windows installers (design D1, D10); the tree, its tags and its
# source archives carry none of it, which Linux distributions' policies (and SignPath's OSI
# condition, should it ever be revived) require.
#
# Two checks over `git ls-files`:
#   - by name: no *.sys, *.cat, fxvad*.inf or license.rtf anywhere in the tree;
#   - by content: no tracked file, under any name, has the git blob id the manifest pins for a
#     package file (role inf, sys or cat). The licences are not part of this check: LICENSE is the
#     AGPL-3.0 text, which CrossFX ships as its own licence too, byte for byte.
#
# Run from anywhere inside the checkout; exit 1 on a hit. ci.yml's check job runs it.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
manifest=packaging/windows/fxvad/manifest.toml
status=0

named=$(git ls-files | grep -iE '\.(sys|cat)$|(^|/)fxvad[^/]*\.inf$|(^|/)license\.rtf$' || true)
if [[ -n "$named" ]]; then
    echo "T-R1: driver files tracked by name (design §2.5):" >&2
    echo "$named" >&2
    status=1
fi

# The git_blob of every [[file]] whose role is a package file, read from the manifest's subset
# of TOML (one key = value per line).
pinned=$(awk '
    /^\[\[file\]\]/ { role = ""; blob = ""; next }
    /^\[/ { role = ""; blob = ""; next }
    /^role *= *"/ { split($0, a, "\""); role = a[2] }
    /^git_blob *= *"/ { split($0, a, "\""); blob = a[2] }
    role != "" && blob != "" {
        if (role == "inf" || role == "sys" || role == "cat") print blob
        role = ""; blob = ""
    }
' "$manifest")
if [[ $(wc -l <<<"$pinned") -lt 3 ]]; then
    echo "T-R1: found fewer than three package blobs in $manifest" >&2
    exit 1
fi

while read -r _ id _ path; do
    if grep -qxF "$id" <<<"$pinned"; then
        echo "T-R1: $path is a pinned driver package blob ($id)" >&2
        status=1
    fi
done < <(git ls-files -s)

if [[ $status -eq 0 ]]; then
    echo "T-R1: no driver bytes in the tree ($(git ls-files | wc -l) files checked by name, $(wc -l <<<"$pinned") pinned blobs by content)"
fi
exit "$status"
