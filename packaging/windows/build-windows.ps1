<#
.SYNOPSIS
    Builds the Windows packages of CrossFX: a setup program (Inno Setup 6), a Windows
    Installer package (WiX Toolset 7.0.1) and a portable .zip, each with its SHA-256 sum.

.DESCRIPTION
    The Windows counterpart of packaging/build-tarball.sh, and what the release attaches for
    Windows (.github/workflows/packages.yml). Into dist\ beside the repository root it writes

        crossfx-<version>-windows-x64-setup.exe    and .sha256    (edition "installers")
        crossfx-<version>-windows-x64.msi          and .sha256    (edition "installers")
        crossfx-<version>-windows-x64.zip          and .sha256    (edition "lite")

    where each .sha256 is one line in sha256sum's format, so `sha256sum -c` checks it. -Edition
    picks what is built (driver design rev 3, section 3.1 and section 3.9):

      lite        crossfx.exe and the .zip. Never the driver helper, never FxSound LLC's driver or
                  its licences, and no fetch-fxvad.ps1 output: -Driver, -FxvadDir and -CiVariants
                  are refused (CI's windows-lite job).
      installers  the setup program and the .msi, from one stage: crossfx.exe, the driver helper
                  crossfx-driver-setup.exe and the .msi's custom actions crossfx_msi_actions.dll
                  (CI's windows-installers job). With -Driver both carry FxSound LLC's driver, or,
                  without it, neither does (D18, section 2.3.1).
      all         both, from one stage (the default; a developer's build, and 1.0's three files).

    All three files carry the same stage: what build-tarball.sh ships, laid out as Windows finds
    it, everything in the folder of the executable (install_data_dirs in
    crates/crossfx-preset/src/lib.rs looks for "presets" beside crossfx.exe):

        crossfx.exe
        presets\Factsoft\*.fac   presets\BonusPresets\*.fac   presets\Input\*.toml
        LICENSE   COPYING.rnnoise   OFL.noto   OFL.manrope   UFL.ubuntu   MIT.hack   MIT.emoji-icons
        THIRD-PARTY-NOTICES.txt
        NOTICE.txt   (the repository's NOTICE: the credits and the third-party components)
        README.txt

    The installers add the driver helper (never staged: the .zip packs the stage) and the APO
    helper crossfx-apo-setup.exe and crossfx_apo.dll.new (built from the standalone apo/
    workspace and the root workspace; also never staged: the .zip carries neither, R4-D43) and,
    with the driver, the driver tree, staged apart from the stage (crossfx.iss's DriverStageDir,
    crossfx.wxs's DriverStageDir):

        drivers\fxvad\LICENSE  license.rtf  NOTICE.txt
        drivers\fxvad\x64\fxvad.inf (the CRLF bytes its catalog signs, D27)  fxvad.sys  fxvadntamd64.cat

    The driver's files come only from fetch-fxvad.ps1's checked output (-FxvadDir, never fetched
    here; NOTICE.txt is the repository's packaging\windows\fxvad\NOTICE.txt), and the staged tree is
    checked again by fetch-fxvad.ps1 -CheckDir before either installer is built from it: the size
    and SHA-256 the manifest pins for the placed bytes, and catalog membership by signtool under
    the manifest's policy. Locally nothing is fetched (design OD17): a driver-bearing build here is
    a test build over a fixture (-FxvadManifest, -FxvadTestHooks), which CI refuses.

    The fonts and the translations are compiled into crossfx.exe. Without the driver, the virtual
    playback device CrossFX plays through is not shipped and not downloaded; README.txt and both
    installers' last page say so.

    The version is Cargo.toml's [workspace.package] version and is written nowhere else: the
    installers get it on their compilers' command lines. As build-tarball.sh does, the script
    builds the binaries from the tree it sits in, and refuses to pack one whose `--version` is not
    this tree's. It also refuses one that needs the Visual C++ runtime DLLs, which a clean Windows
    does not have: the build here links the C runtime statically (T-B6).

    The payload checks, each failing the build (driver design rev 3, section 7.3; rev 2, 6.4):
      T-B2   the setup program's own manifest of the files compiled into it (Inno's
             OutputManifestFile) and the .msi's File, Component, Directory and FeatureComponents
             tables, by folder and name: the stage and the helper in the feature CrossFX, the
             APO helper and crossfx_apo.dll.new in CrossFX (R4-D43), the driver's licences and
             notice in CrossFX, the package files in CrossFX too (1.2.1: installed with the main
             feature, chosen or not, not on ARM64); each file's SHA-256 the staged one's; no
             fxdevcon*, DfxInstall* or DfxSetupDrv*.
      T-B4   the .zip: the stage and nothing else, no driver file, no licence of the driver, no
             helper, no custom-action DLL, no APO file; the published setup program built
             without CiServerDriverTest (its version information says so); the packed helper is
             not the CI-only build (no CROSSFX_CI_ONLY_HELPER in it or in anything packed with
             it) and refuses the CI-only flags --ci-fault-after and --ci-probe by name (run with
             --dry-run behind each, so that no build of the helper can act on the line).
      T-B4m  the published .msi built without CiServerDriverTest (no CI-only action); without the
             driver no package file and no driver feature, but the helper and the custom-action
             DLL (the APO actions need it).
      T-B5   no image this tree ships, nor the installers' icon, equals FxSound LLC's artwork,
             byte for byte or by decoded pixels.
      T-B6   crossfx.exe, both helpers and the DLLs import no C runtime DLL; they are linked with
             /DEPENDENTLOADFLAG:0x800; the helpers' static imports are KnownDLLs, API sets or the
             allowed list and their delay-loaded DLLs are the ones their build scripts name; the
             APO helper's manifest is asInvoker; crossfx_apo.dll is x64 with the flags its
             apo/.cargo/config.toml sets; the APO helper's --version matches crossfx's tree
             version and it refuses --dll by name.
      T-B7   the 1.2.0 APO (R4-D43): crossfx_apo.dll.new and crossfx-apo-setup.exe in both
             edition installers on x64 (the stage and the .zip carry neither), their actions in
             the .msi, and no installer script passes --dll.
      T-B3, T-B9  with -AdminImage (CI, a GitHub-hosted runner only): the published .msi's
             administrative image (msiexec /a, check-msi-image.ps1) holds exactly the staged
             files, byte for byte; the driver's licences and package in it check against the
             manifest's placed SHA-256 and the package against fxvadntamd64.cat (signtool verify
             /c under the manifest's policy). The stage itself is checked the same way before
             either installer is built from it (fetch-fxvad.ps1 -CheckDir, above).
      T-B10  no file of the stage, the driver's staged tree, the helper, the custom-action DLL,
             the .zip's entries or (with -AdminImage) the .msi's administrative image holds the
             crash-test build's marker (section 4.8); the crash-test build (-CrashTest) is held
             the other way round, its crossfx.exe the only file with it.

    Needs cargo (unless -Binary is given), and for the installers Inno Setup 6.3 or later
    (ISCC.exe on PATH, in its default folder, or named by the ISCC environment variable) and WiX
    Toolset 7.0.1 (wix.exe, `dotnet tool install --global wix --version 7.0.1`) with its UI and
    Util extensions (`wix extension add -g -acceptEula wix7 WixToolset.UI.wixext/7.0.1`, and the
    same with WixToolset.Util.wixext/7.0.1, for the driver feature's QueryNativeMachine and the
    driver helper's custom actions). WiX 7 needs the Open Source Maintenance Fee (OSMF) EULA
    accepted, which the owner has done for this free project: the script passes
    `-acceptEula wix7` to every wix command it runs. The zip and the checksums are .NET's own.

    Written for Windows PowerShell 5.1, which every Windows 10 and 11 has and which CI runs it
    with; PowerShell 7 is not what it is tested on. ASCII only.

.PARAMETER Edition
    lite, installers or all (the default); see above.

.PARAMETER Binary
    A crossfx.exe built elsewhere, packed instead of building one. It is held to the same checks.
    For the installers, crossfx-driver-setup.exe and crossfx_msi_actions.dll have to be beside
    it, and are held to theirs.

.PARAMETER Version
    The version the three files are named after, as build-tarball.sh's argument is; the tree's
    when omitted. What the installers report is always the tree's version, which is the
    binary's. A release candidate's version (ending in -rc, -rc.N or -rcN) also builds the
    binary with the cargo feature rc-test-knobs, the knobs of the owner's live checks.

.PARAMETER Driver
    Both installers carry FxSound LLC's driver: the setup program's task fxvad and the .msi's
    feature FxvadDriver (driver design rev 3, sections 3.4 and 3.5), from -FxvadDir. In CI only
    in a tag build whose manifest says bundle = true (which it then requires) or in a
    workflow_dispatch run (its input driver: true); never in a push or pull-request build.

.PARAMETER FxvadDir
    fetch-fxvad.ps1's checked output (its -OutDir, with the marker fetch-fxvad.out): with
    -Driver the package and the licences; without it, the licences only, which a .msi without
    the driver installs while CrossFX's record of a driver an earlier build installed exists
    (crossfx.wxs, DriverLicenceDir; section 3.5 item 8). Without -FxvadDir and -Driver the .msi
    carries no licence of the driver (a local build; T-B3 refuses such a .msi for a release).

.PARAMETER FxvadManifest
    A fixture manifest that -FxvadDir was made for (fetch-fxvad.ps1's own tests,
    packaging\windows\fxvad\test-fetch-fxvad.ps1): only for a local test build over made-up
    bytes. Refused in CI.

.PARAMETER FxvadTestHooks
    The fixture's replacements for the signature checks, passed to fetch-fxvad.ps1 -CheckDir
    with -FxvadManifest. Refused in CI.

.PARAMETER CiVariants
    Also the CI-only installers the driver legs need (packaging\windows\driver-legs.ps1), never
    uploaded and never in dist\: into target\windows-package\ci-only\ go
    crossfx-ci-server-test-setup.exe (/DCiServerDriverTest=1), crossfx-ci-server-test.msi and a
    second build of it, crossfx-ci-server-test-rebuild.msi (-d CiServerDriverTest=1; another
    product code), and crossfx-ci-nodriver.msi (no driver, with its licences: T-C10m). All of them
    carry the driver package, so -FxvadDir has to hold it, with -Driver or without it.

.PARAMETER CiHelper
    With -CiVariants: the helper's CI-only build (cargo features ci-faults and ci-server-accept,
    built by ci.yml into target-ci; crates\crossfx-driver-setup\src\ci.rs), packed into the
    CI-only installers in place of the published helper, so that T-C0's branch A runs through
    them (rev 2 section 6.3). Its --version line has to name the tree's version, the CI-only
    marker and both features; it is held to T-B6 as the published helper is. The published
    installers never get it (T-B4 scans them for its marker). Refused under
    CROSSFX_RELEASE_BUILD=1 and without -CiVariants.

.PARAMETER UpgradeStamp
    The driver gate's second build of the same commit for T-M10 (the owner's DR-5 (a); design
    section 8): -Edition installers -Driver only, usually with -Binary pointing at the gate build's
    crossfx.exe so that the very same binaries are packed. The installers report a version one
    patch number higher (<major>.<minor>.<patch+1>-upgradetest; the .msi's ProductVersion
    <major>.<minor>.<patch+1>), the setup program's version information says "gate upgrade test,
    never published" (Inno keeps at most 60 characters there), and the files, named
    crossfx-<that>-windows-x64-setup.exe and .msi, go to target\windows-package-upgradetest\out,
    never dist\. Refused with -Version or
    -CiVariants, under CROSSFX_RELEASE_BUILD=1, and in CI outside a workflow_dispatch run. It goes
    only into the gate's kit (gate-kit.ps1), never into a release.

.PARAMETER AdminImage
    A folder for the published .msi's administrative image (T-B3, T-B9; check-msi-image.ps1),
    into which each build makes its own subfolder. msiexec /a installs nothing, but runs only on a
    GitHub-hosted runner: refused anywhere else, and without -FxvadDir.

.PARAMETER CrashTest
    The crash-test setup program for the driver gate's step T-M8a (design section 4.8; the owner's
    DR-6 (b)): -Edition installers -Driver only. crossfx.exe is built with the cargo feature
    crash-test (its main instance panics 61 s after its start, so that the crash guard's restart
    can be checked; its --version adds "crash-test build, not for release"), the setup program
    reports <version>-crashtest and its version information says "crash-test build, never
    published", and the one file it makes, crossfx-<version>-crashtest-windows-x64-setup.exe, goes
    to target\windows-package-crashtest\out, never dist\: no .msi and no .zip. T-B10 holds the
    other way round here: crossfx.exe must carry the marker, and nothing else of the stage may.
    Refused under CROSSFX_RELEASE_BUILD=1 (and crossfx-app's build script refuses the feature
    there as well), with -Binary, -Version, -CiVariants, -AdminImage or -UpgradeStamp, and in CI
    outside a workflow_dispatch run. It goes only into the gate's kit (gate-kit.ps1
    -CrashTestSetup), never into a release (T-R10). Its cargo build replaces
    target\release\crossfx.exe: build it after any build that packs that file with -Binary.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File packaging\windows\build-windows.ps1

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File packaging\windows\build-windows.ps1 -Edition installers -Driver -FxvadDir $env:RUNNER_TEMP\fxvad
#>
[CmdletBinding()]
param(
    [ValidateSet('all', 'lite', 'installers')]
    [string]$Edition = 'all',
    [string]$Binary,
    [string]$Version,
    [switch]$Driver,
    [string]$FxvadDir,
    [string]$FxvadManifest,
    [string]$FxvadTestHooks,
    [switch]$CiVariants,
    [string]$CiHelper,
    [switch]$UpgradeStamp,
    [string]$AdminImage,
    [switch]$CrashTest
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$root = (Resolve-Path -LiteralPath (Join-Path $here '..\..')).Path
$inCi = ($env:GITHUB_ACTIONS -eq 'true')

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
        PassThru = $true
    }
    if ($log) {
        $start.RedirectStandardOutput = $log
        $start.RedirectStandardError = "$log.err"
    }
    $process = Start-Process @start
    # Do not use Start-Process -Wait: it waits for the whole process tree, and MSVC's
    # mspdbsrv.exe stays alive for its idle timeout after cargo returns, adding ~15 minutes
    # to every cargo build on the CI runner. Open the process handle first so ExitCode stays
    # readable after WaitForExit, which waits for cargo itself only.
    $null = $process.Handle
    $process.WaitForExit()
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

# T-B4: the packed helper refuses the CI-only flags by name ($CiFlagLines, Get-CiFlagProblem in
# payload-checks.ps1). Each line ends in --dry-run, which install does not take, so the parser of
# any build refuses it before anything runs; only after Get-VersionOutput has found the helper to
# be this tree's ordinary build. A refusal by name says the flag's feature is not compiled in.
function Assert-CiFlagsRefused([string]$exe) {
    foreach ($line in $CiFlagLines) {
        $info = New-Object System.Diagnostics.ProcessStartInfo
        $info.FileName = $exe
        $info.Arguments = $line.Arguments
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
                throw "T-B4: $exe $($line.Arguments) was still running after 30 s"
            }
            $problem = Get-CiFlagProblem $process.ExitCode $stderr.Result $line.Flag
            if ($problem) {
                throw "T-B4: $exe $($line.Arguments): $problem; the packed helper must not have the CI-only features"
            }
            $null = $stdout.Result
        } finally {
            $process.Dispose()
        }
    }
    Write-Host "T-B4 $(Split-Path -Leaf $exe): refuses $(@($CiFlagLines | ForEach-Object { $_.Flag }) -join ' and ') by name"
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

