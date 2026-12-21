#!/usr/bin/env bash
# The fixture test of packaging/check-apo-gate.sh (R4-D45; SEC-13/TECH-20): the repository's
# pending candidate record passes --schema-only and is refused for a release; a passed fixture
# admits a release; a counted P10 failure, no credited attempt, L11 pending/failed with the wrong
# default_on, a shipped row pending and malformed records are refused. Made-up strings only.
# Usage: bash packaging/test-check-apo-gate.sh
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
script="$root/packaging/check-apo-gate.sh"
record="$root/packaging/windows/apo/release-gate.toml"
base=${CROSSFX_TEST_DIR:-$root/target/apo-gate-fixture}
rm -rf "$base"
mkdir -p "$base"
pass=0
failn=0

expect() { # name expected-exit(run|refuse) args...
    local name=$1 want=$2
    shift 2
    local out code
    out=$(bash "$script" "$@" 2>&1)
    code=$?
    if [[ ($want == run && $code == 0) || ($want == refuse && $code != 0) ]]; then
        pass=$((pass + 1))
        echo "PASS $name (exit $code)"
    else
        failn=$((failn + 1))
        echo "FAIL $name (exit $code, wanted $want)"
        echo "$out"
    fi
    if [[ -n "${SHOW:-}" ]]; then echo "$out"; fi
}

expect 'the committed record has a valid schema' run --schema-only "$record"
expect 'the committed record admits a release' run "$record"
sed -e 's/^result = "passed"$/result = "pending"/' "$record" > "$base/committed-pending.toml"
expect 'a pending record is refused for a release' refuse "$base/committed-pending.toml"

passed="$base/passed.toml"
sed -e 's/^result = "pending"$/result = "passed"/' \
    -e 's/^attempts = 0$/attempts = 1/' \
    -e 's/^credited = 0$/credited = 1/' "$record" > "$passed"
expect 'a fully passed record admits a release' run "$passed"

sed -e 's/^attempts = 1$/attempts = 4/' "$passed" > "$base/bad-attempts.toml"
expect 'P10 with four attempts is refused' refuse "$base/bad-attempts.toml"
sed -e 's/^failures = 0$/failures = 1/' "$passed" > "$base/p10-failures.toml"
expect 'P10 with a counted failure is refused' refuse "$base/p10-failures.toml"
sed -e 's/^credited = 1$/credited = 0/' "$passed" > "$base/p10-nocredit.toml"
expect 'P10 with no credited attempt is refused' refuse "$base/p10-nocredit.toml"
sed -e 's/^max_attempts = 3$/max_attempts = 4/' "$passed" > "$base/bad-max.toml"
expect 'P10 max_attempts other than 3 is refused by the schema' refuse --schema-only "$base/bad-max.toml"

awk '
    /^\[\[check\]\]/ { id = "" }
    /^id = / { id = $0 }
    /^result = "passed"$/ && id ~ /"L11"/ { print "result = \"pending\""; next }
    { print }
' "$passed" > "$base/l11-pending.toml"
expect 'L11 pending is refused' refuse "$base/l11-pending.toml"
awk '
    /^\[\[check\]\]/ { id = "" }
    /^id = / { id = $0 }
    /^result = "passed"$/ && id ~ /"L11"/ { print "result = \"failed\""; next }
    { print }
' "$passed" > "$base/l11-failed.toml"
expect 'L11 failed with default_on true is refused' refuse "$base/l11-failed.toml"
sed -e 's/^default_on = true$/default_on = false/' "$base/l11-failed.toml" > "$base/l11-failed-off.toml"
expect 'L11 failed with default_on false admits the explicit-choice release (schema at least)' run --schema-only "$base/l11-failed-off.toml"
awk '
    /^\[\[check\]\]/ { id = "" }
    /^id = / { id = $0 }
    /^result = "passed"$/ && id ~ /"P11'\''"/ { print "result = \"pending\""; next }
    { print }
