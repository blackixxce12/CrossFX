<#
.SYNOPSIS
    Builds the Windows packages of CrossFX: a setup program (Inno Setup 6), a Windows
    Installer package (WiX Toolset 7.0.1) and a portable .zip, each with its SHA-256 sum.

.DESCRIPTION
    The Windows counterpart of packaging/build-tarball.sh, and what the release attaches for
    Windows (.github/workflows/packages.yml, the windows job). Into dist\ beside the repository
    root it writes

        crossfx-<version>-windows-x64-setup.exe    and .sha256
        crossfx-<version>-windows-x64.msi          and .sha256
        crossfx-<version>-windows-x64.zip          and .sha256

    where each .sha256 is one line in sha256sum's format, so `sha256sum -c` checks it.

    All three carry the same tree: what build-tarball.sh ships, laid out as Windows finds it,
    everything in the folder of the executable (install_data_dirs in
    crates/crossfx-preset/src/lib.rs looks for "presets" beside crossfx.exe):

        crossfx.exe
        presets\Factsoft\*.fac   presets\BonusPresets\*.fac   presets\Input\*.toml
        LICENSE   COPYING.rnnoise   OFL.noto   OFL.manrope   UFL.ubuntu   MIT.hack   MIT.emoji-icons
        THIRD-PARTY-NOTICES.txt
        README.txt

    The fonts and the translations are compiled into crossfx.exe. The virtual playback device it
    plays through is not shipped and not downloaded; README.txt and both installers' last page
    say so.

    The version is Cargo.toml's [workspace.package] version and is written nowhere else: the
    installers get it on their compilers' command lines. As build-tarball.sh does, the script
    builds the binary from the tree it sits in, and refuses to pack one whose `--version` is not
    "crossfx <that version>". It also refuses one that needs the Visual C++ runtime DLLs, which
    a clean Windows does not have: the build here links the C runtime statically.

    Needs cargo (unless -Binary is given), Inno Setup 6.3 or later (ISCC.exe on PATH, in its
    default folder, or named by the ISCC environment variable) and WiX Toolset 7.0.1 (wix.exe,
    `dotnet tool install --global wix --version 7.0.1`) with its UI and Util extensions
    (`wix extension add -g -acceptEula wix7 WixToolset.UI.wixext/7.0.1`, and the same with
    WixToolset.Util.wixext/7.0.1, for the driver feature's QueryNativeMachine and the driver
    helper's custom actions). WiX 7 needs the Open
    Source Maintenance Fee (OSMF) EULA accepted, which the owner has done for this free project:
    the script passes `-acceptEula wix7` to every wix command it runs. The zip and the checksums
    are .NET's own.

    Written for Windows PowerShell 5.1, which every Windows 10 and 11 has and which CI runs it
    with; PowerShell 7 is not what it is tested on.

.PARAMETER Binary
    A crossfx.exe built elsewhere, packed instead of building one. It is held to the same two
    checks.

.PARAMETER Version
    The version the three files are named after, as build-tarball.sh's argument is; the tree's
    when omitted. What the installers report is always the tree's version, which is the
    binary's. A release candidate's version (ending in -rc, -rc.N or -rcN) also builds the
    binary with the cargo feature rc-test-knobs, the knobs of the owner's live checks.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File packaging\windows\build-windows.ps1
#>
[CmdletBinding()]
param(
    [string]$Binary,
    [string]$Version
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$root = (Resolve-Path -LiteralPath (Join-Path $here '..\..')).Path

function Write-Step([string]$text) {
    Write-Host ''
    Write-Host "==> $text"
}

# A warning that stands out in a long build log, and in a GitHub Actions run as an annotation.
function Write-LoudWarning([string]$title, [string[]]$lines) {
    $rule = '!' * 78
    Write-Warning $rule
    foreach ($line in @($title) + $lines) {
        Write-Warning $line
    }
    Write-Warning $rule
    if ($env:GITHUB_ACTIONS -eq 'true') {
        Write-Host "::warning title=$title::$($lines -join ' ')"
    }
}

# [workspace.package]'s version: the one crossfx reports (env!("CARGO_PKG_VERSION")).
function Get-TreeVersion([string]$cargoToml) {
    $section = ''
    foreach ($line in [System.IO.File]::ReadAllLines($cargoToml)) {
        if ($line -match '^\s*\[([^\]]+)\]\s*(#.*)?$') {
            $section = $Matches[1].Trim()
        } elseif ($section -eq 'workspace.package' -and $line -match '^\s*version\s*=\s*"([^"]+)"') {
            return $Matches[1]
        }
    }
    throw "no version in the [workspace.package] section of $cargoToml"
}

# One argument as CommandLineToArgvW and the C runtime read it back, for Start-Process, which in
# Windows PowerShell joins an argument list with spaces and quotes nothing.
function ConvertTo-Argument([string]$value) {
    if ($value.Length -gt 0 -and $value -notmatch '[\s"]') {
        return $value
    }
    $escaped = [regex]::Replace($value, '(\\*)"', { param($m) ($m.Groups[1].Value * 2) + '\"' })
    $escaped = [regex]::Replace($escaped, '(\\+)$', { param($m) $m.Groups[1].Value * 2 })
    return '"' + $escaped + '"'
}

# Runs a tool to completion and fails on a non-zero exit. Its output goes to the console, or, with
# -Log, to that file (and its error output to <log>.err), which is then shown. Start-Process
# rather than the call operator: Windows PowerShell turns a native program's error output into
# error records, which $ErrorActionPreference = 'Stop' makes fatal, and cargo writes its progress
# there.
function Invoke-Tool([string]$file, [string[]]$arguments, [string]$log, [string]$directory = $root) {
    $line = ($arguments | ForEach-Object { ConvertTo-Argument $_ }) -join ' '
    $start = @{
        FilePath = $file
        ArgumentList = $line
        WorkingDirectory = $directory
        NoNewWindow = $true
        Wait = $true
        PassThru = $true
    }
    if ($log) {
        $start.RedirectStandardOutput = $log
        $start.RedirectStandardError = "$log.err"
    }
    $process = Start-Process @start
    if ($log) {
        # ISCC and wix both write UTF-8 into a redirected stream.
        foreach ($output in @($log, "$log.err")) {
            Get-Content -LiteralPath $output -Encoding UTF8 | ForEach-Object { Write-Host $_ }
        }
    }
    if ($process.ExitCode -ne 0) {
        throw "$(Split-Path -Leaf $file) failed with exit code $($process.ExitCode)"
    }
}

# What `<exe> --version` prints. Through a pipe, which reaches a GUI-subsystem program's stdout
# as well, and under a timeout: a binary that does not know --version starts its window instead,
# and would hold the build for ever.
function Get-VersionOutput([string]$exe) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $exe
    $info.Arguments = '--version'
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.CreateNoWindow = $true
    $process = [System.Diagnostics.Process]::Start($info)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(30000)) {
            $process.Kill()
            throw "$exe --version was still running after 30 s; refusing to pack it"
        }
        if ($process.ExitCode -ne 0) {
            throw "$exe --version exited with $($process.ExitCode): $($stderr.Result.Trim())"
        }
        return $stdout.Result.Trim()
    } finally {
        $process.Dispose()
    }
}

