#!/bin/sh
# The fixture test of packaging/release-notes.sh, which turns the hard-wrapped CHANGELOG.md section
# of a release into the body of its GitHub release: made-up changelogs with every construct the
# script knows (wrapped paragraphs and list items, nested and ordered items, fenced blocks, tables,
# quotes, a hard break, CR LF line ends, a missing and an empty section, the last section with link
# references below it), each with the exact output it must give, and then the real CHANGELOG.md:
# every released section, and with CROSSFX_TEST_UNRELEASED=1 the unreleased one, must come out with
# only its whitespace changed, the same list items, and no paragraph or item left broken over two
# lines.
#
# Every case runs under every awk it finds among awk, gawk, mawk and busybox's, and under gawk's
# --traditional and --posix modes, which stand in for the older awks a runner may not have. Made-up
# text only; nothing is installed or run but the script and an awk.
#
# Usage, from the repository: sh packaging/test-release-notes.sh
# ci.yml's workflows job runs it on Ubuntu with CROSSFX_TEST_UNRELEASED=1. Writes below
# CROSSFX_TEST_DIR (default target/release-notes-fixture), which it empties first.
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
script="$root/packaging/release-notes.sh"
base=${CROSSFX_TEST_DIR:-$root/target/release-notes-fixture}
rm -rf "$base"
mkdir -p "$base"
pass=0
failn=0

ok() {
    pass=$((pass + 1))
    printf '  ok     %s\n' "$*"
}
bad() {
    failn=$((failn + 1))
    printf '  FAIL   %s\n' "$*"
}

# The awks to run under, one per line.
awks=$base/awks.txt
: > "$awks"
for first in awk gawk mawk; do
    if command -v "$first" > /dev/null 2>&1; then
        echo "$first" >> "$awks"
    fi
done
if command -v gawk > /dev/null 2>&1; then
    echo "gawk --traditional" >> "$awks"
    echo "gawk --posix" >> "$awks"
fi
if command -v busybox > /dev/null 2>&1 && busybox awk 'BEGIN { exit 0 }' > /dev/null 2>&1; then
    echo "busybox awk" >> "$awks"
fi
if [ ! -s "$awks" ]; then
    echo "no awk found" >&2
    exit 2
fi
echo "awks: $(tr '\n' ',' < "$awks")"

# The script under one awk: stdout to $base/out, stderr to $base/err, the exit status in $status.
run() {
    awk_cmd=$1
    shift
    AWK=$awk_cmd sh "$script" "$@" > "$base/out" 2> "$base/err"
    status=$?
}

# The fixture changelog. Its hard break (two spaces at the end of a line) is written with printf,
# which an editor cannot strip.
fixture=$base/CHANGELOG.md
{
    cat <<'EOF'
# Changelog

## [Unreleased]

Nothing yet.

## [1.2.0] - 2026-01-01

An opening paragraph that
wraps over three
lines.

### Added
- First item that wraps
  over two lines.
- Second item
  - nested item that wraps
    over two lines
  - another nested
- **Bold start** of the third, with `code`
  and a continuation.
  1. ordered nested
     continued
  2. second ordered

A paragraph after the list, wrapped before
#12, which is no heading, and
1.1, which is no item.

```sh
a long line   with  spaces
second line

## [1.1.0] is not a heading in here
after a blank line
```

| a | b |
|---|---|
| 1 | 2 |

> quoted
> lines

EOF
    printf 'Hard break here  \n'
    cat <<'EOF'
next line stays apart
and joins here.

### Fixed
- fixed item

## [1.1.0] - 2025-12-01

An older paragraph,
wrapped.

## [3.0.0]

## [1.1.0-rc.1] - 2025-11-01

A candidate.

[1.2.0]: https://example.invalid/1.2.0
[1.1.0]: https://example.invalid/1.1.0
EOF
} > "$fixture"
sed 's/$/\r/' "$fixture" > "$base/CHANGELOG-crlf.md"