# The payload checks (T-B2, T-B4, T-B4m, T-B5, T-B6, T-B7) and the readers they need.
. (Join-Path $here 'payload-checks.ps1')

# --------------------------------------------------------------------------------- the tools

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

# RTF for the .msi's licence page, which shows nothing else: the text verbatim, in a fixed-width
# face because the licence is laid out with spaces. A build with FxSound LLC's driver (crossfx.wxs
# with -d Fxvad=1) passes $MsiDriverLicenceLead as $lead: one paragraph before the
# licence, the .msi's form of the setup program's LicenseLabel3 sentence (driver design rev 3,
# section 3.5 item 4). No acceptance of the driver's terms is asked (A5).
$MsiDriverLicenceLead = "This package also contains FxSound LLC's FxSound Audio Enhancer driver, a separate program under its own licences, which it installs as drivers\fxvad\LICENSE, license.rtf and NOTICE.txt in CrossFX's folder. Its source as published by FxSound LLC: https://github.com/fxsound2/fxsound-driver/tree/v14.1.0.0 (commit 2771cd28); the shipped binary was built by FxSound LLC in 2021 and predates that tag. Where this computer can use the driver, the page after this one lets you leave it out."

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

# ------------------------------------------------------------------- what this run may build

$lite = ($Edition -ne 'installers')
$installers = ($Edition -ne 'lite')
$repoManifest = Join-Path $here 'fxvad\manifest.toml'

