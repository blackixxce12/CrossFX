#!/usr/bin/env bash
# The publish job's own checks of what a release is about to publish (driver design rev 3,
# sections 2.8, 7.3 and 7.4), before anything is uploaded. release.yml runs it on the merged
# package-* artefacts and on the Windows jobs' build records.
#
# Usage: packaging/check-release-assets.sh <assets> <records> <version> <bundle>
#   <assets>   the folder of every asset (release.yml's dist/, the package-* artefacts merged)
#   <records>  the folder the windows-build-record-* artefacts were downloaded into: every
#              build-record.txt below it (build-windows.ps1 writes one per build) is read
#   <version>  the release's version, the tag without its v
#   <bundle>   true or false: packaging/windows/fxvad/manifest.toml's bundle at the tag
#
# T-R10 (D30, OD30): no asset whose name says crashtest or upgradetest; no version stamp with
#   their suffix (the release's, an asset's, a build record's); no build record of a Windows
#   build given -CrashTest, -UpgradeStamp, -CiVariants or -Binary, or made without
#   CROSSFX_RELEASE_BUILD=1; every record says T-B10's scan of its stage passed (t-b10-stage=passed),
#   and every record that lists a .msi that check-msi-image.ps1 passed on its administrative image
#   (admin-image-checks=passed: T-B3, T-B9, T-B10). Then T-B10's marker scan again (ASCII and
#   UTF-16LE): on the bytes of every asset, on every file of every .zip (unpacked once, every
#   entry accounted for) and on every stream and every cabinet file of every .msi (7z). The setup
#   program alone stays compressed here (Inno's LZMA): T-B2 ties it to the checked stage the
#   windows-installers job scanned, whose record says so (section 7.3's [A]).
#   Any tool's failure (grep's status 2, unzip, zipinfo, 7z) fails the check: nothing counts as
#   clean because it could not be read.
# T-R11 (APO 1.2.0, R4-D43): every x64 edition installer carries the APO's crossfx-apo-setup.exe
#   and crossfx_apo.dll.new in its payload (the .msi's cabinet has both; WiX names cabinet entries
#   by the File table key, the File/@Id of crossfx.wxs: CrossFxApoSetup and CrossFxApoDll. The
#   setup program's build record says apo=included, T-B2 ties it to that stage), the portable .zip
#   and every Linux package/archive carry no APO file by name or by the APO DLL's bytes, and the
#   installers' build record has apo=included while the lite record has apo=absent. The APO file
#   bytes of an unpacked .msi are also compared against every file of the portable .zip.
# T-R8 (section 2.8, the asset half; the record half is crates/crossfx-core/tests/release_gate.rs,
#   which the verify job runs): the Windows installers carry the driver exactly when bundle is
#   true (the setup program's and the .msi's build record: driver=true), and the driver's
#   source archive, the manifest's [source] archive, is an asset exactly then, with one top
#   folder fxsound-driver-<tag>/ and at its top the two licences with the SHA-256 the manifest
#   pins; no other asset is named after fxsound; no asset is a file of the driver package, by
#   the SHA-256 the manifest pins.
# T-R2 (rev 2 section 6.4): no Linux package holds a file of the driver: no entry named fxvad*,
#   *.sys, *.cat or license.rtf.
#
# Needs sha256sum, unzip and zipinfo, 7z or 7zz (p7zip-full or 7zip) for a .msi, tar (with xz and
# zstd), dpkg-deb for a .deb and bsdtar (libarchive-tools) for a .rpm; a package whose tool is
# missing fails the check. Unpacks into a folder of its own under TMPDIR, removed at the end.
# CROSSFX_RELEASE_MANIFEST and CROSSFX_RELEASE_MARKER_FILE name a fixture's manifest and marker
# source (packaging/test-check-release-assets.sh only).
set -euo pipefail