# What `git -C <repository> <arguments>` prints, or $null without git, without a repository, or
# when git fails. Paths are taken literally, never as patterns (a preset may have brackets in its
# name). Through a pipe read as UTF-8, rather than through PowerShell's own capture, which in
# Windows PowerShell decodes a native program's output in the console's code page and makes its
# error output error records.
function Invoke-Git([string[]]$arguments) {
    $git = Get-Command git.exe -ErrorAction SilentlyContinue
    if (-not $git) {
        return $null
    }
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $git.Source
    $info.Arguments = (@('-C', $root, '--literal-pathspecs') + $arguments | ForEach-Object { ConvertTo-Argument $_ }) -join ' '
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.StandardOutputEncoding = New-Object System.Text.UTF8Encoding $false
    $info.CreateNoWindow = $true
    $process = [System.Diagnostics.Process]::Start($info)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $null = $process.StandardError.ReadToEndAsync()
        $process.WaitForExit()
        if ($process.ExitCode -ne 0) {
            return $null
        }
        return $stdout.Result
    } finally {
        $process.Dispose()
    }
}

# The DLLs a PE image imports, read from its import directory.
function Get-ImportedDlls([string]$path) {
    $bytes = [System.IO.File]::ReadAllBytes($path)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    if ([BitConverter]::ToUInt32($bytes, $pe) -ne 0x00004550) {
        throw "$path is not a Windows executable"
    }
    $coff = $pe + 4
    $sectionCount = [BitConverter]::ToUInt16($bytes, $coff + 2)
    $optionalSize = [BitConverter]::ToUInt16($bytes, $coff + 16)
    $optional = $coff + 20
    # The data directories follow the optional header's fixed part, 96 bytes for PE32 and 112 for
    # PE32+; the import table is the second of them.
    $directories = $optional + $(if ([BitConverter]::ToUInt16($bytes, $optional) -eq 0x20B) { 112 } else { 96 })
    $importRva = [BitConverter]::ToUInt32($bytes, $directories + 8)
    $sections = $optional + $optionalSize
    $toOffset = {
        param([uint32]$rva)
        for ($i = 0; $i -lt $sectionCount; $i++) {
            $header = $sections + 40 * $i
            $virtual = [BitConverter]::ToUInt32($bytes, $header + 12)
            $size = [Math]::Max([BitConverter]::ToUInt32($bytes, $header + 8), [BitConverter]::ToUInt32($bytes, $header + 16))
            if ($rva -ge $virtual -and $rva -lt $virtual + $size) {
                return [int]($rva - $virtual + [BitConverter]::ToUInt32($bytes, $header + 20))
            }
        }
        throw "$path has an import table outside its sections"
    }
    $names = New-Object System.Collections.Generic.List[string]
    if ($importRva -eq 0) {
        return , $names
    }
    # IMAGE_IMPORT_DESCRIPTORs, 20 bytes each, up to the one whose name is zero.
    for ($descriptor = & $toOffset $importRva; ; $descriptor += 20) {
        $nameRva = [BitConverter]::ToUInt32($bytes, $descriptor + 12)
        if ($nameRva -eq 0) {
            break
        }
        $start = & $toOffset $nameRva
        $end = $start
        while ($bytes[$end] -ne 0) {
            $end++
        }
        $names.Add([System.Text.Encoding]::ASCII.GetString($bytes, $start, $end - $start))
    }
    return , $names
}