# Every refusal before the build, which is the long part (Get-BuildRefusal, payload-checks.ps1):
# the lite edition never sees the driver; -Driver and -CiVariants need fetch-fxvad.ps1's checked
# output; fixtures are local; in CI the driver for both installers or neither, as the run and the
# manifest allow (section 3.9).
$bundle = Get-ManifestBundle $repoManifest
$refusal = Get-BuildRefusal -Edition $Edition -Driver:$Driver -CiVariants:$CiVariants -FxvadDir $FxvadDir `
    -FxvadManifest $FxvadManifest -FxvadTestHooks $FxvadTestHooks -InCi:$inCi -Bundle:$bundle `
    -RefType $env:GITHUB_REF_TYPE -EventName $env:GITHUB_EVENT_NAME -UpgradeStamp:$UpgradeStamp -AdminImage $AdminImage `
    -Version $Version -ReleaseBuild:($env:CROSSFX_RELEASE_BUILD -eq '1') -RunnerEnvironment $env:RUNNER_ENVIRONMENT `
    -CrashTest:$CrashTest -Binary $Binary -CiHelper $CiHelper
if ($refusal) {
    throw $refusal
}
# The APO release gate record: its schema always, the whole R4-D45 rule and the build constants
# in a release build (CROSSFX_RELEASE_BUILD=1; non-release builds keep the candidate constants
# true while the live rows are pending, SEC-13/TECH-20).
$apoRefusal = Get-ApoGateRefusal (Join-Path $here 'apo\release-gate.toml') $root -ReleaseBuild:($env:CROSSFX_RELEASE_BUILD -eq '1')
if ($apoRefusal) {
    throw $apoRefusal
}
$fxvadManifestPath = if ($FxvadManifest) { (Resolve-Path -LiteralPath $FxvadManifest).Path } else { $repoManifest }
if ($FxvadDir) {
    $FxvadDir = (Resolve-Path -LiteralPath $FxvadDir).Path
    $refusal = Get-FxvadDirRefusal $FxvadDir -NeedPackage:($Driver -or $CiVariants)
    if ($refusal) {
        throw $refusal
    }
}
# The commit this build is of, for its build record: the checkout's, never GITHUB_SHA (which names
# the branch head a run with a ref was started from; Get-BuildCommit).
$builtCommit = Get-BuildCommit $root -InCi:$inCi
# Set once check-msi-image.ps1 has passed on the .msi's administrative image (T-B3, T-B9, T-B10).
$msiImageChecked = $false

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
# What the installers report: the tree's version, the binary's. The driver gate's second build for
# T-M10 (-UpgradeStamp, the owner's DR-5 (a); design section 8, C2) packs the same binaries and
# stage under a version stamp one patch number higher, so that it installs as an upgrade over the
# gate's build and the gate's build back over it as a downgrade: AppVersion <major>.<minor>.<patch+1>
# -upgradetest, the .msi's ProductVersion <major>.<minor>.<patch+1> (Windows Installer compares the
# first three fields only). Its files are named so and go to target\windows-package-upgradetest\out,
# never dist\; crossfx.exe still says the tree's version (the same commit's binary).
$appVersion = $treeVersion
if ($UpgradeStamp) {
    $patch++
    $appVersion = "$major.$minor.$patch-upgradetest"
    $Version = $appVersion
}
# The crash-test setup program for T-M8a (-CrashTest; section 4.8, the owner's DR-6 (b)): the
# tree's version with the suffix -crashtest, the same numbers (it installs over the gate's build and
# the gate's build back over it, as the same version would); crossfx.exe adds "crash-test build,
# not for release" to its --version.
if ($CrashTest) {
    $appVersion = "$treeVersion-crashtest"
    $Version = $appVersion
}
if ($major -gt 255 -or $minor -gt 255 -or $patch -gt 65535) {
    throw "$appVersion does not fit an MSI version (at most 255.255.65535)"
}
$numeric = "$major.$minor.$patch"
$base = "crossfx-$Version-windows-x64"

if ($UpgradeStamp) {
    $work = Join-Path $root 'target\windows-package-upgradetest'
    $dist = Join-Path $work 'out'
} elseif ($CrashTest) {
    # Never dist\, which CI uploads as the installers' package artefact: the kit takes it from here.
    $work = Join-Path $root 'target\windows-package-crashtest'
    $dist = Join-Path $work 'out'
} else {
    $dist = Join-Path $root 'dist'
    $work = Join-Path $root 'target\windows-package'
}
$stage = Join-Path $work 'stage'
$icon = Join-Path $root 'assets\windows\crossfx.ico'

$what = if ($installers -and $Driver) { "$Edition, with FxSound LLC's driver" } elseif ($installers) { "$Edition, without the driver" } else { $Edition }
if ($CrashTest) {
    $what += '; the crash-test setup program for T-M8a, never published'
}
Write-Step "CrossFX $treeVersion (installers report $appVersion; files named $base; edition $what)"

# Before the build, which is the long part: a missing tool should not wait for it.
if ($installers) {
    $iscc = Find-Iscc
    $wix = Find-Wix
    Write-Host "Inno Setup: $iscc"
    Write-Host "WiX:        $($wix.Path) $($wix.Version)"
}

# ---------------------------------------------------------------------------------- the binaries

