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
#   build given -CrashTest or -UpgradeStamp, or made without CROSSFX_RELEASE_BUILD=1; and T-B10's
#   marker scan again, on the bytes of every asset (ASCII and UTF-16LE) and on every entry of
#   every .zip. The setup program and the .msi are compressed: what they hold was scanned by the
#   windows-installers job (T-B10 on the checked stage and on the .msi's administrative image,
#   T-B9), whose build record says so.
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
# Needs sha256sum, unzip, tar (with xz and zstd), dpkg-deb for a .deb and bsdtar
# (libarchive-tools) for a .rpm; a package whose tool is missing fails the check.
# CROSSFX_RELEASE_MANIFEST and CROSSFX_RELEASE_MARKER_FILE name a fixture's manifest and marker
# source (the local test of this script only).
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

case "$bundle" in
    true | false) ;;
    *) echo "bundle is '$bundle', not true or false" >&2; exit 2 ;;
esac
[[ -d "$assets" ]] || { echo "no folder $assets" >&2; exit 2; }
[[ -d "$records" ]] || { echo "no folder $records" >&2; exit 2; }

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
    [[ "$(get release-build)" == true ]] || fail "$where: a build made without CROSSFX_RELEASE_BUILD=1"
    for key in tree-version app-version file-version; do
        [[ "$(get "$key")" == "$version" ]] || fail "$where: $key is '$(get "$key")', not $version"
    done
    if [[ "$(get edition)" == installers ]]; then
        recorded_driver=$(get driver)
    fi
    while IFS= read -r artefact; do
        recorded_artefacts+=("$artefact")
    done < <(sed -n 's/^artefact=//p' "$record")
    ok "$where: $(get edition), driver=$(get driver), no -CrashTest, no -UpgradeStamp, $version"
done
for name in "${windows_assets[@]}"; do
    found=false
    for artefact in "${recorded_artefacts[@]}"; do
        [[ "$artefact" == "$name" ]] && found=true
    done
    $found || fail "$name is in no build record"
done

scan_bytes() {
    # 0 when the file holds the marker in either form.
    LC_ALL=C grep -qaP -- "$marker|$marker16" "$1"
}
for f in "${files[@]}"; do
    if scan_bytes "$f"; then
        fail "${f##*/} holds the crash-test build's marker"
    fi
done
for f in "${files[@]}"; do
    [[ "$f" == *.zip ]] || continue
    entries=0
    while IFS= read -r entry; do
        [[ "$entry" == */ ]] && continue
        entries=$((entries + 1))
        # grep -c reads the whole entry: an early exit (grep -q) would end unzip with SIGPIPE, which
        # pipefail would take for no hit.
        hits=$(unzip -p -- "$f" "$entry" | LC_ALL=C grep -caP -- "$marker|$marker16" || true)
        if [[ "${hits:-0}" -gt 0 ]]; then
            fail "${f##*/}: $entry holds the crash-test build's marker"
        fi
    done < <(zipinfo -1 -- "$f")
    ok "${f##*/}: $entries entries, none the crash-test build's"
done
ok "the bytes of ${#files[@]} assets: none holds the marker"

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
        top=$(zipinfo -1 -- "$assets/$archive" | cut -d/ -f1 | sort -u)
        [[ "$top" == "fxsound-driver-$tag" ]] || fail "$archive's top folders are: $(tr '\n' ' ' <<<"$top")"
        while IFS=$'\t' read -r role install_as sha; do
            [[ "$role" == licence ]] || continue
            leaf=${install_as##*/}
            got=$(unzip -p -- "$assets/$archive" "fxsound-driver-$tag/$leaf" | sha256sum | cut -d' ' -f1)
            [[ "$got" == "$sha" ]] || fail "$archive: $leaf is $got, not the pinned $sha"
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
# no license.rtf and neither the helper nor the .msi's custom action DLL (T-B4 at the build). The
# AGPL licence is not matched by its SHA-256: a plain GNU licence text may well be CrossFX's own.
zip_driver_entry='(^|/)(fxvad[^/]*|[^/]*\.sys|[^/]*\.cat|license\.rtf|crossfx-driver-setup\.exe|crossfx_msi_actions\.dll)$'
for f in "${files[@]}"; do
    name=${f##*/}
    [[ "$f" == *.zip && "$name" != "$archive" ]] || continue
    hits=$(zipinfo -1 -- "$f" | grep -iE "$zip_driver_entry" || true)
    [[ -z "$hits" ]] || fail "$name holds driver or driver-setup files: $(tr '\n' ' ' <<<"$hits")"
    while IFS= read -r entry; do
        [[ "$entry" == */ ]] && continue
        sum=$(unzip -p -- "$f" "$entry" | sha256sum | cut -d' ' -f1)
        for pin in "${package_sums[@]}"; do
            [[ "$sum" == "$pin" ]] && fail "$name: $entry is a file of the driver package ($pin)"
        done
    done < <(zipinfo -1 -- "$f")
    ok "$name: no driver file, licence, helper or custom action DLL among its entries"
done

# ------------------------------------------------------------------------------------- T-R2

echo 'T-R2: no Linux package holds a file of the driver'
driver_entry='(^|/)(fxvad[^/]*|[^/]*\.sys|[^/]*\.cat|license\.rtf)$'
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
        fail "$name holds driver files: $(tr '\n' ' ' <<<"$hits")"
    else
        ok "$name: $(wc -l <<<"$listing") entries, no driver file"
    fi
done
ok "$linux Linux packages and archives listed"

if [[ $status -ne 0 ]]; then
    echo "::error::the release's assets fail T-R2, T-R8 or T-R10 (the WRONG lines above); nothing was published"
fi
exit "$status"