if [[ $# -ne 4 ]]; then
    echo "usage: $0 <assets> <records> <version> <bundle>" >&2
    exit 2
fi
assets=$1
records=$2
version=$3
bundle=$4
here=$(cd "$(dirname "$0")" && pwd)
manifest=${CROSSFX_RELEASE_MANIFEST:-$here/windows/fxvad/manifest.toml}
marker_file=${CROSSFX_RELEASE_MARKER_FILE:-$here/windows/payload-checks.ps1}
status=0
fail() {
    echo "  WRONG  $*" >&2
    status=1
}
ok() {
    echo "  ok     $*"
}
# Stops the whole check, from the script or from a $(...) of it: an asset a tool could not read is
# never taken for a clean one.
die() {
    echo "  WRONG  $*" >&2
    echo "::error::the release's assets could not all be checked ($*); nothing was published" >&2
    exit 1
}

case "$bundle" in
    true | false) ;;
    *) echo "bundle is '$bundle', not true or false" >&2; exit 2 ;;
esac
[[ -d "$assets" ]] || { echo "no folder $assets" >&2; exit 2; }
[[ -d "$records" ]] || { echo "no folder $records" >&2; exit 2; }
work=$(mktemp -d "${TMPDIR:-/tmp}/check-release-assets.XXXXXX")
trap 'rm -rf -- "$work"' EXIT