if ($Binary) {
    $exe = (Resolve-Path -LiteralPath $Binary).Path
    # The driver helper every installer carries (crossfx.iss's HelperFile, driver design rev 3 D2),
    # the .msi's custom actions and the APO's two files (the helper and the DLL staged as .new,
    # R4-D43): those built beside the given binary.
    $helper = Join-Path (Split-Path -Parent $exe) 'crossfx-driver-setup.exe'
    $msiActions = Join-Path (Split-Path -Parent $exe) 'crossfx_msi_actions.dll'
    $apoDll = Join-Path (Split-Path -Parent $exe) 'crossfx_apo.dll'
    $apoHelper = Join-Path (Split-Path -Parent $exe) 'crossfx-apo-setup.exe'
    if ($installers) {
        foreach ($beside in @($helper, $msiActions, $apoDll, $apoHelper)) {
            if (-not (Test-Path -LiteralPath $beside -PathType Leaf)) {
                throw "$beside does not exist: -Binary needs crossfx-driver-setup.exe, crossfx_msi_actions.dll, crossfx_apo.dll and crossfx-apo-setup.exe beside it for the installers"
            }
        }
    }
    Write-Step "Packing $exe"
} else {
    $cargo = Get-Command cargo.exe -ErrorAction SilentlyContinue
    if (-not $cargo) {
        throw 'cargo was not found; install Rust, or pass -Binary'
    }
    # Always built, as build-tarball.sh does: a crossfx.exe an earlier checkout left in target\
    # would otherwise be packed under this tree's version. The target directory is pinned for these
    # commands, so a CARGO_TARGET_DIR set elsewhere cannot send the build where this script does
    # not look. The C runtime is linked statically, because the dynamic one, vcruntime140.dll,
    # comes with the Visual C++ Redistributable and not with Windows. RUSTFLAGS is appended to,
    # and both variables are put back afterwards. Each binary is its own cargo command, as each
    # was before: one command for several packages would unify their dependencies' features.
    $saved = @{ CARGO_TARGET_DIR = $env:CARGO_TARGET_DIR; RUSTFLAGS = $env:RUSTFLAGS; CARGO_ENCODED_RUSTFLAGS = $env:CARGO_ENCODED_RUSTFLAGS }
    try {
        $env:CARGO_TARGET_DIR = Join-Path $root 'target'
        if ($env:CARGO_ENCODED_RUSTFLAGS) {
            # Cargo reads only this one when it is set; its flags are separated by 0x1F.
            $env:CARGO_ENCODED_RUSTFLAGS = "$($env:CARGO_ENCODED_RUSTFLAGS)$([char]0x1F)-C$([char]0x1F)target-feature=+crt-static"
        } else {
            $env:RUSTFLAGS = (@($env:RUSTFLAGS, '-C target-feature=+crt-static') | Where-Object { $_ }) -join ' '
        }
        Write-Step 'cargo build --release --locked -p crossfx-app'
        # A release candidate (a -Version such as 1.1.0-rc.1) gets the cargo feature rc-test-knobs:
        # with it, CROSSFX_SCRIPT_REV_BUMP=1 serves the browser script one revision higher for the
        # owner's update check (L7). A release never does: packages.yml passes no -Version, and
        # crates/crossfx-app/tests/rc_test_knobs.rs holds both.
        $cargoArgs = @('build', '--release', '--locked', '-p', 'crossfx-app', '--bin', 'crossfx')
        if ($Version -match '-rc(\.?[0-9]+)?$') {
            $cargoArgs += @('--features', 'rc-test-knobs')
            Write-Host 'Release candidate: built with the cargo feature rc-test-knobs'
        }
        # The crash-test build for T-M8a (section 4.8): the cargo feature crash-test, which
        # crossfx-app's build script refuses under CROSSFX_RELEASE_BUILD=1 as Get-BuildRefusal
        # refuses -CrashTest (crates/crossfx-app/tests/crash_test_build.rs holds this one place).
        if ($CrashTest) {
            $cargoArgs += @('--features', 'crash-test')
            Write-Host 'Crash-test build: built with the cargo feature crash-test, never published'
        }
        Invoke-Tool $cargo.Source $cargoArgs
        if ($installers) {
            # The driver helper (driver design rev 3 section 3.2 item 4): its own binary of the
            # workspace, with the same static C runtime. Its build script compiles in the package's
            # hashes from packaging\windows\fxvad\manifest.toml and links it with the DLL search
            # restricted to System32 (/DEPENDENTLOADFLAG:0x800, the non-KnownDLLs delay-loaded).
            Write-Step 'cargo build --release --locked -p crossfx-driver-setup'
            Invoke-Tool $cargo.Source @('build', '--release', '--locked', '-p', 'crossfx-driver-setup', '--bin', 'crossfx-driver-setup')
            # The .msi's custom actions (crossfx.wxs, MsiActionsFile; section 3.5 item 5), the same
            # static C runtime and /DEPENDENTLOADFLAG:0x800. Every form of the build makes and
            # packs it (in 1.2.0 the APO's immediate/deferred actions live in it too, R4-D43).
            Write-Step 'cargo build --release --locked -p crossfx-msi-actions'
            Invoke-Tool $cargo.Source @('build', '--release', '--locked', '-p', 'crossfx-msi-actions', '--lib')
            # The APO helper crossfx-apo-setup.exe (root workspace, Windows x64), the same static
            # C runtime; its build script adds /DEPENDENTLOADFLAG:0x800 and delay-loads cfgmgr32
            # and wtsapi32 (R4-D41, R4-D43).
            Write-Step 'cargo build --release --locked -p crossfx-apo-setup --bin crossfx-apo-setup'
            Invoke-Tool $cargo.Source @('build', '--release', '--locked', '-p', 'crossfx-apo-setup', '--bin', 'crossfx-apo-setup')
            # The render APO crossfx_apo.dll from the standalone apo/ workspace (its own Cargo.lock,
            # +crt-static, /DEPENDENTLOADFLAG:0x800 and panic = unwind in apo/.cargo/config.toml and
            # apo/Cargo.toml). Cargo discovers .cargo/config.toml from the current directory, not
            # from --manifest-path, so this runs with the working directory in apo/; RUSTFLAGS
            # from the root build would override that config, so it is cleared for this command.
            $savedApoFlags = @{ RUSTFLAGS = $env:RUSTFLAGS; CARGO_ENCODED_RUSTFLAGS = $env:CARGO_ENCODED_RUSTFLAGS }
            try {
                [System.Environment]::SetEnvironmentVariable('RUSTFLAGS', $null, 'Process')
                [System.Environment]::SetEnvironmentVariable('CARGO_ENCODED_RUSTFLAGS', $null, 'Process')
                Write-Step 'cargo build --release --locked -p crossfx-apo --lib (apo workspace)'
                Invoke-Tool $cargo.Source @('build', '--release', '--locked', '-p', 'crossfx-apo', '--lib', '--target-dir', (Join-Path $root 'target')) '' (Join-Path $root 'apo')
            } finally {
                foreach ($name in $savedApoFlags.Keys) {
                    [System.Environment]::SetEnvironmentVariable($name, $savedApoFlags[$name], 'Process')
                }
            }
        }
    } finally {
        foreach ($name in $saved.Keys) {
            # $null removes a variable that was not set before.
            [System.Environment]::SetEnvironmentVariable($name, $saved[$name], 'Process')
        }
    }
    $exe = Join-Path $root 'target\release\crossfx.exe'
    $helper = Join-Path $root 'target\release\crossfx-driver-setup.exe'
    $msiActions = Join-Path $root 'target\release\crossfx_msi_actions.dll'
    $apoDll = Join-Path $root 'target\release\crossfx_apo.dll'
    $apoHelper = Join-Path $root 'target\release\crossfx-apo-setup.exe'
}
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
    throw "$exe does not exist"
}

# The binary has to be this tree's: `crossfx --version` prints "crossfx <version>", and the
# crash-test build's "crossfx <version> (crash-test build, not for release)" (section 4.8); each
# form takes only its own, so -Binary never packs a crash-test crossfx.exe into another build.
$said = Get-VersionOutput $exe
$wantSaid = if ($CrashTest) { "crossfx $treeVersion (crash-test build, not for release)" } else { "crossfx $treeVersion" }
if ($said -cne $wantSaid) {
    throw "build-windows.ps1: $exe says '$said', not '$wantSaid' (Cargo.toml is at $treeVersion); refusing to pack it"
}
Write-Host "$exe --version: $said"
$imports = Get-ImportedDlls $exe
Write-Host "imports: $($imports -join ', ')"
$runtime = @($imports | Where-Object { $_ -match '^(vcruntime|msvcp|concrt)\d' })
if ($runtime.Count -gt 0) {
    throw ("$exe needs $($runtime -join ', '), which Windows does not include; build it with " +
        "RUSTFLAGS='-C target-feature=+crt-static', as this script does")
}

