#!/usr/bin/env bash
# T-R1 (driver design rev 3 §2.5, as rev 2 §2.5): the repository carries no byte of FxSound LLC's
# driver package. The package is fetched at build time by packaging/windows/fetch-fxvad.ps1 and
# lives only inside CrossFX's two Windows installers (design D1, D10); the tree, its tags and its
# source archives carry none of it, which Linux distributions' policies (and SignPath's OSI
# condition, should it ever be revived) require.
#
# Two checks over `git ls-files`:
#   - by name: no *.sys, *.cat, fxvad*.inf or license.rtf anywhere in the tree;
#   - by content: no tracked file, under any name, has a git blob id the manifest pins for a
#     package file (role inf, sys or cat): its stored form (`git_blob`) and, for the INF, the CRLF
#     form the catalog signs and the installers place (`placed_git_blob`, design §2.1a) — a placed
#     INF committed with `-text`, under any name, is caught too. The licences are not part of this
#     check: LICENSE is the AGPL-3.0 text, which CrossFX ships as its own licence too, byte for byte.
#
# Run from anywhere inside the checkout; exit 1 on a hit. ci.yml's check job runs it.
set -euo pipefail

cd "$(git rev-parse --show-toplevel)"
# CROSSFX_TR1_MANIFEST names another manifest: the fixture test's (crates/crossfx-app/tests/
# fxvad_no_driver_bytes.rs) only.
manifest=${CROSSFX_TR1_MANIFEST:-packaging/windows/fxvad/manifest.toml}
status=0

named=$(git ls-files | grep -iE '\.(sys|cat)$|(^|/)fxvad[^/]*\.inf$|(^|/)license\.rtf$' || true)
if [[ -n "$named" ]]; then
    echo "T-R1: driver files tracked by name (design §2.5):" >&2
    echo "$named" >&2
    status=1
fi

# The git_blob (and placed_git_blob) of every [[file]] whose role is a package file, read from the
# manifest's subset of TOML (one key = value per line, in any order within a table).
pinned=$(awk '
    function flush() {
        if (role == "inf" || role == "sys" || role == "cat") printf "%s", blobs
        role = ""; blobs = ""
    }
    /^\[/ { flush(); next }
    /^role *= *"/ { split($0, a, "\""); role = a[2] }
    /^(placed_)?git_blob *= *"/ { split($0, a, "\""); blobs = blobs a[2] "\n" }
    END { flush() }
' "$manifest")
if [[ $(wc -l <<<"$pinned") -lt 4 ]]; then
    echo "T-R1: found fewer than four package blobs (three stored, the placed INF) in $manifest" >&2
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
