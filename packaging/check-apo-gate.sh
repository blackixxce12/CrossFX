#!/usr/bin/env bash
# The APO mode's release gate (APO design rev 4 R4-D45; review corrections SEC-13/TECH-20,
# TECH-19): reads packaging/windows/apo/release-gate.toml strictly and, unless --schema-only is
# given, enforces the R4-D45 rule for a release under CROSSFX_RELEASE_BUILD=1:
#   - P1', P4', P5', P11', P12' passed;
#   - P10' recorded with max_attempts = 3, 1..3 attempts, at least one credited and 0 counted
#     failures;
#   - L11 passed or failed, and default_on matching it (passed -> true, failed -> false);
#   - the build constants APO_SHIPPED = true and APO_DEFAULT_ON = default_on (crates/crossfx-core/
#     src/apo.rs).
# Non-release CI and local builds check only the record's schema (the same rule as
# packaging/windows/payload-checks.ps1's Read-ApoReleaseGate / Get-ApoReleaseGateProblem and
# crates/crossfx-app/tests/windows_installers.rs).
#
# Usage: packaging/check-apo-gate.sh [--schema-only] [record]
set -euo pipefail

schema_only=0
record=''
for arg in "$@"; do
    case "$arg" in
        --schema-only) schema_only=1 ;;
        -*) echo "usage: $0 [--schema-only] [record]" >&2; exit 2 ;;
        *) record=$arg ;;
    esac
done
root=$(cd "$(dirname "$0")/.." && pwd)
[[ -n "$record" ]] || record="$root/packaging/windows/apo/release-gate.toml"
[[ -f "$record" ]] || { echo "the APO release gate record $record does not exist" >&2; exit 2; }

fail() {
    echo "APO gate: $*" >&2
    exit 1
}

