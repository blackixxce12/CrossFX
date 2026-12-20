#!/usr/bin/env bash
# The fixture test of packaging/check-release-assets.sh, the publish job's last gate (T-R2, T-R8's
# asset half, T-R10, O9), and of packaging/manifest-bundle.sh: made-up assets, build records and a
# made-up driver manifest, each case passing or failing as it must. Made-up bytes only: no driver
# file, no package, nothing installed or run but the two scripts.
#
# Usage, from the repository: bash packaging/test-check-release-assets.sh
# ci.yml's workflows job runs it on Ubuntu; it also runs under Git Bash on Windows. Needs unzip,
# zipinfo, tar and sha256sum, and zip (else Windows PowerShell) to write the zips. With 7z on PATH,
# CROSSFX_TEST_MSI may name a real built .msi without the marker (a local build's dist\*.msi), which
# the check must then unpack and pass; without it the .msi cases are the refusals only.
# Writes below CROSSFX_TEST_DIR (default target/release-assets-fixture), which it empties first.
set -u
root=$(cd "$(dirname "$0")/.." && pwd)
script="$root/packaging/check-release-assets.sh"
bundle_script="$root/packaging/manifest-bundle.sh"
base=${CROSSFX_TEST_DIR:-$root/target/release-assets-fixture}
rm -rf "$base"
mkdir -p "$base/tmp"
export TMPDIR="$base/tmp"
marker=$(sed -n "s/^\$CrashTestMarker = '\([A-Z_]*\)'.*/\1/p" "$root/packaging/windows/payload-checks.ps1" | head -1)
if [[ ${#marker} -lt 16 ]]; then
    echo "no crash-test marker in payload-checks.ps1" >&2
    exit 2
fi
pass=0
failn=0
real_grep=$(command -v grep)

# A zip of name/file pairs. With zip: the files laid out in a folder of their own and zipped from
# there; else .NET's ZipArchive through Windows PowerShell (forward-slash entry names).
mkzip() {
    local out=$1
    shift
    if command -v zip > /dev/null; then
        local stage
        stage=$(mktemp -d "$base/tmp/zip-stage.XXXXXX")
        while [[ $# -gt 0 ]]; do
            mkdir -p "$stage/$(dirname -- "$1")"
            cp -- "$2" "$stage/$1"
            shift 2
        done
        (cd "$stage" && zip -qrX "$out" .) || { echo "zip failed for $out" >&2; exit 2; }
        rm -rf "$stage"
    else
        local ps
        ps="Add-Type -AssemblyName System.IO.Compression; \$s=[IO.File]::Open('$(cygpath -w "$out")','Create'); \$z=New-Object IO.Compression.ZipArchive(\$s,'Create'); "
        while [[ $# -gt 0 ]]; do
            ps+="\$e=\$z.CreateEntry('$1'); \$w=\$e.Open(); \$b=[IO.File]::ReadAllBytes('$(cygpath -w "$2")'); \$w.Write(\$b,0,\$b.Length); \$w.Dispose(); "
            shift 2
        done
        ps+="\$z.Dispose(); \$s.Dispose()"
        powershell.exe -NoProfile -Command "$ps" || { echo "PowerShell's zip failed for $out" >&2; exit 2; }
    fi
}

lic1="$base/LICENSE"
printf 'made-up licence one\n' > "$lic1"
lic2="$base/license.rtf"
printf 'made-up licence two\n' > "$lic2"
plain="$base/plain.bin"
printf 'plain bytes\n' > "$plain"
sha1=$(sha256sum "$lic1" | cut -d' ' -f1)
sha2=$(sha256sum "$lic2" | cut -d' ' -f1)
fixman="$base/manifest.toml"
cat > "$fixman" << EOT
bundle = false
[source]
repository = "https://github.com/fxsound2/fxsound-driver"
tag = "v14.1.0.0"
commit = "2771cd2836a9dd8a3948bba9e0ecf02a8370c52c"
fork = ""
archive = "fxsound-driver-v14.1.0.0-source.zip"
[[file]]
role = "inf"
install_as = "drivers/fxvad/x64/fxvad.inf"
sha256 = "aaaa"
placed_sha256 = "$(printf 'inf\n' | sha256sum | cut -d' ' -f1)"
[[file]]
role = "sys"
install_as = "drivers/fxvad/x64/fxvad.sys"
sha256 = "$(printf 'sys\n' | sha256sum | cut -d' ' -f1)"
[[file]]
role = "licence"
install_as = "drivers/fxvad/LICENSE"
sha256 = "$sha1"
[[file]]
role = "licence"
install_as = "drivers/fxvad/license.rtf"
sha256 = "$sha2"
EOT
export CROSSFX_RELEASE_MANIFEST="$fixman"
v=1.0.0
lite_record=records/windows-build-record-lite/windows-package/build-record.txt
inst_record=records/windows-build-record-installers/windows-package/build-record.txt

# A build record as build-windows.ps1 writes it for a release build.
record() { # file edition driver artefacts...
    local file=$1 edition=$2 driver=$3
    shift 3
    mkdir -p "$(dirname -- "$file")"
    {
        echo schema=1
        echo "edition=$edition"
        echo "driver=$driver"
        if [[ "$edition" == installers ]]; then echo apo=included; else echo apo=absent; fi
        echo ci-variants=false
        echo upgrade-stamp=false
        echo crash-test=false
        echo binary-given=false
        echo "tree-version=$v"
        echo "app-version=$v"
        echo "file-version=$v"
        echo release-build=true
        echo event=push
        echo dispatched-ref=refs/tags/v$v
        echo "sha=$(printf '1%.0s' {1..40})"
        echo "dispatched-at=$(printf '2%.0s' {1..40})"
        echo t-b10-stage=passed
        if [[ "$edition" == installers ]]; then
            echo admin-image-checks=passed
        else
            echo admin-image-checks=not-run
        fi
        for a in "$@"; do echo "artefact=$a"; done
    } > "$file"
}

# A good release without the driver: the setup program, the portable .zip and a tarball (a .msi
# only where 7z and a real one are at hand: made-up bytes are no .msi); two records.
make_good() {
    local d=$1
    rm -rf "$d"
    mkdir -p "$d/assets" "$d/records"
    printf 'setup bytes\n' > "$d/assets/crossfx-$v-windows-x64-setup.exe"
    mkzip "$d/assets/crossfx-$v-windows-x64.zip" "crossfx-$v-windows-x64/crossfx.exe" "$plain" "crossfx-$v-windows-x64/README.txt" "$plain"
    mkdir -p "$d/tree/crossfx-$v/bin"
    cp "$plain" "$d/tree/crossfx-$v/bin/crossfx"
    tar -C "$d/tree" -czf "$d/assets/crossfx-$v-x86_64.tar.gz" "crossfx-$v"
    record "$d/$lite_record" lite false "crossfx-$v-windows-x64.zip"
    record "$d/$inst_record" installers false "crossfx-$v-windows-x64-setup.exe" "crossfx-$v-windows-x64.msi"
}
set_key() { # dir record key value
    sed -i "s/^$3=.*/$3=$4/" "$1/$2"
}
with_driver() {
    set_key "$1" "$inst_record" driver true
}
source_zip() { # dir name/file pairs...
    local d=$1
    shift
    mkzip "$d/assets/fxsound-driver-v14.1.0.0-source.zip" "$@"
}

expect() { # name expected-exit dir bundle [version]
    local name=$1 want=$2 d=$3 bundle=$4 ver=${5:-$v} out code
    out=$(bash "$script" "$d/assets" "$d/records" "$ver" "$bundle" 2>&1)
    code=$?
    if [[ ($want == 0 && $code == 0) || ($want != 0 && $code != 0) ]]; then
        pass=$((pass + 1))
        echo "PASS $name (exit $code)"
    else
        failn=$((failn + 1))
        echo "FAIL $name (exit $code, wanted $want)"
        echo "$out"
    fi
    if [[ -n "${SHOW:-}" ]]; then echo "$out"; fi
    # Whatever the outcome, the check leaves no folder of its own behind in TMPDIR.
    if compgen -G "$TMPDIR/check-release-assets.*" > /dev/null; then
        failn=$((failn + 1))
        echo "FAIL $name: left $(echo "$TMPDIR"/check-release-assets.*)"
        rm -rf "$TMPDIR"/check-release-assets.*
    fi
}
# The same, with a shim folder first on PATH (a tool made to fail).
expect_shimmed() { # name shim-dir dir bundle
    local saved=$PATH
    PATH="$2:$PATH"
    expect "$1" 1 "$3" "$4"
    PATH=$saved
}
shim() { # dir tool body
    mkdir -p "$1"
    printf '#!/usr/bin/env bash\n%s\n' "$3" > "$1/$2"
    chmod +x "$1/$2"
}

m16=''
for ((i = 0; i < ${#marker}; i++)); do m16+="${marker:i:1}\\x00"; done

# ---- a good release and T-R10's names, stamps and records

d="$base/good"; make_good "$d"; SHOW=1 expect 'a good release without the driver' 0 "$d" false
d="$base/crashname"; make_good "$d"; cp "$plain" "$d/assets/crossfx-$v-crashtest-windows-x64-setup.exe"; expect 'an asset named crashtest' 1 "$d" false
d="$base/upgname"; make_good "$d"; mv "$d/assets/crossfx-$v-windows-x64-setup.exe" "$d/assets/crossfx-1.0.1-upgradetest-windows-x64-setup.exe"; expect 'an asset named upgradetest' 1 "$d" false
d="$base/vers"; make_good "$d"; expect 'a -crashtest version' 1 "$d" false "$v-crashtest"
for key in crash-test upgrade-stamp ci-variants binary-given; do
    d="$base/rec-$key"; make_good "$d"; set_key "$d" "$inst_record" "$key" true; expect "a record with $key=true" 1 "$d" false
done
d="$base/rec-norel"; make_good "$d"; set_key "$d" "$lite_record" release-build false; expect 'a record without CROSSFX_RELEASE_BUILD=1' 1 "$d" false
d="$base/rec-none"; make_good "$d"; rm -rf "${d:?}/records"/*; expect 'Windows assets without records' 1 "$d" false
d="$base/rec-missing"; make_good "$d"; sed -i '/^artefact=.*setup\.exe$/d' "$d/$inst_record"; expect 'a Windows asset in no record' 1 "$d" false
d="$base/rec-tb10"; make_good "$d"; sed -i '/^t-b10-stage=/d' "$d/$lite_record"; expect 'a record without t-b10-stage=passed' 1 "$d" false
d="$base/rec-image"; make_good "$d"; set_key "$d" "$inst_record" admin-image-checks not-run; expect 'a record of a .msi whose administrative image was not checked' 1 "$d" false
d="$base/rec-image-lite"; make_good "$d"; SHOW='' expect 'admin-image-checks=not-run where no .msi is listed' 0 "$d" false
d="$base/rec-version"; make_good "$d"; set_key "$d" "$lite_record" app-version 1.0.1; expect 'a record of another version' 1 "$d" false
d="$base/rec-sha-unknown"; make_good "$d"; set_key "$d" "$lite_record" sha unknown; expect 'a record of a build outside a git checkout (sha=unknown)' 1 "$d" false
d="$base/rec-sha-short"; make_good "$d"; set_key "$d" "$inst_record" sha 241e7be; expect 'a record whose sha= is not a full commit' 1 "$d" false
d="$base/rec-sha-gone"; make_good "$d"; sed -i '/^sha=/d' "$d/$lite_record"; expect 'a record without sha=' 1 "$d" false
d="$base/rec-apo-lite"; make_good "$d"; set_key "$d" "$lite_record" apo included; expect 'a lite record saying apo=included' 1 "$d" false
d="$base/rec-apo-inst"; make_good "$d"; set_key "$d" "$inst_record" apo absent; expect 'an installers record saying apo=absent' 1 "$d" false
d="$base/rec-apo-missing"; make_good "$d"; sed -i '/^apo=/d' "$d/$inst_record"; expect 'an installers record without apo=' 1 "$d" false

# ---- T-R10's marker scan

d="$base/m-ascii"; make_good "$d"; printf 'x%sy' "$marker" > "$d/m.bin"; rm "$d/assets/crossfx-$v-windows-x64.zip"
mkzip "$d/assets/crossfx-$v-windows-x64.zip" "crossfx-$v-windows-x64/crossfx.exe" "$d/m.bin"; expect 'the marker (ASCII) in a .zip entry' 1 "$d" false
d="$base/m-utf16"; make_good "$d"; printf "ab$m16" > "$d/assets/crossfx-$v-windows-x64-setup.exe"; expect 'the marker (UTF-16LE) in an asset' 1 "$d" false
d="$base/m-utf16-zip"; make_good "$d"; printf "ab$m16" > "$d/m16.bin"; rm "$d/assets/crossfx-$v-windows-x64.zip"
mkzip "$d/assets/crossfx-$v-windows-x64.zip" "crossfx-$v-windows-x64/crossfx.exe" "$d/m16.bin"; expect 'the marker (UTF-16LE) in a .zip entry (compressed)' 1 "$d" false
# Entry names unzip would take for patterns (pc3): the marker found all the same, and a clean one
# passes rather than stopping the script.
d="$base/m-bracket"; make_good "$d"; printf 'x%sy' "$marker" > "$d/m.bin"; rm "$d/assets/crossfx-$v-windows-x64.zip"
mkzip "$d/assets/crossfx-$v-windows-x64.zip" "crossfx-$v-windows-x64/crossfx.exe" "$plain" "crossfx-$v-windows-x64/presets/a[1].fac" "$d/m.bin"
expect 'the marker in a .zip entry named a[1].fac' 1 "$d" false
d="$base/bracket-clean"; make_good "$d"; rm "$d/assets/crossfx-$v-windows-x64.zip"
mkzip "$d/assets/crossfx-$v-windows-x64.zip" "crossfx-$v-windows-x64/crossfx.exe" "$plain" "crossfx-$v-windows-x64/presets/a[1]*?.fac" "$lic1"
expect 'a clean .zip entry named a[1]*?.fac' 0 "$d" false

# ---- a tool that fails never passes an asset (pa2, pb5, pc3)

d="$base/zip-damaged"; make_good "$d"; printf 'PK\003\004 not a zip' > "$d/assets/crossfx-$v-windows-x64.zip"; expect 'a damaged .zip' 1 "$d" false
d="$base/zip-empty"; make_good "$d"; rm "$d/assets/crossfx-$v-windows-x64.zip"; mkdir -p "$d/empty/crossfx-$v-windows-x64"
if command -v zip > /dev/null; then
    (cd "$d/empty" && zip -qrX "$d/assets/crossfx-$v-windows-x64.zip" .)
else
    powershell.exe -NoProfile -Command "Add-Type -AssemblyName System.IO.Compression; \$s=[IO.File]::Open('$(cygpath -w "$d/assets/crossfx-$v-windows-x64.zip")','Create'); \$z=New-Object IO.Compression.ZipArchive(\$s,'Create'); [void]\$z.CreateEntry('crossfx-$v-windows-x64/'); \$z.Dispose(); \$s.Dispose()"
fi
expect 'a .zip with no file in it' 1 "$d" false
d="$base/tool-grep"; make_good "$d"
shim "$base/shim-grep" grep "for a in \"\$@\"; do case \"\$a\" in -qaP | -rlaP) exit 2 ;; esac; done; exec '$real_grep' \"\$@\""
expect_shimmed 'grep failing with status 2 on the scan' "$base/shim-grep" "$d" false
shim "$base/shim-grep-r" grep "for a in \"\$@\"; do case \"\$a\" in -rlaP) exit 2 ;; esac; done; exec '$real_grep' \"\$@\""
expect_shimmed 'grep failing with status 2 on the unpacked files only' "$base/shim-grep-r" "$d" false
shim "$base/shim-zipinfo" zipinfo 'exit 9'
expect_shimmed 'zipinfo failing' "$base/shim-zipinfo" "$d" false
shim "$base/shim-unzip" unzip 'exit 9'
expect_shimmed 'unzip failing' "$base/shim-unzip" "$d" false

# ---- the .msi (7z)

d="$base/msi-fake"; make_good "$d"; printf 'msi bytes\n' > "$d/assets/crossfx-$v-windows-x64.msi"
expect 'a .msi 7z cannot read (or no 7z at all)' 1 "$d" false
if command -v 7z > /dev/null && [[ -n "${CROSSFX_TEST_MSI:-}" ]]; then
    d="$base/msi-real"; make_good "$d"; cp -- "$CROSSFX_TEST_MSI" "$d/assets/crossfx-$v-windows-x64.msi"
    SHOW=1 expect 'a real .msi: its streams and its cabinet unpacked and scanned' 0 "$d" false
    shim "$base/shim-7z" 7z 'exit 2'
    expect_shimmed '7z failing on a real .msi' "$base/shim-7z" "$d" false
else
    echo "skip a real .msi (7z on PATH and CROSSFX_TEST_MSI needed)"
fi

# ---- T-R8: the source archive with exactly the driver-bearing installers

src_good=("fxsound-driver-v14.1.0.0/LICENSE" "$lic1" "fxsound-driver-v14.1.0.0/license.rtf" "$lic2" "fxsound-driver-v14.1.0.0/src/a.c" "$plain")
d="$base/bundle-noarch"; make_good "$d"; with_driver "$d"; expect 'bundle = true without the source archive' 1 "$d" true
d="$base/bundle-ok"; make_good "$d"; with_driver "$d"; source_zip "$d" "${src_good[@]}"; SHOW=1 expect 'bundle = true with the archive and driver=true' 0 "$d" true
d="$base/bundle-norec"; make_good "$d"; source_zip "$d" "${src_good[@]}"; expect 'bundle = true, the record says driver=false' 1 "$d" true
d="$base/bundle-badlic"; make_good "$d"; with_driver "$d"; source_zip "$d" "fxsound-driver-v14.1.0.0/LICENSE" "$plain" "fxsound-driver-v14.1.0.0/license.rtf" "$lic2"
expect 'the archive with a licence other than the pinned one' 1 "$d" true
d="$base/bundle-nolic"; make_good "$d"; with_driver "$d"; source_zip "$d" "fxsound-driver-v14.1.0.0/LICENSE" "$lic1"
expect 'the archive without one of the licences' 1 "$d" true
d="$base/bundle-top"; make_good "$d"; with_driver "$d"; source_zip "$d" "${src_good[@]}" "other/x" "$plain"; expect 'the archive with a second top folder' 1 "$d" true
d="$base/nobundle-arch"; make_good "$d"; source_zip "$d" "fxsound-driver-v14.1.0.0/LICENSE" "$lic1"; expect 'bundle = false with the source archive' 1 "$d" false
d="$base/fxname"; make_good "$d"; cp "$plain" "$d/assets/fxsound-extra.bin"; expect 'an asset named after fxsound' 1 "$d" false
d="$base/sysbytes"; make_good "$d"; printf 'sys\n' > "$d/assets/crossfx-$v-notes.bin"; expect 'an asset that is the pinned .sys' 1 "$d" false

# ---- T-R2

d="$base/tr2"; make_good "$d"; mkdir -p "$d/tree/crossfx-$v/share/drivers"; printf 'x' > "$d/tree/crossfx-$v/share/drivers/fxvad.sys"
tar -C "$d/tree" -czf "$d/assets/crossfx-$v-x86_64.tar.gz" "crossfx-$v"; expect 'T-R2: a Linux tarball holding fxvad.sys' 1 "$d" false
d="$base/tr2-unlistable"; make_good "$d"; printf 'not a tarball' > "$d/assets/crossfx-$v-x86_64.tar.gz"; expect 'T-R2: a package that cannot be listed' 1 "$d" false
d="$base/tr2-apo"; make_good "$d"; mkdir -p "$d/tree/crossfx-$v/bin"; printf 'apo' > "$d/tree/crossfx-$v/bin/crossfx_apo.dll"
tar -C "$d/tree" -czf "$d/assets/crossfx-$v-x86_64.tar.gz" "crossfx-$v"; expect 'T-R2: a Linux tarball holding crossfx_apo.dll' 1 "$d" false
d="$base/tr2-helper"; make_good "$d"; mkdir -p "$d/tree/crossfx-$v/bin"; printf 'helper' > "$d/tree/crossfx-$v/bin/crossfx-apo-setup.exe"
tar -C "$d/tree" -czf "$d/assets/crossfx-$v-x86_64.tar.gz" "crossfx-$v"; expect 'T-R2: a Linux tarball holding crossfx-apo-setup.exe' 1 "$d" false

# ---- O9: the portable .zip holds no driver file, licence .rtf, helper or custom action DLL

for bad in drivers/fxvad/x64/fxvad.inf drivers/fxvad/x64/fxvadntamd64.cat x/oem.sys license.rtf crossfx-driver-setup.exe crossfx_msi_actions.dll crossfx-apo-setup.exe crossfx_apo.dll crossfx_apo.dll.new; do
    d="$base/zip-$(tr '/.' '__' <<< "$bad")"; make_good "$d"; rm "$d/assets/crossfx-$v-windows-x64.zip"
    mkzip "$d/assets/crossfx-$v-windows-x64.zip" "crossfx-$v-windows-x64/crossfx.exe" "$plain" "crossfx-$v-windows-x64/$bad" "$plain"
    expect "O9: the portable .zip holding $bad" 1 "$d" false
done
d="$base/zip-sysbytes"; make_good "$d"; rm "$d/assets/crossfx-$v-windows-x64.zip"; printf 'sys\n' > "$d/s.bin"
mkzip "$d/assets/crossfx-$v-windows-x64.zip" "crossfx-$v-windows-x64/crossfx.exe" "$plain" "crossfx-$v-windows-x64/renamed.bin" "$d/s.bin"
expect 'O9: the portable .zip holding the pinned .sys under another name' 1 "$d" false

# ---- manifest-bundle.sh: the rule payload-checks.ps1's Get-ManifestBundle holds to (pa3)

bundle_case() { # name expected-output manifest-body
    local out
    printf 'schema = 1\n%s\n[source]\ntag = "x"\nbundle = false\n' "$3" > "$base/bundle.toml"
    out=$(bash "$bundle_script" "$base/bundle.toml" 2> /dev/null) || out=error
    if [[ "$out" == "$2" ]]; then
        pass=$((pass + 1))
        echo "PASS manifest-bundle.sh: $1 -> $out"
    else
        failn=$((failn + 1))
        echo "FAIL manifest-bundle.sh: $1 -> $out, wanted $2"
    fi
}
bundle_case 'a comment after the value' true 'bundle = true  # gate passed 2026-12-08'
bundle_case 'no spaces, indented' false '  bundle=false'
bundle_case 'a comment right after the value' true 'bundle = true#x'
bundle_case 'two lines' error $'bundle = true\nbundle = false'
bundle_case 'another value' error 'bundle = yes'
bundle_case 'a string' error "bundle = 'true'"
bundle_case 'more after the value' error 'bundle = true x'
bundle_case 'only in a table' error ''
out=$(bash "$bundle_script" "$root/packaging/windows/fxvad/manifest.toml") || out=error
if [[ "$out" == true || "$out" == false ]]; then
    pass=$((pass + 1)); echo "PASS manifest-bundle.sh: the repository's manifest -> $out"
else
    failn=$((failn + 1)); echo "FAIL manifest-bundle.sh: the repository's manifest -> $out"
fi

echo "passed $pass, failed $failn"
[[ $failn -eq 0 ]]