# RTF for the .msi's licence page, which shows nothing else: the text verbatim, in a fixed-width
# face because the licence is laid out with spaces. A build with FxSound LLC's driver (crossfx.wxs
# with -d Fxvad=1; W4 builds it) passes $MsiDriverLicenceLead as $lead: one paragraph before the
# licence, the .msi's form of the setup program's LicenseLabel3 sentence (driver design rev 3,
# section 3.5 item 4). No acceptance of the driver's terms is asked (A5).
$MsiDriverLicenceLead = "This package also contains FxSound LLC's FxSound Audio Enhancer driver, a separate program under its own licences, which it installs as drivers\fxvad\LICENSE, license.rtf and NOTICE.txt in CrossFX's folder. Where this computer can use the driver, the page after this one lets you leave it out."

function ConvertTo-Rtf([string]$text, [string]$lead = '') {
    if ($lead) {
        $text = $lead + "`n`n" + $text
    }
    $body = $text.Replace('\', '\\').Replace('{', '\{').Replace('}', '\}')
    $body = [regex]::Replace($body, '[^\x00-\x7F]', {
        param($m)
        $code = [int][char]$m.Value
        if ($code -gt 32767) { $code -= 65536 }
        '\u' + $code + '?'
    })
    $body = $body.Replace("`r`n", "`n").Replace("`n", "\par`r`n")
    return "{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fmodern\fcharset0 Consolas;}}`r`n" +
        "\viewkind4\uc1\pard\f0\fs16`r`n$body}`r`n"
}

# Reads one column of an .msi's table through the Windows Installer automation interface, which
# opens the database read-only and registers nothing.
function Get-MsiColumn([string]$msi, [string]$query) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $database = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, @($msi, 0))
    $view = $database.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $database, @($query))
    $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null) | Out-Null
    $values = New-Object System.Collections.Generic.List[string]
    while ($true) {
        $record = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
        if ($null -eq $record) {
            break
        }
        $values.Add($record.GetType().InvokeMember('StringData', 'GetProperty', $null, $record, @(1)))
    }
    $view.GetType().InvokeMember('Close', 'InvokeMethod', $null, $view, $null) | Out-Null
    foreach ($com in @($view, $database, $installer)) {
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($com)
    }
    return $values.ToArray()
}