declare -A top=()
declare -a row_id=() row_result=() row_evidence=()
declare -a row_attempts=() row_credited=() row_failures=() row_max=()
declare -a row_notes=()
current=-1
line_no=0
while IFS= read -r raw || [[ -n "$raw" ]]; do
    line_no=$((line_no + 1))
    raw=${raw%$'\r'}
    # trim leading and trailing blanks
    t=$raw
    t=${t#"${t%%[![:space:]]*}"}
    t=${t%"${t##*[![:space:]]}"}
    [[ -z "$t" || "$t" == \#* ]] && continue
    if [[ "$t" == '[[check]]' ]]; then
        current=${#row_id[@]}
        row_id[$current]=''; row_result[$current]=''; row_evidence[$current]=''
        row_attempts[$current]=''; row_credited[$current]=''; row_failures[$current]=''
        row_max[$current]=''; row_notes[$current]=''
        continue
    fi
    if [[ "$t" == '['* ]]; then
        fail "line $line_no: unknown table $t"
    fi
    if [[ ! "$t" =~ ^([A-Za-z0-9_]+)[[:space:]]*=[[:space:]]*(.*)$ ]]; then
        fail "line $line_no: not key = value: $t"
    fi
    key=${BASH_REMATCH[1]}
    value=${BASH_REMATCH[2]}
    # trim value's trailing blanks
    value=${value%"${value##*[![:space:]]}"}
    kind=string
    if [[ "$value" == \'*\' && ${#value} -ge 2 ]]; then
        inner=${value:1:${#value}-2}
        [[ "$inner" != *"'"* ]] || fail "line $line_no: bad literal string"
        parsed=$inner
    elif [[ "$value" == \"*\" && ${#value} -ge 2 ]]; then
        inner=${value:1:${#value}-2}
        [[ "$inner" != *'"'* && "$inner" != *'\'* ]] || fail "line $line_no: unsupported quoted string"
        parsed=$inner
    elif [[ "$value" == true || "$value" == false ]]; then
        kind=bool
        parsed=$value
    elif [[ "$value" =~ ^[0-9]+$ ]]; then
        kind=int
        parsed=$value
    else
        fail "line $line_no: unsupported value $value"
    fi
    if [[ $current -lt 0 ]]; then
        case "$key" in
            schema|default_on|evidence_root) ;;
            *) fail "line $line_no: unknown top-level key $key" ;;
        esac
        [[ -z "${top[$key]+x}" ]] || fail "line $line_no: duplicate key $key"
        top[$key]="$kind:$parsed"
    else
        case "$key" in
            id|result|evidence|notes|attempts|credited|failures|max_attempts) ;;
            *) fail "line $line_no: unknown check key $key" ;;
        esac
        case "$key" in
            id) [[ -z "${row_id[$current]}" ]] || fail "line $line_no: duplicate id in a [[check]]"; row_id[$current]=$parsed; [[ $kind == string ]] || fail "line $line_no: id not a string" ;;
            result) [[ -z "${row_result[$current]}" ]] || fail "line $line_no: duplicate result in a [[check]]"; row_result[$current]=$parsed; [[ $kind == string ]] || fail "line $line_no: result not a string" ;;
            evidence) [[ -z "${row_evidence[$current]}" ]] || fail "line $line_no: duplicate evidence in a [[check]]"; row_evidence[$current]=$parsed; [[ $kind == string ]] || fail "line $line_no: evidence not a string" ;;
            notes) [[ -z "${row_notes[$current]}" ]] || fail "line $line_no: duplicate notes in a [[check]]"; row_notes[$current]=$parsed; [[ $kind == string ]] || fail "line $line_no: notes not a string" ;;
            attempts) [[ -z "${row_attempts[$current]}" ]] || fail "line $line_no: duplicate attempts in a [[check]]"; row_attempts[$current]=$parsed; [[ $kind == int ]] || fail "line $line_no: attempts not an integer" ;;
            credited) [[ -z "${row_credited[$current]}" ]] || fail "line $line_no: duplicate credited in a [[check]]"; row_credited[$current]=$parsed; [[ $kind == int ]] || fail "line $line_no: credited not an integer" ;;
            failures) [[ -z "${row_failures[$current]}" ]] || fail "line $line_no: duplicate failures in a [[check]]"; row_failures[$current]=$parsed; [[ $kind == int ]] || fail "line $line_no: failures not an integer" ;;
            max_attempts) [[ -z "${row_max[$current]}" ]] || fail "line $line_no: duplicate max_attempts in a [[check]]"; row_max[$current]=$parsed; [[ $kind == int ]] || fail "line $line_no: max_attempts not an integer" ;;
        esac
    fi
done < "$record"

for key in schema default_on evidence_root; do
    [[ -n "${top[$key]+x}" ]] || fail "release-gate.toml has no top-level $key"
done
[[ "${top[schema]}" == int:1 ]] || fail "release-gate.toml schema is not 1"
[[ "${top[default_on]}" == bool:true || "${top[default_on]}" == bool:false ]] || fail "release-gate.toml default_on is not true or false"
default_on=${top[default_on]#bool:}
evidence_root=${top[evidence_root]#string:}
[[ "$evidence_root" == 'crossfx-research\v1.2\e1b' ]] || fail "release-gate.toml evidence_root '$evidence_root' is not the exact crossfx-research\\v1.2\\e1b"
[[ ${#row_id[@]} -eq 7 ]] || fail "release-gate.toml has ${#row_id[@]} [[check]] rows, not 7"
declare -A by_id=()
declare -A seen=()
want_ids=("P1'" "P4'" "P5'" "P10'" "P11'" "P12'" L11)
for ((i = 0; i < 7; i++)); do
    id=${row_id[$i]}
    [[ -n "$id" && -n "${row_result[$i]}" && -n "${row_evidence[$i]}" ]] || fail "release-gate.toml: a [[check]] row lacks id, result or evidence"
    found=0
    for w in "${want_ids[@]}"; do [[ "$id" == "$w" ]] && found=1; done
    [[ $found -eq 1 ]] || fail "release-gate.toml: unknown check id '$id'"
    [[ -z "${seen[$id]+x}" ]] || fail "release-gate.toml: check $id appears twice"
    seen[$id]=1
    by_id[$id]=$i
    case "${row_result[$i]}" in
        pending|passed|failed|not_performed) ;;
        *) fail "release-gate.toml: $id result '${row_result[$i]}' is not pending, passed, failed or not_performed" ;;
    esac
    evidence=${row_evidence[$i]}
    [[ "$evidence" == "$evidence_root\\"* ]] || fail "release-gate.toml: $id evidence '$evidence' is not under $evidence_root\\"
    remainder=${evidence#"$evidence_root\\"}
    [[ -n "$remainder" ]] || fail "release-gate.toml: $id evidence '$evidence' has no path below $evidence_root"
    [[ "$evidence" != *:* && "$evidence" != */* ]] || fail "release-gate.toml: $id evidence '$evidence' contains ':' or '/'"
    [[ "$remainder" != \\* && "$remainder" != *\\ ]] || fail "release-gate.toml: $id evidence '$evidence' has an empty path segment"
    [[ "$remainder" != *\\\\* ]] || fail "release-gate.toml: $id evidence '$evidence' has an empty path segment"
    IFS='\' read -r -a evidence_segments <<< "$remainder"
    for evidence_segment in "${evidence_segments[@]}"; do
        case "$evidence_segment" in
            ''|.|..) fail "release-gate.toml: $id evidence '$evidence' has an empty, '.' or '..' path segment" ;;
        esac
    done
    if [[ "$id" == "P10'" ]]; then
        [[ -n "${row_attempts[$i]}" ]] || fail "release-gate.toml: P10' lacks attempts"
        [[ -n "${row_credited[$i]}" ]] || fail "release-gate.toml: P10' lacks credited"
        [[ -n "${row_failures[$i]}" ]] || fail "release-gate.toml: P10' lacks failures"
        [[ -n "${row_max[$i]}" ]] || fail "release-gate.toml: P10' lacks max_attempts"
        [[ "${row_max[$i]}" == 3 ]] || fail "release-gate.toml: P10' max_attempts is not 3"
    else
        [[ -z "${row_attempts[$i]}" ]] || fail "release-gate.toml: $id has attempts, which only P10' has"
        [[ -z "${row_credited[$i]}" ]] || fail "release-gate.toml: $id has credited, which only P10' has"
        [[ -z "${row_failures[$i]}" ]] || fail "release-gate.toml: $id has failures, which only P10' has"
        [[ -z "${row_max[$i]}" ]] || fail "release-gate.toml: $id has max_attempts, which only P10' has"
    fi
done
for id in "${want_ids[@]}"; do
    [[ -n "${seen[$id]+x}" ]] || fail "release-gate.toml: missing check row $id"
done
echo "  ok     release-gate.toml: schema 1, 7 rows, default_on=$default_on"

if [[ $schema_only -eq 1 ]]; then
    exit 0
fi

status=0
bad() { echo "  WRONG  $*" >&2; status=1; }
for id in "P1'" "P4'" "P5'" "P11'" "P12'" "P10'"; do
    i=${by_id[$id]}
    [[ "${row_result[$i]}" == passed ]] || bad "$id is ${row_result[$i]}, not passed"
done
p10=${by_id["P10'"]}
attempts=${row_attempts[$p10]}
credited=${row_credited[$p10]}
failures=${row_failures[$p10]}
[[ $attempts -ge 1 && $attempts -le 3 ]] || bad "P10' has $attempts attempts; it allows 1 to 3"
[[ $credited -ge 1 ]] || bad "P10' has no credited attempt ($credited credited of $attempts)"
[[ $credited -le $attempts ]] || bad "P10' credits $credited attempts of $attempts"
[[ $failures -eq 0 ]] || bad "P10' counted $failures failure(s); none may be counted"
l11=${row_result[${by_id[L11]}]}
case "$l11" in
    passed) [[ "$default_on" == true ]] || bad "L11 passed but default_on is false" ;;
    failed) [[ "$default_on" == false ]] || bad "L11 failed but default_on is true; it must be false" ;;
    *) bad "L11 is $l11, not passed or failed" ;;
esac
apo_rs="$root/crates/crossfx-core/src/apo.rs"
shipped=$(sed -n 's/^pub const APO_SHIPPED: bool = \(true\|false\);$/\1/p' "$apo_rs" | head -1)
build_default=$(sed -n 's/^pub const APO_DEFAULT_ON: bool = \(true\|false\);$/\1/p' "$apo_rs" | head -1)
[[ -n "$shipped" && -n "$build_default" ]] || bad "crates/crossfx-core/src/apo.rs has no APO_SHIPPED/APO_DEFAULT_ON constants"
[[ "$shipped" == true ]] || bad "CROSSFX_RELEASE_BUILD=1 refused: APO_SHIPPED is $shipped, but this packaging cannot build a release without the APO files (every x64 installer requires them, R4-D43); a release never omits them silently. Set APO_SHIPPED = true and pass the release gate."
[[ "$build_default" == "$default_on" ]] || bad "APO_DEFAULT_ON is $build_default but release-gate.toml default_on is $default_on"
if [[ $status -ne 0 ]]; then
    echo "::error::the APO release gate record does not admit this release (R4-D45); nothing was built or published" >&2
    exit 1
fi
echo "  ok     release-gate.toml admits this release: P1', P4', P5', P10', P11', P12' passed; L11 $l11; APO_DEFAULT_ON=$build_default"