if ($installers) {
    foreach ($file in @($helper, $msiActions, $apoDll, $apoHelper)) {
        if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
            throw "$file does not exist"
        }
    }
    # The helper, built here or beside -Binary, is this tree's: it says "CrossFX <version>", never
    # FxSound LLC's product name (fix round 1 of wave 3a, pc6: -Binary's helper is checked too).
    $helperSaid = Get-VersionOutput $helper
    if ($helperSaid -cne "CrossFX $treeVersion") {
        throw "build-windows.ps1: $helper says '$helperSaid', but Cargo.toml is at $treeVersion"
    }
    Write-Host "$helper --version: $helperSaid"
    # T-B6: the helper runs elevated from Inno's {tmp} and from CrossFX's folder, and the DLL
    # inside msiexec, so both find their static imports in System32 only; the helper delay-loads
    # what is not a KnownDLL, before which its first call restricts the search for the rest. The
    # DLL's one import that is not a KnownDLL, msi.dll, is loaded in msiexec's process before it.
    Assert-HardenedImage $helper -DelayLoaded (Get-HardeningDelayLoaded $root)
    # T-B4: the packed helper is not the CI-only build, and refuses that build's flags by name.
    Assert-NoCiOnlyMarker 'the helper' @($helper)
    Assert-CiFlagsRefused $helper
    if ($CiHelper) {
        $CiHelper = (Resolve-Path -LiteralPath $CiHelper).Path
        $problem = Get-CiHelperProblem (Get-VersionOutput $CiHelper) $treeVersion
        if ($problem) {
            throw "build-windows.ps1: -CiHelper $CiHelper is not the CI-only helper the legs need: $problem"
        }
        Write-Host "$CiHelper --version: $(Get-VersionOutput $CiHelper)"
        Assert-HardenedImage $CiHelper -DelayLoaded (Get-HardeningDelayLoaded $root)
    }
    # The DLL asks the APO helper's own code what this computer can have, so it delay-loads the
    # helper's pair (crates\crossfx-msi-actions\build.rs; a test holds the two lists together).
    Assert-HardenedImage $msiActions -DelayLoaded (Get-ApoSetupDelayLoaded $root) -AlsoAllowed @('msi.dll')
    # T-B6/T-B7: the APO helper and DLL (R4-D43): a PE32+ x64 image each, no C runtime DLL, the
    # hardened DependentLoadFlags, the APO helper's own delay-loaded pair and asInvoker manifest,
    # its version the tree's, and it refuses --dll by name before doing anything.
    foreach ($image in @($apoDll, $apoHelper)) {
        $pe = Read-PeImage $image
        $machine = [BitConverter]::ToUInt16($pe.Bytes, [BitConverter]::ToInt32($pe.Bytes, 0x3C) + 4)
        if (-not $pe.Is64 -or $machine -ne 0x8664) {
            throw ("T-B7: $(Split-Path -Leaf $image) is not an x64 PE32+ image (machine 0x{0:x4})" -f $machine)
        }
    }
    $apoHelperSaid = Get-VersionOutput $apoHelper
    $apoVersionProblem = Get-ApoHelperVersionProblem $apoHelperSaid $treeVersion
    if ($apoVersionProblem) {
        throw "build-windows.ps1: $apoHelper --version: $apoVersionProblem; Cargo.toml is at $treeVersion"
    }
    Write-Host "$apoHelper --version: $apoHelperSaid"
    Assert-HardenedImage $apoHelper -DelayLoaded (Get-ApoSetupDelayLoaded $root)
    Assert-ApoHelperManifest $apoHelper
    Assert-HardenedImage $apoDll
    $dllCheck = New-Object System.Diagnostics.ProcessStartInfo
    $dllCheck.FileName = $apoHelper
    $dllCheck.Arguments = 'plan --dll'
    $dllCheck.UseShellExecute = $false
    $dllCheck.RedirectStandardOutput = $true
    $dllCheck.RedirectStandardError = $true
    $dllCheck.CreateNoWindow = $true
    $dllProcess = [System.Diagnostics.Process]::Start($dllCheck)
    try {
        $dllOut = $dllProcess.StandardOutput.ReadToEndAsync()
        $dllErr = $dllProcess.StandardError.ReadToEndAsync()
        if (-not $dllProcess.WaitForExit(30000)) {
            $dllProcess.Kill()
            throw 'T-B7: crossfx-apo-setup.exe plan --dll did not end within 30 s'
        }
        $dllErrText = $dllErr.Result
        $null = $dllOut.Result
        if ($dllProcess.ExitCode -ne 10 -or $dllErrText -notmatch '--dll') {
            throw "T-B7: crossfx-apo-setup.exe plan --dll exited $($dllProcess.ExitCode) and did not refuse --dll by name"
        }
    } finally {
        $dllProcess.Dispose()
    }
    foreach ($scriptName in @('crossfx.iss', 'crossfx.wxs')) {
        $scriptText = [System.IO.File]::ReadAllText((Join-Path $here $scriptName))
        if ($scriptText -match '(?<![A-Za-z0-9_])--dll(?![A-Za-z0-9_])') {
            throw "T-B7: $scriptName passes or names the --dll option; no installer argument names a DLL"
        }
    }
    Write-Host 'T-B7 crossfx-apo-setup.exe refuses --dll by name; no installer script passes --dll'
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
        $copied[(Join-Path $stage "presets\$($set[0])\$($file.Name)")] = "assets/presets/$($set[0])/$($file.Name)"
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
    $copied[(Join-Path $stage $name)] = $notices[$name].Replace('\', '/')
}

# README.txt with Windows line ends and a byte-order mark, so that every editor opens its
# Russian half as UTF-8.
$readme = [System.IO.File]::ReadAllText((Join-Path $here 'README.txt'), [System.Text.Encoding]::UTF8)
$readme = $readme.Replace("`r`n", "`n").Replace("`n", "`r`n")
[System.IO.File]::WriteAllText((Join-Path $stage 'README.txt'), $readme, (New-Object System.Text.UTF8Encoding $true))

# NOTICE, the credits and the third-party components in one document, as NOTICE.txt in the same
# form, in all three files: Windows line ends and a byte-order mark. The driver's own notice is
# drivers\fxvad\NOTICE.txt, which is another file.
$noticeText = [System.IO.File]::ReadAllText((Join-Path $root 'NOTICE'), [System.Text.Encoding]::UTF8)
$noticeText = $noticeText.Replace("`r`n", "`n").Replace("`n", "`r`n")
[System.IO.File]::WriteAllText((Join-Path $stage 'NOTICE.txt'), $noticeText, (New-Object System.Text.UTF8Encoding $true))

$staged = @(Get-ChildItem -LiteralPath $stage -Recurse -File | Sort-Object FullName)
foreach ($file in $staged) {
    Write-Host ("  {0,10}  {1}" -f $file.Length, $file.FullName.Substring($stage.Length + 1))
}
$stagedRelative = @($staged | ForEach-Object { $_.FullName.Substring($stage.Length + 1) })
Assert-NoForeignFiles 'the stage' $stagedRelative
Assert-NoApoFiles 'the stage' $stagedRelative

# --------------------------------------------------- the driver's tree, staged apart (installers)