# The crash-test build's marker, read from where T-B10 keeps it (payload-checks.ps1), never
# written here: this file is no place for it.
marker=$(sed -n "s/^\$CrashTestMarker = '\([A-Z_]*\)'.*/\1/p" "$marker_file" | head -1)
if [[ ${#marker} -lt 16 ]]; then
    echo "no crash-test marker in $marker_file" >&2
    exit 2
fi
# Its UTF-16LE form, as a grep -P pattern: each character followed by a NUL.
marker16=''
for ((i = 0; i < ${#marker}; i++)); do
    marker16+="${marker:i:1}\\x00"
done

# 0 when the file holds the marker in either form, 1 when not; grep's error (status 2: a file it
# cannot read, a PCRE limit) stops the check.
has_marker() {
    local rc=0
    LC_ALL=C grep -qaP -- "$marker|$marker16" "$1" || rc=$?
    case $rc in
        0 | 1) return "$rc" ;;
        *) die "grep could not scan ${1##*/} (status $rc)" ;;
    esac
}
# The files below a folder that hold the marker, one per line; grep's error stops the check.
marked_files() {
    local rc=0 out
    out=$(LC_ALL=C grep -rlaP -- "$marker|$marker16" "$1") || rc=$?
    case $rc in
        0) printf '%s\n' "$out" ;;
        1) ;;
        *) die "grep could not scan the files below $1 (status $rc)" ;;
    esac
}
# Unpacks a .zip once into a folder of its own and prints the folder. Every entry that is not a
# folder has to come out as one file: a zipinfo or unzip failure, or a count that differs (a name
# unzip skipped or merged), stops the check. Unpacking it whole never takes an entry's name for a
# pattern, as `unzip -p <zip> <name>` would ([, ?, *).
unpack_zip() {
    local zip=$1 dir listing entries files
    dir=$(mktemp -d "$work/zip.XXXXXX")
    listing=$(zipinfo -1 -- "$zip") || die "${zip##*/}: zipinfo cannot list it"
    entries=$(grep -vc '/$' <<<"$listing") || die "${zip##*/}: no file among its entries"
    unzip -qq -o "$zip" -d "$dir" || die "${zip##*/}: unzip cannot unpack it"
    files=$(find "$dir" -type f | wc -l)
    [[ "$files" -eq "$entries" ]] || die "${zip##*/}: $entries file entries, $files files unpacked"
    printf '%s\n' "$dir"
}
# Unpacks a .msi into a folder of its own and prints the folder: every stream of the package (its
# tables, the Binary table's custom action DLLs, the cabinet) under streams/, and the files of every
# embedded cabinet under cab<n>/. No cabinet, or one with no file, stops the check: CrossFX's .msi
# embeds its files (crossfx.wxs, MediaTemplate EmbedCab="yes").
unpack_msi() {
    local msi=$1 dir cab cabs=0 files sevenzip
    sevenzip=$(command -v 7z || command -v 7zz) || die "${msi##*/}: 7z or 7zz (p7zip-full or 7zip) is needed to read a .msi"
    dir=$(mktemp -d "$work/msi.XXXXXX")
    "$sevenzip" x -y -bd -bso0 -bsp0 -tCompound -o"$dir/streams" -- "$msi" > /dev/null \
        || die "${msi##*/}: 7z cannot read its streams"
    while IFS= read -r -d '' cab; do
        [[ "$(LC_ALL=C head -c 4 -- "$cab" | tr -d '\0')" == MSCF ]] || continue
        cabs=$((cabs + 1))
        "$sevenzip" x -y -bd -bso0 -bsp0 -tCab -o"$dir/cab$cabs" -- "$cab" > /dev/null \
            || die "${msi##*/}: 7z cannot unpack its cabinet ${cab##*/}"
    done < <(find "$dir/streams" -type f -print0)
    [[ $cabs -gt 0 ]] || die "${msi##*/}: no cabinet among its streams"
    files=$(find "$dir"/cab* -type f | wc -l)
    [[ $files -gt 0 ]] || die "${msi##*/}: its cabinets hold no file"
    printf '%s\n' "$dir"
}

# The manifest's [source] table and the SHA-256 of every [[file]], read from its TOML subset.
source_value() {
    awk -v key="$1" '
        /^\[/ { in_source = ($0 ~ /^\[source\]/) ; next }
        in_source && $0 ~ "^" key " *= *\"" { split($0, a, "\""); print a[2]; exit }
    ' "$manifest"
}
tag=$(source_value tag)
archive=$(source_value archive)
if [[ -z "$tag" || "$archive" != "fxsound-driver-$tag-source.zip" ]]; then
    echo "the manifest's [source] has tag '$tag' and archive '$archive'" >&2
    exit 2
fi
# role<TAB>install_as<TAB>sha256 (the placed SHA-256 for the INF) for every [[file]].
pinned=$(awk '
    function flush() {
        if (role != "") print role "\t" install_as "\t" (placed != "" ? placed : sha)
        role = ""; install_as = ""; sha = ""; placed = ""
    }
    /^\[/ { flush(); next }
    /^role *= *"/ { split($0, a, "\""); role = a[2] }
    /^install_as *= *"/ { split($0, a, "\""); install_as = a[2] }
    /^sha256 *= *"/ { split($0, a, "\""); sha = a[2] }
    /^placed_sha256 *= *"/ { split($0, a, "\""); placed = a[2] }
    END { flush() }
' "$manifest")

shopt -s nullglob
files=("$assets"/*)
if [[ ${#files[@]} -eq 0 ]]; then
    echo "no asset in $assets" >&2
    exit 1
fi
echo "Checking ${#files[@]} assets of $version (bundle = $bundle)"

# ------------------------------------------------------------------------------------ T-R10

echo 'T-R10: nothing of the crash-test or the upgrade-test build'
for word in crashtest upgradetest; do
    if [[ "$version" == *"$word"* ]]; then
        fail "the release's version $version says $word"
    fi
done
for f in "${files[@]}"; do
    name=${f##*/}
    if [[ "${name,,}" == *crashtest* || "${name,,}" == *upgradetest* ]]; then
        fail "$name: an asset of a build that is never published"
    fi
done
mapfile -t record_files < <(find "$records" -type f -name build-record.txt | sort)
windows_assets=()
for f in "${files[@]}"; do
    case "${f##*/}" in
        crossfx-*-windows-x64*) windows_assets+=("${f##*/}") ;;
    esac