function Find-Iscc {
    $candidates = @()
    if ($env:ISCC) {
        $candidates += $env:ISCC
    }
    $onPath = Get-Command ISCC.exe -ErrorAction SilentlyContinue
    if ($onPath) {
        $candidates += $onPath.Source
    }
    foreach ($base in @(${env:ProgramFiles(x86)}, $env:ProgramFiles, (Join-Path $env:LOCALAPPDATA 'Programs'))) {
        if ($base) {
            $candidates += (Join-Path $base 'Inno Setup 6\ISCC.exe')
        }
    }
    foreach ($candidate in $candidates) {
        if (Test-Path -LiteralPath $candidate -PathType Leaf) {
            return $candidate
        }
    }
    throw 'ISCC.exe was not found: install Inno Setup 6.3 or later, or set ISCC to its path'
}

function Find-Wix {
    $onPath = Get-Command wix.exe -ErrorAction SilentlyContinue
    $wix = if ($onPath) { $onPath.Source } else { Join-Path $env:USERPROFILE '.dotnet\tools\wix.exe' }
    if (-not (Test-Path -LiteralPath $wix -PathType Leaf)) {
        throw 'wix.exe was not found: dotnet tool install --global wix --version 7.0.1'
    }
    $version = (& $wix --version | Out-String).Trim()
    # WiX 7 builds only with the Open Source Maintenance Fee (OSMF) EULA accepted, which the
    # owner has done for this free project: every wix command here passes `-acceptEula wix7`.
    # WiX 7.0.x and nothing else, the version the package is tested with; 5 and 6 are not.
    if ($version -notmatch '^7\.0\.') {
        throw "wix.exe is version $version; this package is built with WiX 7.0.1"
    }
    $extensions = (& $wix extension list -g -acceptEula wix7 | Out-String)
    if ($extensions -notmatch 'WixToolset\.UI\.wixext 7\.0\.\d+(\s|$)') {
        throw 'the WiX UI extension is missing: wix extension add -g WixToolset.UI.wixext/7.0.1'
    }
    # The Util extension: crossfx.wxs's QueryNativeMachine (the driver feature's ARM64 condition)
    # and, for the driver helper, WixQuietExec (driver design rev 3, section 3.5 item 5).
    if ($extensions -notmatch 'WixToolset\.Util\.wixext 7\.0\.\d+(\s|$)') {
        throw 'the WiX Util extension is missing: wix extension add -g WixToolset.Util.wixext/7.0.1'
    }
    return @{ Path = $wix; Version = $version }
}

# --------------------------------------------------------------------------------- the version

$treeVersion = Get-TreeVersion (Join-Path $root 'Cargo.toml')
if (-not $Version) {
    $Version = $treeVersion
}
if ($Version -notmatch '^[0-9A-Za-z][0-9A-Za-z.+_-]*$') {
    throw "'$Version' cannot be part of a file name"
}
# MSI and VERSIONINFO hold numbers only, and MSI at most 255.255.65535: a pre-release suffix is
# dropped, so 1.0.0-rc.1 and 1.0.0 have the same numeric version (the .msi replaces one with the
# other: AllowSameVersionUpgrades).
if ($treeVersion -notmatch '^(\d+)\.(\d+)\.(\d+)(?:[-+].*)?$') {
    throw "Cargo.toml's version '$treeVersion' is not major.minor.patch"
}
$major, $minor, $patch = [int]$Matches[1], [int]$Matches[2], [int]$Matches[3]
if ($major -gt 255 -or $minor -gt 255 -or $patch -gt 65535) {
    throw "$treeVersion does not fit an MSI version (at most 255.255.65535)"
}
$numeric = "$major.$minor.$patch"
$base = "crossfx-$Version-windows-x64"

$dist = Join-Path $root 'dist'
$work = Join-Path $root 'target\windows-package'
$stage = Join-Path $work 'stage'
$icon = Join-Path $root 'assets\windows\crossfx.ico'

Write-Step "CrossFX $treeVersion (files named $base)"

# Before the build, which is the long part: a missing tool should not wait for it.
$iscc = Find-Iscc
$wix = Find-Wix
Write-Host "Inno Setup: $iscc"
Write-Host "WiX:        $($wix.Path) $($wix.Version)"