' "$passed" > "$base/p11-pending.toml"
expect 'a shipped row pending is refused' refuse "$base/p11-pending.toml"
sed -e 's/^default_on = yes$//' -e 's/^default_on = true$/default_on = yes/' "$record" > "$base/bad-default.toml"
expect 'a non-boolean default_on is refused by the schema' refuse --schema-only "$base/bad-default.toml"
sed -e "s|'crossfx-research\\\\v1.2\\\\e1b\\\\P1-load-and-process'|'elsewhere'|" "$record" > "$base/bad-evidence.toml"
expect 'evidence outside the evidence_root is refused by the schema' refuse --schema-only "$base/bad-evidence.toml"
# SEC-A11: exact evidence root, no traversal/escape in evidence paths, P10' max_attempts required.
sed -e 's|^evidence_root = .*$|evidence_root = '\''crossfx-research\\v1.2\\e1b_other'\''|' "$record" > "$base/prefixed-root.toml"
expect 'a prefixed evidence_root (e1b_other) is refused by the schema' refuse --schema-only "$base/prefixed-root.toml"
sed -e 's|P1-load-and-process|..\\..\\elsewhere|' "$record" > "$base/traversal-evidence.toml"
expect 'evidence with .. traversal is refused by the schema' refuse --schema-only "$base/traversal-evidence.toml"
sed -e 's|P1-load-and-process|\\P1-load-and-process|' "$record" > "$base/duplicate-separator.toml"
expect 'evidence with a duplicate separator is refused by the schema' refuse --schema-only "$base/duplicate-separator.toml"
sed -e 's|P1-load-and-process|P1-load-and-process\\|' "$record" > "$base/trailing-separator.toml"
expect 'evidence with a trailing separator is refused by the schema' refuse --schema-only "$base/trailing-separator.toml"
sed -e 's|P1-load-and-process|P1/load|' "$record" > "$base/slash-evidence.toml"
expect 'evidence with a forward slash is refused by the schema' refuse --schema-only "$base/slash-evidence.toml"
sed -e 's|P1-load-and-process|P1:C|' "$record" > "$base/colon-evidence.toml"
expect 'evidence with a colon is refused by the schema' refuse --schema-only "$base/colon-evidence.toml"
sed -e '/^max_attempts = 3$/d' "$passed" > "$base/missing-max.toml"
expect 'P10 without max_attempts is refused by the schema' refuse --schema-only "$base/missing-max.toml"

awk '
    /^\[\[check\]\]/ { id = "" }
    /^id = / { id = $0 }
    /^result = "passed"$/ && id ~ /"M4"/ { print "result = \"pending\""; next }
    { print }
' "$passed" > "$base/m4-pending.toml"
expect 'capture APO row M4 pending is refused with mic_apo default' refuse "$base/m4-pending.toml"
sed -e 's/^mic_apo = "default"$/mic_apo = "none"/' "$base/m4-pending.toml" > "$base/m4-pending-none.toml"
expect 'mic_apo none no longer requires M rows (constants check still refuses)' refuse "$base/m4-pending-none.toml"
sed -e 's/^mic_apo = "default"$/mic_apo = "undecided"/' "$record" > "$base/bad-mic-apo.toml"
expect 'an invalid mic_apo value is refused by the schema' refuse --schema-only "$base/bad-mic-apo.toml"
sed -e 's/^ref_role = "unknown"$/ref_role = "other"/' "$record" > "$base/bad-ref-role.toml"
expect 'an invalid ref_role value is refused by the schema' refuse --schema-only "$base/bad-ref-role.toml"
sed -e 's/^browser_raw = "true"$/browser_raw = "maybe"/' "$record" > "$base/bad-browser-raw.toml"
expect 'an invalid browser_raw value is refused by the schema' refuse --schema-only "$base/bad-browser-raw.toml"
sed -e 's|M1-capture-reference|..\\M1-capture-reference|' "$record" > "$base/m-row-traversal.toml"
expect 'an M row evidence with traversal is refused by the schema' refuse --schema-only "$base/m-row-traversal.toml"

echo "passed $pass, failed $failn"
[[ $failn -eq 0 ]]