# From fetch-fxvad.ps1's checked output only, never fetched here: copied file by file, by the
# names the installers pack (F1), with the repository's NOTICE.txt beside the licences; then the
# staged copy is checked again by fetch-fxvad.ps1 -CheckDir (the placed sizes and SHA-256, and,
# with the package, catalog membership under the manifest's signtool policy, D27), so that both
# installers are built from a checked tree (T-B9's stage half; T-B2 ties the setup program to it).
$fetch = Join-Path $here 'fetch-fxvad.ps1'
$driverNotice = Join-Path $here 'fxvad\NOTICE.txt'
$licenceNames = @('LICENSE', 'license.rtf', 'NOTICE.txt')
$packageNames = @('fxvad.inf', 'fxvad.sys', 'fxvadntamd64.cat')

function Copy-FxvadTree([string]$to, [switch]$Package) {
    $fromDrivers = Join-Path $FxvadDir 'drivers\fxvad'
    $toDrivers = Join-Path $to 'drivers\fxvad'
    New-Item -ItemType Directory -Path $toDrivers -Force | Out-Null
    foreach ($name in @('LICENSE', 'license.rtf')) {
        Copy-Item -LiteralPath (Join-Path $fromDrivers $name) -Destination (Join-Path $toDrivers $name)
    }
    Copy-Item -LiteralPath $driverNotice -Destination (Join-Path $toDrivers 'NOTICE.txt')
    if ($Package) {
        New-Item -ItemType Directory -Path (Join-Path $toDrivers 'x64') | Out-Null
        foreach ($name in $packageNames) {
            Copy-Item -LiteralPath (Join-Path $fromDrivers "x64\$name") -Destination (Join-Path $toDrivers "x64\$name")
        }
    }
    $arguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $fetch, '-Manifest', $fxvadManifestPath, '-CheckDir', $to)
    if (-not $Package) {
        $arguments += @('-Only', 'licences')
    }
    if ($FxvadTestHooks) {
        $arguments += @('-TestHooks', (Resolve-Path -LiteralPath $FxvadTestHooks).Path)
    }
    $log = Join-Path $work "check-$(Split-Path -Leaf $to).log"
    Invoke-Tool (Join-Path $PSHOME 'powershell.exe') $arguments $log
}

$driverStage = $null
$licenceStage = $null
$driverFiles = @()
if ($installers -and $FxvadDir) {
    if ($Driver -or $CiVariants) {
        $driverStage = Join-Path $work 'stage-driver'
        Write-Step "The driver's tree, from $FxvadDir, checked in $driverStage"
        Copy-FxvadTree $driverStage -Package
        $driverFiles = @(Get-ChildItem -LiteralPath $driverStage -Recurse -File | Sort-Object FullName)
        $driverRelative = @($driverFiles | ForEach-Object { $_.FullName.Substring($driverStage.Length + 1) })
        $wantDriver = @($licenceNames | ForEach-Object { "drivers\fxvad\$_" }) + @($packageNames | ForEach-Object { "drivers\fxvad\x64\$_" })
        if (@(Compare-Object ($wantDriver | Sort-Object) ($driverRelative | Sort-Object)).Count -gt 0) {
            throw "the driver's staged tree is not the six files the installers pack: $($driverRelative -join ', ')"
        }
        foreach ($file in $driverFiles) {
            Write-Host ("  {0,10}  {1}" -f $file.Length, $file.FullName.Substring($driverStage.Length + 1))
        }
    }
    # The licences alone, for a .msi without the driver (DriverLicenceDir): from the same output.
    $licenceStage = Join-Path $work 'stage-licences'
    Write-Step "The driver's licences, from $FxvadDir, checked in $licenceStage"
    Copy-FxvadTree $licenceStage
    # NOTICE.txt is the repository's, compared with the commit below like the stage's notices.
    foreach ($tree in @($driverStage, $licenceStage) | Where-Object { $_ }) {
        $copied[(Join-Path $tree 'drivers\fxvad\NOTICE.txt')] = 'packaging/windows/fxvad/NOTICE.txt'
    }
}