done
if [[ ${#windows_assets[@]} -gt 0 && ${#record_files[@]} -eq 0 ]]; then
    fail "Windows assets (${windows_assets[*]}) without a build record"
fi
recorded_driver=''
recorded_artefacts=()
for record in "${record_files[@]}"; do
    get() { sed -n "s/^$1=//p" "$record" | head -1; }
    where=${record#"$records"/}
    [[ "$(get schema)" == 1 ]] || fail "$where: not a schema 1 build record"
    [[ "$(get crash-test)" == false ]] || fail "$where: a build given -CrashTest"
    [[ "$(get upgrade-stamp)" == false ]] || fail "$where: a build given -UpgradeStamp"
    [[ "$(get ci-variants)" == false ]] || fail "$where: a build given -CiVariants"
    [[ "$(get binary-given)" == false ]] || fail "$where: a build given -Binary (a binary it did not build)"
    [[ "$(get release-build)" == true ]] || fail "$where: a build made without CROSSFX_RELEASE_BUILD=1"
    [[ "$(get t-b10-stage)" == passed ]] || fail "$where: T-B10's scan of the stage is '$(get t-b10-stage)', not passed"
    # A build outside a git checkout records sha=unknown (build-windows.ps1 outside CI); only a
    # build of a named commit is published.
    [[ "$(get sha)" =~ ^[0-9a-f]{40}([0-9a-f]{24})?$ ]] \
        || fail "$where: the build is of no named commit (sha is '$(get sha)')"
    for key in tree-version app-version file-version; do
        [[ "$(get "$key")" == "$version" ]] || fail "$where: $key is '$(get "$key")', not $version"
    done
    case "$(get edition)" in
        installers)
            recorded_driver=$(get driver)
            [[ "$(get apo)" == included ]] || fail "$where: edition installers with apo='$(get apo)', not included (T-R11)"
            ;;
        lite)
            [[ "$(get apo)" == absent ]] || fail "$where: edition lite with apo='$(get apo)', not absent (T-R11)"
            ;;
    esac
    if [[ "$(get edition)" == installers ]]; then
        recorded_driver=$(get driver)
    fi
    record_msi=false
    while IFS= read -r artefact; do
        recorded_artefacts+=("$artefact")
        [[ "$artefact" == *.msi ]] && record_msi=true
    done < <(sed -n 's/^artefact=//p' "$record")
    if $record_msi; then
        [[ "$(get admin-image-checks)" == passed ]] \
            || fail "$where: a .msi whose administrative image was not checked (admin-image-checks is '$(get admin-image-checks)'; T-B3, T-B9, T-B10)"
    fi
    ok "$where: $(get edition), driver=$(get driver), commit $(get sha), no -CrashTest, no -UpgradeStamp, $version"
done
for name in "${windows_assets[@]}"; do
    found=false
    for artefact in "${recorded_artefacts[@]}"; do
        [[ "$artefact" == "$name" ]] && found=true
    done
    $found || fail "$name is in no build record"
done

for f in "${files[@]}"; do
    if has_marker "$f"; then
        fail "${f##*/} holds the crash-test build's marker"
    fi
done
ok "the bytes of ${#files[@]} assets: none holds the marker"
# Every .zip and every .msi unpacked once; the folders serve T-R8, O9 and T-R11 below as well.
declare -A unpacked=()
declare -A apo_hashes=()
for f in "${files[@]}"; do
    case "$f" in
        *.zip) dir=$(unpack_zip "$f") ;;
        *.msi) dir=$(unpack_msi "$f") ;;
        *) continue ;;
    esac
    unpacked[$f]=$dir
    count=$(find "$dir" -type f | wc -l)
    hits=$(marked_files "$dir")
    if [[ -n "$hits" ]]; then
        while IFS= read -r hit; do
            fail "${f##*/}: ${hit#"$dir"/} holds the crash-test build's marker"
        done <<<"$hits"
    else
        ok "${f##*/}: $count files unpacked, none the crash-test build's"
    fi
    case "$f" in
        *.msi)
            cabhas_help=false
            cabhas_dll=false
            while IFS= read -r -d '' cabfile; do
                case "${cabfile##*/}" in
                    CrossFxApoSetup|crossfx-apo-setup.exe) cabhas_help=true ;;
                    CrossFxApoDll|crossfx_apo.dll|crossfx_apo.dll.new) cabhas_dll=true ;;
                esac
            done < <(find "$dir"/cab* -type f -print0 2>/dev/null)
            if $cabhas_help && $cabhas_dll; then
                ok "${f##*/}: its cabinet carries crossfx-apo-setup.exe and crossfx_apo.dll.new"
                while IFS= read -r -d '' apofile; do
                    case "${apofile##*/}" in
                        CrossFxApoSetup|crossfx-apo-setup.exe)
                            apo_hashes[$(sha256sum < "$apofile" | cut -d' ' -f1)]='crossfx-apo-setup.exe'
                            ;;
                        CrossFxApoDll|crossfx_apo.dll|crossfx_apo.dll.new)
                            apo_hashes[$(sha256sum < "$apofile" | cut -d' ' -f1)]='crossfx_apo.dll'
                            ;;
                    esac
                done < <(find "$dir"/cab* -type f -print0 2>/dev/null)
            else
                fail "${f##*/}: its cabinet carries no APO files (helper: $cabhas_help, DLL: $cabhas_dll; T-R11)"
            fi
            ;;
    esac