# ----------------------------------------------------------------------------------- the binary

if ($Binary) {
    $exe = (Resolve-Path -LiteralPath $Binary).Path
    # The driver helper every setup program carries (crossfx.iss's HelperFile, driver design rev 3
    # D2): the one built beside the given binary. Which editions are built, and from where, is W4's.
    $helper = Join-Path (Split-Path -Parent $exe) 'crossfx-driver-setup.exe'
    if (-not (Test-Path -LiteralPath $helper -PathType Leaf)) {
        throw "$helper does not exist: -Binary needs crossfx-driver-setup.exe beside it"
    }
    Write-Step "Packing $exe"
} else {
    Write-Step 'cargo build --release --locked -p crossfx-app'
    $cargo = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if (-not $cargo) {
        throw 'cargo was not found; install Rust, or pass -Binary'
    }
    # Always built, as build-tarball.sh does: a crossfx.exe an earlier checkout left in target\
    # would otherwise be packed under this tree's version. The target directory is pinned for this
    # one command, so a CARGO_TARGET_DIR set elsewhere cannot send the build where this script does
    # not look. The C runtime is linked statically, because the dynamic one, vcruntime140.dll,
    # comes with the Visual C++ Redistributable and not with Windows. RUSTFLAGS is appended to,
    # and both variables are put back afterwards.
    $saved = @{ CARGO_TARGET_DIR = $env:CARGO_TARGET_DIR; RUSTFLAGS = $env:RUSTFLAGS; CARGO_ENCODED_RUSTFLAGS = $env:CARGO_ENCODED_RUSTFLAGS }
    try {
        $env:CARGO_TARGET_DIR = Join-Path $root 'target'
        if ($env:CARGO_ENCODED_RUSTFLAGS) {
            # Cargo reads only this one when it is set; its flags are separated by 0x1F.
            $env:CARGO_ENCODED_RUSTFLAGS = "$($env:CARGO_ENCODED_RUSTFLAGS)$([char]0x1F)-C$([char]0x1F)target-feature=+crt-static"
        } else {
            $env:RUSTFLAGS = (@($env:RUSTFLAGS, '-C target-feature=+crt-static') | Where-Object { $_ }) -join ' '
        }
        # A release candidate (a -Version such as 1.1.0-rc.1) gets the cargo feature rc-test-knobs:
        # with it, CROSSFX_SCRIPT_REV_BUMP=1 serves the browser script one revision higher for the
        # owner's update check (L7). A release never does: packages.yml passes no -Version, and
        # crates/crossfx-app/tests/rc_test_knobs.rs holds both.
        $cargoArgs = @('build', '--release', '--locked', '-p', 'crossfx-app', '--bin', 'crossfx')
        if ($Version -match '-rc(\.?[0-9]+)?$') {
            $cargoArgs += @('--features', 'rc-test-knobs')
            Write-Host 'Release candidate: built with the cargo feature rc-test-knobs'
        }
        Invoke-Tool $cargo.Source $cargoArgs
        # The driver helper (driver design rev 3 section 3.2 item 4): its own binary of the
        # workspace, with the same static C runtime. Its build script compiles in the package's
        # hashes from packaging\windows\fxvad\manifest.toml and links it with the DLL search
        # restricted to System32 (/DEPENDENTLOADFLAG:0x800, the non-KnownDLLs delay-loaded).
        # Staging it into the installers is the installers' packages' (W3, W3m, W4).
        # NOT DONE YET (W4; fix round 1 of wave 2, pa6): no build here fetches the driver's licence
        # texts. Design section 10 W1 and section 3.5 step 8 want every installer build to carry
        # drivers\fxvad\LICENSE and license.rtf: CI runs fetch-fxvad.ps1 -Only licences into a
        # folder of its own and copies its drivers\ into the stage; a local build without
        # -AllowDownload (OD17) cannot, and T-B3 must refuse a release .msi without them.
        Write-Step 'cargo build --release --locked -p crossfx-driver-setup'
        Invoke-Tool $cargo.Source @('build', '--release', '--locked', '-p', 'crossfx-driver-setup', '--bin', 'crossfx-driver-setup')
    } finally {
        foreach ($name in $saved.Keys) {
            # $null removes a variable that was not set before.
            [System.Environment]::SetEnvironmentVariable($name, $saved[$name], 'Process')
        }
    }
    $exe = Join-Path $root 'target\release\crossfx.exe'
    $helper = Join-Path $root 'target\release\crossfx-driver-setup.exe'
}
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
    throw "$exe does not exist"
}
if (-not (Test-Path -LiteralPath $helper -PathType Leaf)) {
    throw "$helper does not exist"
}
# The helper, built here or beside -Binary, is this tree's and needs no C runtime DLL, as the
# program below: it says "CrossFX <version>", never FxSound LLC's product name (fix round 1 of
# wave 3a, pc6: -Binary's helper is checked too).
$helperSaid = Get-VersionOutput $helper
if ($helperSaid -cne "CrossFX $treeVersion") {
    throw "build-windows.ps1: $helper says '$helperSaid', but Cargo.toml is at $treeVersion"
}
$helperRuntime = @(Get-ImportedDlls $helper | Where-Object { $_ -match '^(vcruntime|msvcp|concrt)\d' })
if ($helperRuntime.Count -gt 0) {
    throw "$helper needs $($helperRuntime -join ', '); it must link the C runtime statically"
}
Write-Host "$helper --version: $helperSaid"