# The repository's bytes, which are what the Linux packages of the same commit carry. A checkout
# converts the line ends of a text file when core.autocrlf says so (true is Git for Windows'
# default, and GitHub's Windows images'), and the presets and licences are stored with LF.
# .gitattributes exempts them (-text), so this is the check that nothing slipped past it: the blob
# id of each staged file's bytes as they are (`git hash-object --no-filters`) against the commit's
# (`git ls-tree`). In CI a difference fails the build; elsewhere it is a warning, since a
# developer's uncommitted edit is packed as it is.
$tree = Invoke-Git (@('ls-tree', '-r', '-z', 'HEAD', '--') + @($copied.Values))
$ids = Invoke-Git (@('hash-object', '--no-filters', '--') + @($copied.Keys))
if ($null -eq $tree -or $null -eq $ids) {
    if ($inCi) {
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
    $stagedIds = @($ids.Split("`n") | ForEach-Object { $_.Trim() } | Where-Object { $_ })
    $names = @($copied.Keys)
    $different = New-Object System.Collections.Generic.List[string]
    for ($i = 0; $i -lt $names.Count; $i++) {
        $want = $committed[$copied[$names[$i]]]
        if ($i -ge $stagedIds.Count -or $null -eq $want -or $stagedIds[$i] -ne $want) {
            $different.Add($names[$i].Substring($work.Length + 1))
        }
    }
    if ($different.Count -gt 0) {
        $lines = @("Not the commit's bytes: $($different -join ', ').",
            'Line ends converted on checkout (core.autocrlf), or edits not committed.')
        if ($inCi) {
            throw ($lines -join ' ')
        }
        Write-LoudWarning "Staged files differ from the commit" $lines
    } else {
        Write-Host "$($names.Count) presets and notices are the commit's bytes"
    }
}

# T-B10: no shipped build is the crash-test build (section 4.8; the owner's DR-6 (b)). Every file
# the installers and the .zip are built from - the stage, the driver's staged tree, the helper and
# the custom-action DLL - is scanned for the crash-test feature's marker, and a hit fails the
# build; the .zip is scanned again from its entries below, the .msi's administrative image by
# check-msi-image.ps1. The crash-test build itself is held the other way round: its crossfx.exe
# must carry the marker (so the scan is known to see it), and nothing else may.
Write-Step 'T-B10: no file is the crash-test build''s, unless this is that build'
$scanned = New-Object System.Collections.Generic.List[string]
foreach ($path in @($stage, $driverStage, $licenceStage)) {
    if ($path) {
        $scanned.Add($path)
    }
}
if ($installers) {
    $scanned.Add($helper)
    $scanned.Add($msiActions)
    $scanned.Add($apoDll)
    $scanned.Add($apoHelper)
}
$scannedWhat = if ($installers) { 'the stage, the driver''s staged tree, the helpers, the APO DLL and the custom-action DLL' } else { 'the stage' }
if ($CrashTest) {
    # The stage's files one by one, crossfx.exe apart; the other folders and files whole.
    $stagedExe = Join-Path $stage 'crossfx.exe'
    $others = New-Object System.Collections.Generic.List[string]
    foreach ($file in (Get-FolderFiles $stage).Values) {
        if ($file.Path -ne $stagedExe) {
            $others.Add($file.Path)
        }
    }
    foreach ($path in $scanned) {
        if ($path -ne $stage) {
            $others.Add($path)
        }
    }
    Assert-CrashTestBinary $stagedExe $others.ToArray()
} else {
    Assert-NoCrashTestMarker $scannedWhat $scanned.ToArray()
}
# T-B4's other half: nothing the installers and the .zip are built from is the helper's CI-only
# build (rev 2 section 6.3): its marker in none of them.
Assert-NoCiOnlyMarker $scannedWhat $scanned.ToArray()

# T-B5: no image of the tree's, the stage's or the installers' is FxSound LLC's artwork. The images
# the binaries embed and the icon both installers show come from assets\.
Write-Step 'T-B5: no image is FxSound LLC''s'
Add-Type -AssemblyName System.Drawing
$imageExtensions = @('.png', '.ico', '.svg', '.bmp', '.gif', '.jpg', '.jpeg', '.cur')
$images = @(@(Get-ChildItem -LiteralPath (Join-Path $root 'assets') -Recurse -File) + @(Get-ChildItem -LiteralPath $stage -Recurse -File) |
    Where-Object { $imageExtensions -contains $_.Extension.ToLowerInvariant() } | ForEach-Object { $_.FullName })
if ($images -notcontains $icon) {
    $images += $icon
}
Assert-NoFxSoundArtwork $images $root

$artefacts = New-Object System.Collections.Generic.List[string]

# ------------------------------------------------------------------------------- the installers

# The stage's files as the .msi lays them out: @{ '<relative path, lower case>' = 'CrossFX' }.
# In 1.2.0 every x64 form also carries the APO helper and the DLL staged as crossfx_apo.dll.new
# (R4-D43); the stage and the .zip carry neither.
function Get-StageMsiExpectation {
    $expected = @{}
    foreach ($relative in $stagedRelative) {
        $expected[$relative.ToLowerInvariant()] = 'CrossFX'
    }
    $expected['crossfx-driver-setup.exe'] = 'CrossFX'
    $expected['crossfx-apo-setup.exe'] = 'CrossFX'
    $expected['crossfx_apo.dll.new'] = 'CrossFX'
    return $expected
}

function Invoke-Iscc([string]$outputDir, [string]$outputBase, [string]$manifest, [string[]]$defines, [string]$log) {
    Invoke-Tool $iscc @(
        "/DAppVersion=$appVersion",
        "/DAppVersionNumeric=$numeric.0",
        "/DStageDir=$stage",
        # Never staged: the .zip packs the stage and carries no helper or APO file (crossfx.iss,
        # HelperFile, ApoDllFile, ApoHelperFile).
        "/DHelperFile=$helper",
        "/DApoDllFile=$apoDll",
        "/DApoHelperFile=$apoHelper",
        "/DIconFile=$icon",
        "/DOutputDir=$outputDir",
        "/DOutputBaseFilename=$outputBase",
        "/DOutputManifestFile=$manifest"
        $defines
        (Join-Path $here 'crossfx.iss')
    ) -log $log
}

# One .msi. -Driver: the driver-bearing form over the checked driver tree, with the licence page's
# lead paragraph; -LicenceDir: the form without it that carries the driver's licences for a record
# an earlier build left (DriverLicenceDir); -CiServer: CI's server build (never uploaded).
function Invoke-WixBuild([string]$msi, [string]$label, [switch]$WithDriver, [string]$LicenceDir, [switch]$CiServer) {
    $rtf = Join-Path $work "license-$label.rtf"
    $license = [System.IO.File]::ReadAllText((Join-Path $root 'LICENSE'), [System.Text.Encoding]::UTF8)
    $lead = if ($WithDriver) { $MsiDriverLicenceLead } else { '' }
    [System.IO.File]::WriteAllText($rtf, (ConvertTo-Rtf $license $lead), (New-Object System.Text.ASCIIEncoding))
    $defines = @()
    if ($WithDriver) {
        $defines += @('-d', 'Fxvad=1', '-d', "DriverStageDir=$driverStage")
        if ($CiServer) {
            $defines += @('-d', 'CiServerDriverTest=1')
        }
    } elseif ($LicenceDir) {
        $defines += @('-d', "DriverLicenceDir=$LicenceDir")
    }
    # One statement per line inside @( ): PowerShell flattens their output into one argument list.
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
        # Never staged, as for the setup program; every form of the .msi installs them too.
        '-d', "HelperFile=$helper",
        '-d', "MsiActionsFile=$msiActions",
        '-d', "ApoDllFile=$apoDll",
        '-d', "ApoHelperFile=$apoHelper",
        '-intermediatefolder', (Join-Path $work "wix-$label"),
        '-pdb', (Join-Path $work "$label.wixpdb"),
        '-o', $msi
        $defines
        (Join-Path $here 'crossfx.wxs')
    ) -log (Join-Path $work "wix-$label.log")

    # The Windows Installer SDK's consistency checks (ICEs), as Orca runs them: on a copy of the
    # package, installing nothing. ICE61 is the warning AllowSameVersionUpgrades always raises.
    Invoke-Tool $wix.Path @(
        'msi', 'validate',
        '-acceptEula', 'wix7',
        '-sice', 'ICE61',
        '-pdb', (Join-Path $work "$label.wixpdb"),
        '-intermediateFolder', (Join-Path $work "ice-$label"),
        $msi
    ) -log (Join-Path $work "ice-$label.log")

    $productVersion = @(Get-MsiColumn $msi 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductVersion''')[0]
    if ($productVersion -ne $numeric) {
        throw "the .msi's ProductVersion is $productVersion, not $numeric"
    }
}

# T-B2, T-B4m and T-B7 over one built .msi: its tables read once (Read-MsiFacts), held to the
# stage (Get-StageMsiExpectation), the driver's licences and package, and the form's rules.
function Assert-BuiltMsi([string]$msi, [switch]$WithDriver, [string]$LicenceDir, [switch]$CiServer) {
    $expected = Get-StageMsiExpectation
    if ($WithDriver -or $LicenceDir) {
        foreach ($licence in $licenceNames) {
            $expected["drivers\fxvad\$($licence.ToLowerInvariant())"] = 'CrossFX'
        }
    }
    if ($WithDriver) {
        foreach ($package in $packageNames) {
            $expected["drivers\fxvad\x64\$package"] = 'CrossFX'
        }
    }
    Assert-MsiForm (Split-Path -Leaf $msi) (Read-MsiFacts $msi) $expected -WithDriver:$WithDriver -CiServer:$CiServer
}

# T-B2, T-B4 and T-B7 over one built setup program: the stage, the driver helper and the APO's
# helper and DLL in every form (R4-D43).
function Assert-SetupForm([string]$setup, [string]$manifest, [switch]$WithDriver, [switch]$CiServer, [switch]$UpgradeTest, [switch]$CrashTest) {
    $expected = @($staged | ForEach-Object { $_.FullName }) + @($helper, $apoDll, $apoHelper)
    if ($WithDriver) {
        $expected += @($driverFiles | ForEach-Object { $_.FullName })
    }
    Assert-InnoPayload $setup $manifest $expected
    Assert-SetupDescription $setup -CiServer:$CiServer -UpgradeTest:$UpgradeTest -CrashTest:$CrashTest
}

if ($installers) {
    $driverDefines = @()
    if ($Driver) {
        $driverDefines = @("/DDriverStageDir=$driverStage")
    }
    if ($UpgradeStamp) {
        $driverDefines += '/DUpgradeTestBuild=1'
    }
    if ($CrashTest) {
        $driverDefines += '/DCrashTestBuild=1'
    }

    # ---------------------------------------------------------------------- the setup program

    $setup = Join-Path $dist "$base-setup.exe"
    $setupManifest = Join-Path $work 'setup-manifest.txt'
    Write-Step "Inno Setup: $setup"
    Invoke-Iscc $dist "$base-setup" $setupManifest $driverDefines (Join-Path $work 'iscc.log')
    Assert-SetupForm $setup $setupManifest -WithDriver:$Driver -UpgradeTest:$UpgradeStamp -CrashTest:$CrashTest
    $artefacts.Add($setup)

    # ------------------------------------------------------------ the Windows Installer package

    # The crash-test build makes the setup program only (T-M8a installs it over the gate's
    # setup.exe install, and the gate's setup.exe puts the ordinary build back): no .msi.
    if (-not $CrashTest) {
        $msi = Join-Path $dist "$base.msi"
        Write-Step "WiX: $msi"
        $msiLicences = if ($Driver) { $null } else { $licenceStage }
        Invoke-WixBuild $msi 'msi' -WithDriver:$Driver -LicenceDir $msiLicences
        Assert-BuiltMsi $msi -WithDriver:$Driver -LicenceDir $msiLicences

        # T-B3 and T-B9's second half (CI only, a GitHub-hosted runner): the .msi's administrative
        # image, every file against the stage, the driver's files against the manifest and the package
        # against its catalog (check-msi-image.ps1). It fails the build, and so the job before any
        # upload; the setup program is tied to the same checked stage by T-B2.
        if ($AdminImage) {
            $image = Join-Path ([System.IO.Path]::GetFullPath($AdminImage)) (Split-Path -Leaf $work)
            $arguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', (Join-Path $here 'check-msi-image.ps1'),
                '-Msi', $msi, '-ImageDir', $image, '-StageDir', $stage, '-HelperFile', $helper,
                '-ApoDllFile', $apoDll, '-ApoHelperFile', $apoHelper)
            if ($Driver) {
                $arguments += @('-DriverStageDir', $driverStage)
            } else {
                $arguments += @('-LicenceDir', $licenceStage)
            }
            Write-Step "T-B3, T-B9: the administrative image of $(Split-Path -Leaf $msi)"
            Invoke-Tool (Join-Path $PSHOME 'powershell.exe') $arguments (Join-Path $work 'check-msi-image.log')
            $msiImageChecked = $true
        }
        $artefacts.Add($msi)
    }

    # ------------------------------------------------- the CI-only installers (never uploaded)

    if ($CiVariants) {
        # Under target\, never in dist\: no upload step names this folder, and every name says
        # what it is (driver design rev 2 section 6.3, rev 3 section 7.2; T-B4, T-B4m).
        $ciOnly = Join-Path $work 'ci-only'
        New-Item -ItemType Directory -Path $ciOnly | Out-Null
        Write-Step "CI-only installers in $ciOnly"
        # With -CiHelper the helper's CI-only build goes into these four in place of the published
        # one (T-C0's branch A runs through them); $helper is put back below.
        $publishedHelper = $helper
        if ($CiHelper) {
            $helper = $CiHelper
            Write-Host "the CI-only installers carry the CI-only helper $CiHelper"
        }
        $ciSetup = Join-Path $ciOnly 'crossfx-ci-server-test-setup.exe'
        $ciSetupManifest = Join-Path $work 'ci-server-setup-manifest.txt'
        Invoke-Iscc $ciOnly 'crossfx-ci-server-test-setup' $ciSetupManifest @("/DDriverStageDir=$driverStage", '/DCiServerDriverTest=1') (Join-Path $work 'iscc-ci-server.log')
        Assert-SetupForm $ciSetup $ciSetupManifest -WithDriver -CiServer
        foreach ($form in @(@('crossfx-ci-server-test.msi', 'ci-server'), @('crossfx-ci-server-test-rebuild.msi', 'ci-server-rebuild'))) {
            $ciMsi = Join-Path $ciOnly $form[0]
            Invoke-WixBuild $ciMsi $form[1] -WithDriver -CiServer
            Assert-BuiltMsi $ciMsi -WithDriver -CiServer
        }
        $codes = @(@('crossfx-ci-server-test.msi', 'crossfx-ci-server-test-rebuild.msi') | ForEach-Object {
                @(Get-MsiColumn (Join-Path $ciOnly $_) 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductCode''')[0]
            })
        if ($codes[0] -eq $codes[1]) {
            throw "the second CI server .msi has the first one's product code $($codes[0]); T-C4m's same-version upgrade needs another"
        }
        $ciNoDriver = Join-Path $ciOnly 'crossfx-ci-nodriver.msi'
        Invoke-WixBuild $ciNoDriver 'ci-nodriver' -LicenceDir $licenceStage
        Assert-BuiltMsi $ciNoDriver -LicenceDir $licenceStage
        $helper = $publishedHelper
        foreach ($file in @(Get-ChildItem -LiteralPath $ciOnly -File)) {
            Write-Host ("  {0,12:N0}  {1}" -f $file.Length, $file.Name)
        }
    }
}

