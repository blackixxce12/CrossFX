#!/bin/sh
# The checksum of packaging/aur/crossfx-bin/PKGBUILD. A tag cannot contain the sum of the tarball
# that is built from it, so the line has two states and no third:
#
#   before the release v<pkgver>   64 zeros, put there with the version bump. makepkg refuses them,
#                                  so the recipe installs nothing yet.
#   after it                       the tarball's sum from the release's SHA256SUMS, put there by a
#                                  commit on main (release.yml's job summary prints the line).
#
# Only reads one public file of the release, with curl. When GitHub does not answer, or answers
# anything but the file or "not found", the check says so as a warning and passes: the network is
# no fault of the tree.
#
# Usage: sh packaging/check-aur-sum.sh [PKGBUILD]
# ci.yml's workflows job runs it on main and release/**; test-check-aur-sum.sh tests it with a
# stand-in for curl.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
recipe=${1:-$root/packaging/aur/crossfx-bin/PKGBUILD}
zeros=0000000000000000000000000000000000000000000000000000000000000000

fail() {
    echo "::error file=packaging/aur/crossfx-bin/PKGBUILD::$*"
    exit 1
}

ver=$(sed -n 's/^pkgver=\([0-9][0-9.]*\)$/\1/p' "$recipe")
[ -n "$ver" ] || fail "no pkgver=<version> line"
have=$(sed -n "s/^sha256sums=('\([0-9a-f]\{64\}\)')\$/\1/p" "$recipe")
[ "${#have}" -eq 64 ] || fail "no single sha256sums=('<64 hex digits>') line; never SKIP"

sums=$(mktemp)
trap 'rm -f "$sums"' EXIT
url=https://github.com/blackixxce12/CrossFX/releases/download/v$ver/SHA256SUMS
code=$(curl -sSL --retry 2 --max-time 60 -o "$sums" -w '%{http_code}' "$url") || code=none
case $code in
    200)
        want=$(awk -v name="crossfx-$ver-x86_64.tar.gz" '$2 == name || $2 == "*" name { print $1 }' "$sums")
        [ -n "$want" ] || fail "the SHA256SUMS of v$ver does not name crossfx-$ver-x86_64.tar.gz"
        [ "$have" = "$want" ] || fail "v$ver is released, and the line must be sha256sums=('$want')"
        echo "crossfx-bin $ver: the sum is the release's"
        ;;
    404)
        [ "$have" = "$zeros" ] || fail "v$ver is not released yet, and the sum must be 64 zeros"
        echo "crossfx-bin $ver: not released yet, and the sum is zeros"
        ;;
    *)
        echo "::warning title=crossfx-bin::the sum was not checked: $url answered $code"
        ;;
esac