# The binary has to be this tree's: `crossfx --version` prints "crossfx <version>".
$said = Get-VersionOutput $exe
if ($said -cne "crossfx $treeVersion") {
    throw "build-windows.ps1: $exe says '$said', but Cargo.toml is at $treeVersion; refusing to pack it"
}
Write-Host "$exe --version: $said"
$imports = Get-ImportedDlls $exe
Write-Host "imports: $($imports -join ', ')"
$runtime = @($imports | Where-Object { $_ -match '^(vcruntime|msvcp|concrt)\d' })
if ($runtime.Count -gt 0) {
    throw ("$exe needs $($runtime -join ', '), which Windows does not include; build it with " +
        "RUSTFLAGS='-C target-feature=+crt-static', as this script does")
}

# ----------------------------------------------------------------------------------- the stage

Write-Step "Staging $stage"
if (Test-Path -LiteralPath $work) {
    Remove-Item -LiteralPath $work -Recurse -Force
}
New-Item -ItemType Directory -Path $stage | Out-Null
New-Item -ItemType Directory -Path $dist -Force | Out-Null

Copy-Item -LiteralPath $exe -Destination (Join-Path $stage 'crossfx.exe')

# Each file copied from the repository, by its path in the stage => its path in the repository;
# see "the repository's bytes" below.
$copied = [ordered]@{}

# The three preset trees build-tarball.sh installs, and only the files it installs: not
# BonusPresets.zip, nor the MeaningfulPresets list beside the .fac files.
foreach ($set in @(@('Factsoft', '.fac'), @('BonusPresets', '.fac'), @('Input', '.toml'))) {
    $from = Join-Path $root "assets\presets\$($set[0])"
    $to = Join-Path $stage "presets\$($set[0])"
    New-Item -ItemType Directory -Path $to | Out-Null
    $files = @(Get-ChildItem -LiteralPath $from -File | Where-Object { $_.Extension -eq $set[1] })
    if ($files.Count -eq 0) {
        throw "no *$($set[1]) in $from"
    }
    foreach ($file in $files) {
        Copy-Item -LiteralPath $file.FullName -Destination $to
        $copied["presets\$($set[0])\$($file.Name)"] = "assets/presets/$($set[0])/$($file.Name)"
    }
}