# ------------------------------------------------------------------------------------- the zip

if ($lite) {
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

    Assert-LiteZip $zip $base $stagedRelative
    Assert-NoCrashTestMarkerInZip $zip
    $artefacts.Add($zip)
}

# ---------------------------------------------------------------------------------- the sums

Write-Step 'SHA-256'
foreach ($artifact in $artefacts) {
    $name = Split-Path -Leaf $artifact
    $hash = Get-FileSha256 $artifact
    [System.IO.File]::WriteAllText("$artifact.sha256", "$hash  $name`n", (New-Object System.Text.UTF8Encoding $false))
    Write-Host ("{0}  {1}  ({2:N0} bytes)" -f $hash, $name, (Get-Item -LiteralPath $artifact).Length)
}

# What this run built, written by the run itself and only once everything above passed: CI
# uploads it beside the packages as an artefact of its own (never one named package-*), and
# release.yml's publish job reads it (T-R10: no release from a run whose Windows build had
# -CrashTest or -UpgradeStamp, or whose version stamp carries their suffix; T-R8: the driver both
# installers carry or neither). sha= is the checked-out commit the build is of (the word 'unknown'
# outside a git checkout and outside CI; a release record must name a commit). event=,
# dispatched-ref= and dispatched-at= are the run's own GITHUB_EVENT_NAME, GITHUB_REF and GITHUB_SHA:
# in a run given a ref (the gate kit's T-M8a repeat, a release.yml dispatch) they name the branch
# the run was started from and its head, another commit than sha=. t-b10-stage=passed says T-B10's
# scan of the stage, the driver's tree, the helper and the DLL passed (inverted: the crash-test
# build's own check); admin-image-checks=passed that check-msi-image.ps1 passed on the published .msi's
# administrative image (T-B3, T-B9, T-B10), which the publish job requires of every record that
# lists a .msi. One key=value per line, ASCII, LF.
$record = @(
    'schema=1',
    "edition=$Edition",
    "driver=$(([bool]$Driver).ToString().ToLowerInvariant())",
    "apo=$(if ($installers) { 'included' } else { 'absent' })",
    "ci-variants=$(([bool]$CiVariants).ToString().ToLowerInvariant())",
    "upgrade-stamp=$(([bool]$UpgradeStamp).ToString().ToLowerInvariant())",
    "crash-test=$(([bool]$CrashTest).ToString().ToLowerInvariant())",
    "binary-given=$(([bool]$Binary).ToString().ToLowerInvariant())",
    "tree-version=$treeVersion",
    "app-version=$appVersion",
    "file-version=$Version",
    "release-build=$(($env:CROSSFX_RELEASE_BUILD -eq '1').ToString().ToLowerInvariant())",
    "event=$($env:GITHUB_EVENT_NAME)",
    "dispatched-ref=$($env:GITHUB_REF)",
    "sha=$($builtCommit.Commit)",
    "dispatched-at=$($builtCommit.DispatchedAt)",
    "t-b10-stage=$(if ($CrashTest) { 'inverted' } else { 'passed' })",
    "admin-image-checks=$(if ($msiImageChecked) { 'passed' } else { 'not-run' })"
) + @($artefacts | ForEach-Object { "artefact=$(Split-Path -Leaf $_)" })
[System.IO.File]::WriteAllText((Join-Path $work 'build-record.txt'), (($record -join "`n") + "`n"), (New-Object System.Text.ASCIIEncoding))
Write-Host "Build record: $(Join-Path $work 'build-record.txt')"

foreach ($artifact in $artefacts) {
    Write-Output $artifact
}