done

# ------------------------------------------------------------------------------------- T-R8

echo "T-R8: the driver's source archive with exactly the driver-bearing installers"
if [[ ${#windows_assets[@]} -gt 0 ]]; then
    installers=false
    for name in "${windows_assets[@]}"; do
        [[ "$name" == *-setup.exe || "$name" == *.msi ]] && installers=true
    done
    if $installers; then
        [[ "$recorded_driver" == "$bundle" ]] \
            || fail "the installers' build record says driver=${recorded_driver:-none}; the manifest says bundle = $bundle"
    fi
fi
have_archive=false
[[ -f "$assets/$archive" ]] && have_archive=true
if [[ "$bundle" == true ]]; then
    if $have_archive; then
        dir=${unpacked[$assets/$archive]}
        top=$(find "$dir" -mindepth 1 -maxdepth 1 -printf '%f\n' | sort)
        [[ "$top" == "fxsound-driver-$tag" ]] || fail "$archive's top folders are: $(tr '\n' ' ' <<<"$top")"
        while IFS=$'\t' read -r role install_as sha; do
            [[ "$role" == licence ]] || continue
            leaf=${install_as##*/}
            if [[ -f "$dir/fxsound-driver-$tag/$leaf" ]]; then
                got=$(sha256sum < "$dir/fxsound-driver-$tag/$leaf" | cut -d' ' -f1)
                [[ "$got" == "$sha" ]] || fail "$archive: $leaf is $got, not the pinned $sha"
            else
                fail "$archive: no fxsound-driver-$tag/$leaf"
            fi
        done <<<"$pinned"
        ok "$archive: one top folder fxsound-driver-$tag/, the licences the manifest pins"
    else
        fail "bundle = true and no $archive among the assets"
    fi
else
    $have_archive && fail "bundle = false and $archive among the assets"
    ok "bundle = false: no driver in the installers, no source archive"
fi
for f in "${files[@]}"; do
    name=${f##*/}
    [[ "$name" == "$archive" ]] && continue
    [[ "${name,,}" == *fxsound* || "${name,,}" == *fxvad* ]] && fail "$name: an asset named after FxSound or its driver"
    [[ "${name,,}" == *crossfx_apo* || "${name,,}" == *crossfx-apo-setup* ]] && fail "$name: an asset named after an APO file"
done
mapfile -t package_sums < <(awk -F'\t' '$1 == "inf" || $1 == "sys" || $1 == "cat" { if ($3 != "") print $3 }' <<<"$pinned")
for f in "${files[@]}"; do
    sum=$(sha256sum -- "$f" | cut -d' ' -f1)
    for pin in "${package_sums[@]}"; do
        [[ "$sum" == "$pin" ]] && fail "${f##*/} is a file of the driver package ($pin)"
    done
done
ok "no other asset is the driver's or named after it (${#package_sums[@]} pinned package hashes)"
# O9: publicly the package exists only inside the two installers. A .zip other than the source
# archive (the portable .zip) holds no file of the driver package (by name or by pinned SHA-256),
# no license.rtf and neither the driver helper, the .msi's custom action DLL nor any APO file
# (T-B4 at the build; T-R11 for the APO). The AGPL licence is not matched by its SHA-256: a plain
# GNU licence text may well be CrossFX's own.
zip_driver_entry='(^|/)(fxvad[^/]*|[^/]*\.sys|[^/]*\.cat|license\.rtf|crossfx-driver-setup\.exe|crossfx_msi_actions\.dll|crossfx-apo-setup\.exe|crossfx_apo\.dll(\.new|\.old)?)$'
for f in "${files[@]}"; do
    name=${f##*/}
    [[ "$f" == *.zip && "$name" != "$archive" ]] || continue
    dir=${unpacked[$f]}
    entries=$(cd "$dir" && find . -type f | sed 's|^\./||' | sort)
    hits=$(grep -iE "$zip_driver_entry" <<<"$entries" || true)
    [[ -z "$hits" ]] || fail "$name holds driver, APO or driver-setup files: $(tr '\n' ' ' <<<"$hits")"
    sums=$(cd "$dir" && find . -type f -print0 | xargs -0 -r sha256sum --) \
        || die "$name: sha256sum cannot read its unpacked files"
    while read -r sum entry; do
        for pin in "${package_sums[@]}"; do
            [[ "$sum" == "$pin" ]] && fail "$name: ${entry#./} is a file of the driver package ($pin)"
        done
        if [[ -n "${apo_hashes[$sum]:-}" ]]; then
            fail "$name: ${entry#./} has the APO file bytes of ${apo_hashes[$sum]} (T-R11)"
        fi
    done <<<"$sums"
    ok "$name: no driver file, licence, helper, custom action DLL or APO file among its $(wc -l <<<"$entries") files"
done

# ------------------------------------------------------------------------------------- T-R2

echo 'T-R2: no Linux package holds a file of the driver or the APO'
driver_entry='(^|/)(fxvad[^/]*|[^/]*\.sys|[^/]*\.cat|license\.rtf|crossfx-apo-setup\.exe|crossfx_apo\.dll(\.new|\.old)?)$'
list_entries() {
    case "$1" in
        *.deb) dpkg-deb -c -- "$1" | awk '{ print $NF }' ;;
        *.rpm) bsdtar -tf "$1" ;;
        *.pkg.tar.zst) tar --zstd -tf "$1" ;;
        *.tar.gz) tar -tzf "$1" ;;
        *.tar.xz) tar -tJf "$1" ;;
        *) return 3 ;;
    esac
}
linux=0
for f in "${files[@]}"; do
    name=${f##*/}
    case "$name" in
        *.deb | *.rpm | *.pkg.tar.zst | *.tar.gz | *.tar.xz) ;;
        *) continue ;;
    esac
    linux=$((linux + 1))
    if ! listing=$(list_entries "$f"); then
        fail "$name: its entries cannot be listed"
        continue
    fi
    hits=$(grep -iE "$driver_entry" <<<"$listing" || true)
    if [[ -n "$hits" ]]; then
        fail "$name holds driver or APO files: $(tr '\n' ' ' <<<"$hits")"
    else
        ok "$name: $(wc -l <<<"$listing") entries, no driver or APO file"
    fi
done
ok "$linux Linux packages and archives listed"

if [[ $status -ne 0 ]]; then
    echo "::error::the release's assets fail T-R2, T-R8 or T-R10 (the WRONG lines above); nothing was published"
fi
exit "$status"