# The AGPL, and beside it the notices of the parts compiled into the binary that are not AGPL,
# whose licences make shipping the text a condition of shipping the binary: the RNNoise code and
# model (BSD-3-Clause), the Noto and the Manrope faces (SIL OFL 1.1, each with its own notice), and
# the three faces of egui's epaint_default_fonts (Ubuntu Light under the Ubuntu Font Licence 1.0,
# Hack, egui's icons), and THIRD-PARTY-NOTICES.txt, the notices of the Rust crates compiled in. The
# names and files are build-tarball.sh's, as every Linux package's are; a
# file missing from the tree stops the build here.
$notices = [ordered]@{
    'LICENSE' = 'LICENSE'
    'COPYING.rnnoise' = 'crates\crossfx-rnnoise\COPYING'
    'OFL.noto' = 'assets\fonts\OFL.txt'
    'OFL.manrope' = 'assets\fonts\OFL-Manrope.txt'
    'UFL.ubuntu' = 'assets\fonts\UFL-Ubuntu.txt'
    'MIT.hack' = 'assets\fonts\MIT-Hack.txt'
    'MIT.emoji-icons' = 'assets\fonts\MIT-emoji-icon-font.txt'
    'THIRD-PARTY-NOTICES.txt' = 'THIRD-PARTY-NOTICES.txt'
}
foreach ($name in $notices.Keys) {
    Copy-Item -LiteralPath (Join-Path $root $notices[$name]) -Destination (Join-Path $stage $name)
    $copied[$name] = $notices[$name].Replace('\', '/')
}

# The repository's bytes, which are what the Linux packages of the same commit carry. A checkout
# converts the line ends of a text file when core.autocrlf says so (true is Git for Windows'
# default, and GitHub's Windows images'), and the presets and licences are stored with LF.
# .gitattributes exempts them (-text), so this is the check that nothing slipped past it: the blob
# id of each staged file's bytes as they are (`git hash-object --no-filters`) against the commit's
# (`git ls-tree`). In CI a difference fails the build; elsewhere it is a warning, since a
# developer's uncommitted edit is packed as it is.
$tree = Invoke-Git (@('ls-tree', '-r', '-z', 'HEAD', '--') + @($copied.Values))
$ids = Invoke-Git (@('hash-object', '--no-filters', '--') + @($copied.Keys | ForEach-Object { Join-Path $stage $_ }))
if ($null -eq $tree -or $null -eq $ids) {
    if ($env:GITHUB_ACTIONS -eq 'true') {
        throw 'git could not compare the staged files with the commit'
    }
    Write-Host 'Not a git checkout (or no git): the staged files are not compared with a commit.'
} else {
    $committed = @{}
    foreach ($entry in $tree.Split([char]0)) {
        if ($entry -match '^\d+ blob ([0-9a-f]+)\t(.+)$') {
            $committed[$Matches[2]] = $Matches[1]
        }
    }
    $staged = @($ids.Split("`n") | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    $names = @($copied.Keys)
    $different = New-Object System.Collections.Generic.List[string]
    for ($i = 0; $i -lt $names.Count; $i++) {
        $want = $committed[$copied[$names[$i]]]
        if ($i -ge $staged.Count -or $null -eq $want -or $staged[$i] -ne $want) {
            $different.Add($names[$i])
        }
    }
    if ($different.Count -gt 0) {
        $lines = @("Not the commit's bytes: $($different -join ', ').",
            'Line ends converted on checkout (core.autocrlf), or edits not committed.')
        if ($env:GITHUB_ACTIONS -eq 'true') {
            throw ($lines -join ' ')
        }
        Write-LoudWarning "Staged files differ from the commit" $lines
    } else {
        Write-Host "$($names.Count) presets and notices are the commit's bytes"
    }
}

# README.txt with Windows line ends and a byte-order mark, so that every editor opens its
# Russian half as UTF-8.
$readme = [System.IO.File]::ReadAllText((Join-Path $here 'README.txt'), [System.Text.Encoding]::UTF8)
$readme = $readme.Replace("`r`n", "`n").Replace("`n", "`r`n")
[System.IO.File]::WriteAllText((Join-Path $stage 'README.txt'), $readme, (New-Object System.Text.UTF8Encoding $true))

$staged = @(Get-ChildItem -LiteralPath $stage -Recurse -File | Sort-Object FullName)
foreach ($file in $staged) {
    Write-Host ("  {0,10}  {1}" -f $file.Length, $file.FullName.Substring($stage.Length + 1))
}

# -------------------------------------------------------------------------- the setup program

$setup = Join-Path $dist "$base-setup.exe"
Write-Step "Inno Setup: $setup"
Invoke-Tool $iscc @(
    "/DAppVersion=$treeVersion",
    "/DAppVersionNumeric=$numeric.0",
    "/DStageDir=$stage",
    # Never staged: the .zip packs the stage and carries no helper (crossfx.iss, HelperFile).
    "/DHelperFile=$helper",
    "/DIconFile=$icon",
    "/DOutputDir=$dist",
    "/DOutputBaseFilename=$base-setup",
    (Join-Path $here 'crossfx.iss')
) -log (Join-Path $work 'iscc.log')

# ------------------------------------------------------------------- the Windows Installer package

$msi = Join-Path $dist "$base.msi"
Write-Step "WiX: $msi"
$rtf = Join-Path $work 'license.rtf'
$license = [System.IO.File]::ReadAllText((Join-Path $root 'LICENSE'), [System.Text.Encoding]::UTF8)
[System.IO.File]::WriteAllText($rtf, (ConvertTo-Rtf $license), (New-Object System.Text.ASCIIEncoding))
Invoke-Tool $wix.Path @(
    'build',
    '-acceptEula', 'wix7',
    '-arch', 'x64',
    '-ext', 'WixToolset.UI.wixext',
    '-ext', 'WixToolset.Util.wixext',
    '-d', "Version=$numeric",
    '-d', "StageDir=$stage",
    '-d', "LicenseRtf=$rtf",
    '-d', "IconFile=$icon",
    # Never staged, as for the setup program; every form of the .msi installs it too.
    '-d', "HelperFile=$helper",
    '-intermediatefolder', (Join-Path $work 'wix'),
    '-pdb', (Join-Path $work 'crossfx.wixpdb'),
    '-o', $msi,
    (Join-Path $here 'crossfx.wxs')
) -log (Join-Path $work 'wix.log')

# The Windows Installer SDK's consistency checks (ICEs), as Orca runs them: on a copy of the
# package, installing nothing. ICE61 is the warning AllowSameVersionUpgrades always raises.
Invoke-Tool $wix.Path @(
    'msi', 'validate',
    '-acceptEula', 'wix7',
    '-sice', 'ICE61',
    '-pdb', (Join-Path $work 'crossfx.wixpdb'),
    '-intermediateFolder', (Join-Path $work 'ice'),
    $msi
) -log (Join-Path $work 'ice.log')

# Every staged file and the driver helper have to be in the package's File table, and nothing else.
$packed = @(Get-MsiColumn $msi 'SELECT `FileName` FROM `File`' | ForEach-Object { ($_ -split '\|')[-1] } | Sort-Object)
$expected = @(@($staged | ForEach-Object { $_.Name }) + @(Split-Path -Leaf $helper) | Sort-Object)
$difference = @(Compare-Object $expected $packed)
if ($difference.Count -gt 0) {
    throw "the .msi's files are not the staged ones: $($difference | Out-String)"
}
$productVersion = @(Get-MsiColumn $msi 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductVersion''')[0]
if ($productVersion -ne $numeric) {
    throw "the .msi's ProductVersion is $productVersion, not $numeric"
}
Write-Host "$($packed.Count) files in the File table; ProductVersion $productVersion"

# ------------------------------------------------------------------------------------- the zip

$zip = Join-Path $dist "$base.zip"
Write-Step "Zip: $zip"
# System.IO.Compression rather than Compress-Archive, which in Windows PowerShell writes entry
# names with backslashes that other unzip tools take for part of the file name. One top folder,
# named after the archive, as in the tarball.
Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
if (Test-Path -LiteralPath $zip) {
    Remove-Item -LiteralPath $zip -Force
}
$archive = [System.IO.Compression.ZipFile]::Open($zip, [System.IO.Compression.ZipArchiveMode]::Create)
try {
    foreach ($file in $staged) {
        $entry = "$base/" + $file.FullName.Substring($stage.Length + 1).Replace('\', '/')
        [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($archive, $file.FullName,
            $entry, [System.IO.Compression.CompressionLevel]::Optimal)
    }
} finally {
    $archive.Dispose()
}

# ---------------------------------------------------------------------------------- the sums

Write-Step 'SHA-256'
foreach ($artifact in @($setup, $msi, $zip)) {
    $name = Split-Path -Leaf $artifact
    $hash = (Get-FileHash -LiteralPath $artifact -Algorithm SHA256).Hash.ToLowerInvariant()
    [System.IO.File]::WriteAllText("$artifact.sha256", "$hash  $name`n", (New-Object System.Text.UTF8Encoding $false))
    Write-Host ("{0}  {1}  ({2:N0} bytes)" -f $hash, $name, (Get-Item -LiteralPath $artifact).Length)
}
foreach ($artifact in @($setup, $msi, $zip)) {
    Write-Output $artifact
}