cat > "$base/want-1.2.0" <<'EOF'
An opening paragraph that wraps over three lines.

### Added
- First item that wraps over two lines.
- Second item
  - nested item that wraps over two lines
  - another nested
- **Bold start** of the third, with `code` and a continuation.
  1. ordered nested continued
  2. second ordered

A paragraph after the list, wrapped before #12, which is no heading, and 1.1, which is no item.

```sh
a long line   with  spaces
second line

## [1.1.0] is not a heading in here
after a blank line
```

| a | b |
|---|---|
| 1 | 2 |

> quoted
> lines

EOF
printf 'Hard break here  \n' >> "$base/want-1.2.0"
cat >> "$base/want-1.2.0" <<'EOF'
next line stays apart and joins here.

### Fixed
- fixed item
EOF
printf 'Nothing yet.\n' > "$base/want-unreleased"
printf 'An older paragraph, wrapped.\n' > "$base/want-1.1.0"
printf 'A candidate.\n' > "$base/want-rc"

# expect_output NAME AWK WANTFILE ARGS...: the run exits 0 and prints the wanted file.
expect_output() {
    name=$1
    awk_cmd=$2
    want=$3
    shift 3
    run "$awk_cmd" "$@"
    if [ "$status" -ne 0 ]; then
        bad "$name ($awk_cmd): exit $status: $(cat "$base/err")"
    elif ! cmp -s "$base/out" "$want"; then
        bad "$name ($awk_cmd): the output is not what was wanted"
        diff "$want" "$base/out" | head -20
    else
        ok "$name ($awk_cmd)"
    fi
}

# expect_error NAME AWK STATUS WORDS ARGS...: the run exits with STATUS, prints nothing on stdout
# and says WORDS on stderr.
expect_error() {
    name=$1
    awk_cmd=$2
    want_status=$3
    words=$4
    shift 4
    run "$awk_cmd" "$@"
    if [ "$status" -ne "$want_status" ]; then
        bad "$name ($awk_cmd): exit $status, not $want_status"
    elif [ -s "$base/out" ]; then
        bad "$name ($awk_cmd): printed something on stdout"
    elif ! grep -q -- "$words" "$base/err"; then
        bad "$name ($awk_cmd): stderr lacks '$words': $(cat "$base/err")"
    else
        ok "$name ($awk_cmd)"
    fi
}

while IFS= read -r awk_cmd; do
    expect_output "a section of wrapped paragraphs, items, a fence, a table and a hard break" \
        "$awk_cmd" "$base/want-1.2.0" 1.2.0 "$fixture"
    expect_output "the same with a leading v" "$awk_cmd" "$base/want-1.2.0" v1.2.0 "$fixture"
    expect_output "the same with CR LF line ends" "$awk_cmd" "$base/want-1.2.0" 1.2.0 \
        "$base/CHANGELOG-crlf.md"
    expect_output "the unreleased section" "$awk_cmd" "$base/want-unreleased" Unreleased "$fixture"
    expect_output "the section above one with link references" "$awk_cmd" "$base/want-1.1.0" \
        1.1.0 "$fixture"
    expect_output "a version that begins like another" "$awk_cmd" "$base/want-rc" 1.1.0-rc.1 \
        "$fixture"
    expect_error "a missing section" "$awk_cmd" 1 'no "## \[9.9.9\]" section' 9.9.9 "$fixture"
    expect_error "a version that is only the start of another" "$awk_cmd" 1 'no "## \[1.2\]" section' \
        1.2 "$fixture"
    expect_error "an empty section" "$awk_cmd" 1 'is empty' 3.0.0 "$fixture"
    expect_error "no such file" "$awk_cmd" 1 'no such file' 1.2.0 "$base/nothing.md"
done < "$awks"
run awk
if [ "$status" -eq 2 ]; then ok "no arguments is a usage error"; else bad "no arguments: exit $status"; fi

# ------------------------------------------------------------------ the real CHANGELOG.md

