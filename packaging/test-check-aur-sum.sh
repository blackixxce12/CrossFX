#!/bin/sh
# The test of packaging/check-aur-sum.sh: made-up recipes, and a stand-in for curl that answers as
# GitHub does for a release that is there, for one that is not, for an error and not at all.
#
# Usage, from the repository: sh packaging/test-check-aur-sum.sh
# ci.yml's workflows job runs it. Writes below CROSSFX_TEST_DIR (default target/aur-sum-fixture),
# which it empties first.
set -eu
root=$(cd "$(dirname "$0")/.." && pwd)
base=${CROSSFX_TEST_DIR:-$root/target/aur-sum-fixture}
rm -rf "$base"
mkdir -p "$base/bin"
failn=0

zeros=0000000000000000000000000000000000000000000000000000000000000000
real=1111111111111111111111111111111111111111111111111111111111111111
other=2222222222222222222222222222222222222222222222222222222222222222

cat > "$base/bin/curl" <<'CURL'
#!/bin/sh
# curl ... -o <file> ... <url>: $FAKE_CODE, or a failed connection.
out=
while [ "$#" -gt 1 ]; do
    if [ "$1" = -o ]; then out=$2; fi
    shift
done
[ "$1" = https://github.com/blackixxce12/CrossFX/releases/download/v9.8.7/SHA256SUMS ] || exit 3
if [ "$FAKE_CODE" = none ]; then
    printf 000
    exit 6
fi
cat "$FAKE_SUMS" > "$out"
printf '%s' "$FAKE_CODE"
CURL
chmod 755 "$base/bin/curl"
printf '%s  %s\n' "$other" crossfx-9.8.7-windows-x64.zip "$real" crossfx-9.8.7-x86_64.tar.gz > "$base/SHA256SUMS"
printf '%s  %s\n' "$other" crossfx-9.8.7-windows-x64.zip > "$base/short"

# expect <pass|warn|fail> <what> <the sums line's value> <curl's answer> [the SHA256SUMS]
expect() {
    printf "pkgver=9.8.7\npkgrel=1\nsha256sums=(%s)\n" "$3" > "$base/PKGBUILD"
    got=pass
    said=$(PATH="$base/bin:$PATH" FAKE_CODE=$4 FAKE_SUMS=${5:-$base/SHA256SUMS} \
        sh "$root/packaging/check-aur-sum.sh" "$base/PKGBUILD" 2>&1) || got=fail
    case $said in *::warning*) got=warn ;; esac
    if [ "$got" = "$1" ]; then
        printf '  ok     %s\n' "$2"
    else
        printf '  FAIL   %s: %s, not %s: %s\n' "$2" "$got" "$1" "$said"
        failn=$((failn + 1))
    fi
}

expect pass 'zeros before the release' "'$zeros'" 404
expect fail 'an older sum before the release' "'$other'" 404
expect pass "the release's sum after it" "'$real'" 200
expect fail 'zeros after the release' "'$zeros'" 200
expect fail "another file's sum after the release" "'$other'" 200
expect fail 'a release whose list has no tarball' "'$real'" 200 "$base/short"
expect warn 'an error of GitHub' "'$other'" 503
expect warn 'no network' "'$real'" none
expect fail 'SKIP, whatever GitHub says' "'SKIP'" none
expect fail 'two sums' "'$real' '$real'" 200

if [ "$failn" -ne 0 ]; then
    echo "test-check-aur-sum.sh: $failn failed"
    exit 1
fi
echo 'test-check-aur-sum.sh: all passed'