changelog=$root/CHANGELOG.md
# The section as the file has it, below its heading and above the next one.
raw_section() {
    first=$(head -n 1 "$awks")
    $first -v ver="$1" '
        /^## \[/ { if (on) exit; if (index($0, "## [" ver "]") == 1) on = 1; next }
        /^\[[^]]*\]: / { if (on) exit }
        on { sub(/\r$/, ""); print }
    ' "$changelog"
}
# The text with every run of whitespace made one space: what joining may not change.
normalize() {
    tr '\r\n\t' '   ' | tr -s ' ' | sed 's/^ //; s/ $//'
}
# The list items outside fenced blocks.
count_items() {
    first=$(head -n 1 "$awks")
    $first '
        fence { if ($0 ~ /^[ \t]*(```|~~~)/) fence = 0; next }
        /^[ \t]*(```|~~~)/ { fence = 1; next }
        /^[ \t]*([-*+]|[0-9][0-9]*[.)])([ \t]+|$)/ { n++ }
        END { print n + 0 }
    '
}
# Every paragraph and item of the output is one line: no two consecutive lines of running text,
# except after a hard break.
soft_wraps() {
    first=$(head -n 1 "$awks")
    $first '
        BEGIN { prev = "" }
        fence { if ($0 ~ /^[ \t]*(```|~~~)/) fence = 0; prev = ""; next }
        /^[ \t]*(```|~~~)/ { fence = 1; prev = ""; next }
        /^[ \t]*$/ { prev = ""; next }
        {
            item = ($0 ~ /^[ \t]*([-*+]|[0-9][0-9]*[.)])([ \t]+|$)/)
            other = ($0 ~ /^##?#?#?#?#?([ \t]|$)/ || $0 ~ /^[ \t]*[|>]/ || $0 ~ /^[ \t]*(---+|\*\*\*+|___+)[ \t]*$/)
            if (prev != "" && !item && !other && prev !~ /(  |\\)$/) {
                print "line " NR " should have been joined to the one before: " $0
                bad = 1
            }
            prev = other ? "" : $0
        }
        END { exit bad }
    '
}

versions=$(sed -n 's/^## \[\([^]]*\)\].*/\1/p' "$changelog")
checked=0
for version in $versions; do
    if [ "$version" = Unreleased ] && [ "${CROSSFX_TEST_UNRELEASED:-}" != 1 ]; then
        echo "  skip   the unreleased section (CROSSFX_TEST_UNRELEASED=1 checks it)"
        continue
    fi
    raw_section "$version" | normalize > "$base/raw-norm"
    raw_section "$version" | count_items > "$base/raw-items"
    while IFS= read -r awk_cmd; do
        label="CHANGELOG.md [$version] ($awk_cmd)"
        run "$awk_cmd" "$version" "$changelog"
        if [ "$status" -ne 0 ]; then
            bad "$label: exit $status: $(cat "$base/err")"
            continue
        fi
        normalize < "$base/out" > "$base/out-norm"
        count_items < "$base/out" > "$base/out-items"
        if ! cmp -s "$base/raw-norm" "$base/out-norm"; then
            bad "$label: more than its whitespace changed"
        elif ! cmp -s "$base/raw-items" "$base/out-items"; then
            bad "$label: $(cat "$base/raw-items") list items became $(cat "$base/out-items")"
        elif ! soft_wraps < "$base/out" > "$base/soft"; then
            bad "$label: $(head -n 3 "$base/soft")"
        elif [ "$(head -c 1 "$base/out" | wc -c)" -eq 0 ] || [ -z "$(head -n 1 "$base/out")" ]; then
            bad "$label: starts with a blank line or nothing"
        else
            ok "$label"
        fi
    done < "$awks"
    checked=$((checked + 1))
done
if [ "$checked" -eq 0 ]; then
    bad "no section of CHANGELOG.md was checked"
fi

echo "release notes: passed $pass, failed $failn"
[ "$failn" -eq 0 ]
