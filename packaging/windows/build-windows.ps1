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
        README.txt

    The installers add the driver helper (never staged: the .zip packs the stage) and, with the
    driver, the driver tree, staged apart from the stage (crossfx.iss's DriverStageDir,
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
             driver's licences and notice in CrossFX, the package files only in FxvadDriver;
             each file's SHA-256 the staged one's; no fxdevcon*, DfxInstall* or DfxSetupDrv*.
      T-B4   the .zip: the stage and nothing else, no driver file, no licence of the driver, no
             helper, no custom-action DLL; the published setup program built without
             CiServerDriverTest (its version information says so).
      T-B4m  the published .msi built without CiServerDriverTest (no CI-only action); without the
             driver no package file and no driver feature, but the helper.
      T-B5   no image this tree ships, nor the installers' icon, equals FxSound LLC's artwork,
             byte for byte or by decoded pixels.
      T-B6   crossfx.exe, the helper and the DLL import no C runtime DLL; the helper and the DLL
             are linked with /DEPENDENTLOADFLAG:0x800; the helper's static imports are KnownDLLs,
             API sets or the allowed list, and the DLLs crossfx_hardening::dll::DELAY_LOADED names
             are delay-loaded.
      T-B7   no APO in any build (D25): no APO DLL or setup in the stage or either installer, no
             APO action or binary in the .msi.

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
    [switch]$CiVariants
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

# The manifest's top-level bundle = true | false (packaging\windows\fxvad\manifest.toml; the keys
# before its first table).
function Get-ManifestBundle([string]$manifest) {
    foreach ($line in [System.IO.File]::ReadAllLines($manifest)) {
        $t = $line.Trim()
        if ($t.StartsWith('[')) {
            break
        }
        if ($t -match '^bundle\s*=\s*(true|false)\s*(#.*)?$') {
            return ($Matches[1] -eq 'true')
        }
    }
    throw "$manifest has no top-level bundle = true or false"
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

function Get-Sha256Hex([byte[]]$bytes) {
    $h = [System.Security.Cryptography.SHA256]::Create()
    try { return (-join ($h.ComputeHash($bytes) | ForEach-Object { $_.ToString('x2') })) } finally { $h.Dispose() }
}

function Get-FileSha256([string]$path) {
    return (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
}

# ---------------------------------------------------------------- the PE images' tables (T-B6)

# The parts of a PE image the checks read: its bytes, whether it is PE32+, its data directories
# and a map from a relative virtual address to a file offset.
function Read-PeImage([string]$path) {
    $bytes = [System.IO.File]::ReadAllBytes($path)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    if ([BitConverter]::ToUInt32($bytes, $pe) -ne 0x00004550) {
        throw "$path is not a Windows executable"
    }
    $coff = $pe + 4
    $sectionCount = [BitConverter]::ToUInt16($bytes, $coff + 2)
    $optionalSize = [BitConverter]::ToUInt16($bytes, $coff + 16)
    $optional = $coff + 20
    $is64 = ([BitConverter]::ToUInt16($bytes, $optional) -eq 0x20B)
    # The data directories follow the optional header's fixed part, 96 bytes for PE32 and 112 for
    # PE32+.
    $directories = $optional + $(if ($is64) { 112 } else { 96 })
    $directoryCount = [BitConverter]::ToUInt32($bytes, $directories - 4)
    $sections = $optional + $optionalSize
    $image = @{
        Path = $path
        Bytes = $bytes
        Is64 = $is64
        Directories = $directories
        DirectoryCount = $directoryCount
        Sections = $sections
        SectionCount = $sectionCount
    }
    return $image
}

# The file offset of a relative virtual address of $image.
function Get-PeOffset($image, [uint32]$rva) {
    $bytes = $image.Bytes
    for ($i = 0; $i -lt $image.SectionCount; $i++) {
        $header = $image.Sections + 40 * $i
        $virtual = [BitConverter]::ToUInt32($bytes, $header + 12)
        $size = [Math]::Max([BitConverter]::ToUInt32($bytes, $header + 8), [BitConverter]::ToUInt32($bytes, $header + 16))
        if ($rva -ge $virtual -and $rva -lt $virtual + $size) {
            return [int]($rva - $virtual + [BitConverter]::ToUInt32($bytes, $header + 20))
        }
    }
    throw "$($image.Path) has an address outside its sections"
}

# Data directory $index of $image as @(rva, size); @(0, 0) where the image has none.
function Get-PeDirectory($image, [int]$index) {
    if ($index -ge $image.DirectoryCount) {
        return @([uint32]0, [uint32]0)
    }
    $at = $image.Directories + 8 * $index
    return @([BitConverter]::ToUInt32($image.Bytes, $at), [BitConverter]::ToUInt32($image.Bytes, $at + 4))
}

function Get-PeString($image, [uint32]$rva) {
    $start = Get-PeOffset $image $rva
    $end = $start
    while ($image.Bytes[$end] -ne 0) {
        $end++
    }
    return [System.Text.Encoding]::ASCII.GetString($image.Bytes, $start, $end - $start)
}

# The DLLs a PE image imports, read from its import directory (directory 1:
# IMAGE_IMPORT_DESCRIPTORs, 20 bytes each, up to the one whose name is zero).
function Get-ImportedDlls([string]$path) {
    $image = Read-PeImage $path
    $names = New-Object System.Collections.Generic.List[string]
    $importRva = (Get-PeDirectory $image 1)[0]
    if ($importRva -eq 0) {
        return @()
    }
    for ($descriptor = Get-PeOffset $image $importRva; ; $descriptor += 20) {
        $nameRva = [BitConverter]::ToUInt32($image.Bytes, $descriptor + 12)
        if ($nameRva -eq 0) {
            break
        }
        $names.Add((Get-PeString $image $nameRva))
    }
    return $names.ToArray()
}

# The DLLs a PE image delay-loads (directory 13: IMAGE_DELAYLOAD_DESCRIPTORs, 32 bytes each, the
# name's address the second field, up to the one whose name is zero).
function Get-DelayLoadedDlls([string]$path) {
    $image = Read-PeImage $path
    $names = New-Object System.Collections.Generic.List[string]
    $delayRva = (Get-PeDirectory $image 13)[0]
    if ($delayRva -eq 0) {
        return @()
    }
    for ($descriptor = Get-PeOffset $image $delayRva; ; $descriptor += 32) {
        $nameRva = [BitConverter]::ToUInt32($image.Bytes, $descriptor + 4)
        if ($nameRva -eq 0) {
            break
        }
        $names.Add((Get-PeString $image $nameRva))
    }
    return $names.ToArray()
}

# The image's DependentLoadFlags, from its load configuration (directory 10): the 16 bits at
# offset 78 of IMAGE_LOAD_CONFIG_DIRECTORY64 (54 of the 32-bit one), what the linker's
# /DEPENDENTLOADFLAG writes; 0 where the structure is too short to hold it or there is none.
function Get-DependentLoadFlags([string]$path) {
    $image = Read-PeImage $path
    $configRva = (Get-PeDirectory $image 10)[0]
    if ($configRva -eq 0) {
        return 0
    }
    $at = Get-PeOffset $image $configRva
    $size = [BitConverter]::ToUInt32($image.Bytes, $at)
    $field = if ($image.Is64) { 78 } else { 54 }
    if ($size -lt $field + 2) {
        return 0
    }
    return [int][BitConverter]::ToUInt16($image.Bytes, $at + $field)
}

# The C runtime DLLs that come with the Visual C++ Redistributable and not with Windows.
function Get-RuntimeImports([string]$path) {
    return @(Get-ImportedDlls $path | Where-Object { $_ -match '^(vcruntime|msvcp|concrt)\d' })
}

# The KnownDLLs of Windows 10 1703 and later (HKLM\SYSTEM\CurrentControlSet\Control\Session
# Manager\KnownDLLs; the WOW64 and ARM64EC entries left out): the loader maps these from its
# own section objects and never searches an image's folder for them. With ntdll.dll, which every
# process has mapped before its first import, and the API sets (api-ms-*, ext-ms-*), which the
# loader resolves through its schema, never by a file search, they are the static imports an
# elevated helper may have (rev 2 section 3.2.1, "DLL loading"; T-B6).
$KnownDlls = @(
    'advapi32.dll', 'clbcatq.dll', 'combase.dll', 'comdlg32.dll', 'coml2.dll', 'difxapi.dll',
    'gdi32.dll', 'gdiplus.dll', 'imagehlp.dll', 'imm32.dll', 'kernel32.dll', 'msctf.dll',
    'msvcrt.dll', 'normaliz.dll', 'nsi.dll', 'ole32.dll', 'oleaut32.dll', 'rpcrt4.dll',
    'sechost.dll', 'setupapi.dll', 'shcore.dll', 'shell32.dll', 'shlwapi.dll', 'user32.dll',
    'wldap32.dll', 'ws2_32.dll'
)
# Beyond the KnownDLLs, the allowed list: ntdll.dll (above) and nothing else. A new static import
# that is neither fails the build: delay-load it (crossfx_hardening::dll::DELAY_LOADED and the
# helper's build script), or, if it has to be static, add it here with the reason.
$AllowedStaticImports = @('ntdll.dll')

# crossfx_hardening::dll::DELAY_LOADED, read from its source: the one list (a test holds the
# helper's build script to it as well).
function Get-HardeningDelayLoaded {
    $source = [System.IO.File]::ReadAllText((Join-Path $root 'crates\crossfx-hardening\src\dll.rs'))
    $m = [regex]::Match($source, 'pub const DELAY_LOADED: \[&str; (\d+)\] = \[([^\]]*)\];')
    if (-not $m.Success) {
        throw 'crates\crossfx-hardening\src\dll.rs has no DELAY_LOADED list'
    }
    $names = @([regex]::Matches($m.Groups[2].Value, '"([^"]+)"') | ForEach-Object { $_.Groups[1].Value })
    if ($names.Count -ne [int]$m.Groups[1].Value -or $names.Count -eq 0) {
        throw "crossfx_hardening::dll::DELAY_LOADED was not read whole"
    }
    return $names
}

# T-B6 for an image that runs elevated or inside msiexec: no C runtime DLL; DependentLoadFlags
# 0x800 (crossfx_hardening::dll::DEPENDENT_LOAD_FLAG); with -DelayLoaded, those DLLs delay-loaded
# and not imported statically, and every static import a KnownDLL, an API set or on the allowed
# list (with -AlsoAllowed added for that image).
function Assert-HardenedImage([string]$path, [string[]]$DelayLoaded = @(), [string[]]$AlsoAllowed = @()) {
    $name = Split-Path -Leaf $path
    $runtime = @(Get-RuntimeImports $path)
    if ($runtime.Count -gt 0) {
        throw "T-B6: $name needs $($runtime -join ', '); it must link the C runtime statically"
    }
    $flags = Get-DependentLoadFlags $path
    if ($flags -ne 0x800) {
        throw ("T-B6: $name has DependentLoadFlags 0x{0:x}, not 0x800 (/DEPENDENTLOADFLAG:0x800, LOAD_LIBRARY_SEARCH_SYSTEM32)" -f $flags)
    }
    $static = @(Get-ImportedDlls $path | ForEach-Object { $_.ToLowerInvariant() })
    $delayed = @(Get-DelayLoadedDlls $path | ForEach-Object { $_.ToLowerInvariant() })
    $allowed = @($KnownDlls + $AllowedStaticImports + @($AlsoAllowed | ForEach-Object { $_.ToLowerInvariant() }))
    $stray = @($static | Where-Object { $_ -notmatch '^(api|ext)-ms-' -and $allowed -notcontains $_ })
    if ($stray.Count -gt 0) {
        throw "T-B6: $name imports $($stray -join ', ') statically: neither a KnownDLL, an API set nor on the allowed list"
    }
    # Each listed DLL is delay-loaded or not imported at all (the linker drops a /DELAYLOAD whose
    # DLL the image calls nothing of, LNK4199), never statically: nothing of theirs may load before
    # the helper's first call restricts the search. At least one is delay-loaded, or the link flags
    # were lost.
    foreach ($dll in $DelayLoaded) {
        if ($static -contains $dll) {
            throw "T-B6: $name imports $dll statically; crossfx_hardening::dll::DELAY_LOADED has it delay-loaded"
        }
    }
    if ($DelayLoaded.Count -gt 0 -and @($DelayLoaded | Where-Object { $delayed -contains $_ }).Count -eq 0) {
        throw "T-B6: $name delay-loads none of $($DelayLoaded -join ', ')"
    }
    $unused = @($DelayLoaded | Where-Object { $delayed -notcontains $_ })
    if ($unused.Count -gt 0) {
        Write-Host "T-B6 ${name}: not imported at all: $($unused -join ', ')"
    }
    Write-Host ("T-B6 {0}: DependentLoadFlags 0x{1:x}; static: {2}; delay-loaded: {3}" -f $name, $flags, ($static -join ', '), ($delayed -join ', '))
}

# ------------------------------------------------------------------------ the artwork (T-B5)

# FxSound LLC's artwork that this tree once had, by SHA-256 of the file and of each decoded frame
# ("<width>x<height>:" and the SHA-256 of that text and the frame's 32-bit ARGB pixels, row by
# row; Get-ImagePixelHashes). Read from the repository's history: the old icon
# assets/windows/fxsound.ico (dropped in 09231dc), assets/images/fxsound.png and fxsound_large.png
# (82d4223), "FxSound Logo*", "FxSound * Bars*" and logo-* (4e0f1e8), the old tray icons
# com.fxsound.FxSound-*.svg (09231dc). No shipped image may equal any of them (rev 2 T-B5).
$FxSoundArtworkFiles = @(
    '627158237fcd0ff42bed4f1729b82b9a3ca3dd4e553da097c6fe661e7d99305d', # FxSound Black Bars.svg
    '08bd130fe16001fe4a8f98a10845d7da40f89bc4a8ede3b98c4fcd5a167f56a6', # FxSound Logo White.png
    'f1d2481348a038d0c1053672d1b1f8ea372b7dc47fb7568b1cce1fc52c412d13', # FxSound Logo.svg, logo-white.svg
    'b733e889be846984eef09ff65a82bda265a53b719abb78afa817c886597be795', # FxSound White Bars.png
    '7f0e1e878f9d9f1356b49f23452e35720153537baee49817ff2d0201211325cc', # FxSound White Bars.svg
    '1ac91fe2dbe264e1973234a1e6b12464aab42eec57683b6a9bb36697ce6d2c04', # com.fxsound.FxSound-off.svg
    'c167c5c7ccd266d514eb4d879dfa40d979994a35abc6f7c142498618182b0699', # com.fxsound.FxSound-on.svg
    '2bd17b9af48e7087afb967d8fcbc927f21e871b53210f69a599bbdec953a7df4', # com.fxsound.FxSound-processing.svg
    'e46965906259fcd0089ef0ca8ca803e398b0fe096342788c26c2ac2b847da199', # fxsound.ico
    'd77d29f4b45d44bb1372ebe8a5300bd7440c07d0574574d9e8ef74e01ebe9d45', # fxsound.png
    '434580d31ef3274c57d7045799c77378179851ab22ca4b661bd6e89a9eee78cf', # fxsound_large.png
    'c00f511bb9663f094cb2a09f6d8c04e978fa5d4c427aec95f33429319d23a344', # logo-black.svg
    'cb6d3f8cf9a8243c248f1bb1bff4e3e404037664871041c52297b964c017d047', # logo-blue.svg
    '0b0bc9bacd6231d5d8fe214266b3d1a6bd0a33c244555241f06f271908249c16', # logo-red.png
    '380110fc87606d531d9e4856214a8ef44135dba6c64b9ff1cdb5237b220439f7', # logo-red.svg
    '4a624f691ac7c3adf48203de334e19e4121651aff94b9c279ec3a1af0a967608'  # logo-white.png
)
$FxSoundArtworkPixels = @(
    '701x101:392763c8347bf1783f3a4fd4f61c3437237f948bfdb47aadc234fb12b2cc6cda', # FxSound Logo White.png
    '300x220:7e6194e30e5599e495a43d730ec1e2420908575b61bc54ef0bb1562356720789', # FxSound White Bars.png
    '16x16:ae24400475b70aa16699ec41aa72745d21c9518afd922cb7a4ad7ebaf70261d8',   # fxsound.ico
    '24x24:2a285b3256a0cd952bf4a1b22102ea2d595477aaeabf954c0a4834d816e743c1',   # fxsound.ico
    '32x32:2516a068fad92b0c8908c07f2727909a7bcdf83163104b00e734910c5399d5e5',   # fxsound.ico
    '48x48:b6519d66a6fb29e31ca6dd2eaf6fbc3107bfa9021770d4b606010eaf9dbe0696',   # fxsound.ico
    '64x64:7551155947940bce49cf60d4550b6c0a7c860aaa8515b02bdf57645ab72bf5f2',   # fxsound.ico
    '128x128:239153c9a8c471e7c909b237120a081ffa41c77682e3f762c069d3a883874131', # fxsound.ico
    '256x256:3482158ab391fbf09b859171cf581d45515e96abb6eedae3311468c0da0a8623', # fxsound.ico, fxsound_large.png
    '32x32:23ff8f104880595240a8b47c0b33cb2d5cdd998732d1b1c0ce526042ce85d3ac',   # fxsound.png
    '266x40:a68013b72765ac8a0338c235522b654751180353a36ec2752d81243aa9af4089',  # logo-red.png
    '266x40:65077f26da5c54ac80b2dbb8796c72fd447221689cfe36588912b5e02ad75046'   # logo-white.png
)

function Get-BitmapPixelHash([System.Drawing.Bitmap]$bitmap) {
    $w = $bitmap.Width
    $h = $bitmap.Height
    $copy = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    try {
        $g = [System.Drawing.Graphics]::FromImage($copy)
        try {
            $g.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceCopy
            $g.DrawImage($bitmap, 0, 0, $w, $h)
        } finally {
            $g.Dispose()
        }
        $rect = New-Object System.Drawing.Rectangle 0, 0, $w, $h
        $data = $copy.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        try {
            $pixels = New-Object byte[] ($w * $h * 4)
            for ($y = 0; $y -lt $h; $y++) {
                [System.Runtime.InteropServices.Marshal]::Copy([IntPtr]($data.Scan0.ToInt64() + $y * $data.Stride), $pixels, $y * $w * 4, $w * 4)
            }
        } finally {
            $copy.UnlockBits($data)
        }
        # The SHA-256 of "<w>x<h>:" followed by the pixels, without joining two arrays.
        $head = [System.Text.Encoding]::ASCII.GetBytes("${w}x${h}:")
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try {
            [void]$sha.TransformBlock($head, 0, $head.Length, $null, 0)
            [void]$sha.TransformFinalBlock($pixels, 0, $pixels.Length)
            $digest = -join ($sha.Hash | ForEach-Object { $_.ToString('x2') })
        } finally {
            $sha.Dispose()
        }
        return "${w}x${h}:$digest"
    } finally {
        $copy.Dispose()
    }
}

function Test-PngSignature([byte[]]$bytes) {
    return ($bytes.Length -ge 8 -and $bytes[0] -eq 0x89 -and $bytes[1] -eq 0x50 -and $bytes[2] -eq 0x4E -and $bytes[3] -eq 0x47)
}

function Get-DecodedPixelHash([byte[]]$bytes) {
    $stream = New-Object System.IO.MemoryStream (, $bytes)
    try {
        $bitmap = New-Object System.Drawing.Bitmap $stream
        try { return (Get-BitmapPixelHash $bitmap) } finally { $bitmap.Dispose() }
    } finally {
        $stream.Dispose()
    }
}

# The decoded-pixel hashes of an image: one for a PNG, BMP, GIF or JPEG; one per frame of an
# .ico (each frame a PNG, or a DIB decoded as a one-frame icon). None for an SVG, which T-B5
# compares by its bytes.
function Get-ImagePixelHashes([string]$path) {
    Add-Type -AssemblyName System.Drawing
    $bytes = [System.IO.File]::ReadAllBytes($path)
    $out = New-Object System.Collections.Generic.List[string]
    $extension = [System.IO.Path]::GetExtension($path).ToLowerInvariant()
    if ($extension -eq '.ico' -or $extension -eq '.cur') {
        if ($bytes.Length -lt 6 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0) {
            throw "T-B5: $path is not an icon"
        }
        $count = [BitConverter]::ToUInt16($bytes, 4)
        for ($i = 0; $i -lt $count; $i++) {
            $entry = 6 + 16 * $i
            $size = [BitConverter]::ToInt32($bytes, $entry + 8)
            $offset = [BitConverter]::ToInt32($bytes, $entry + 12)
            $frame = New-Object byte[] $size
            [Array]::Copy($bytes, $offset, $frame, 0, $size)
            if (Test-PngSignature $frame) {
                $out.Add((Get-DecodedPixelHash $frame))
            } else {
                # A one-frame icon of this entry, which System.Drawing.Icon decodes with its mask.
                $one = New-Object byte[] (22 + $size)
                [Array]::Copy($bytes, 0, $one, 0, 4)
                $one[4] = 1
                [Array]::Copy($bytes, $entry, $one, 6, 12)
                [Array]::Copy([BitConverter]::GetBytes([int]22), 0, $one, 18, 4)
                [Array]::Copy($frame, 0, $one, 22, $size)
                $stream = New-Object System.IO.MemoryStream (, $one)
                try {
                    $icon = New-Object System.Drawing.Icon $stream
                    try {
                        $bitmap = $icon.ToBitmap()
                        try { $out.Add((Get-BitmapPixelHash $bitmap)) } finally { $bitmap.Dispose() }
                    } finally {
                        $icon.Dispose()
                    }
                } finally {
                    $stream.Dispose()
                }
            }
        }
    } elseif (@('.png', '.bmp', '.gif', '.jpg', '.jpeg') -contains $extension) {
        $out.Add((Get-DecodedPixelHash $bytes))
    }
    return , $out.ToArray()
}

# T-B5 over the images given: none may be FxSound LLC's artwork, by bytes or by pixels.
function Assert-NoFxSoundArtwork([string[]]$images) {
    $checked = 0
    foreach ($path in $images) {
        $name = $path.Substring($root.Length).TrimStart('\')
        if ($FxSoundArtworkFiles -contains (Get-FileSha256 $path)) {
            throw "T-B5: $name is FxSound LLC's artwork, byte for byte"
        }
        foreach ($pixels in (Get-ImagePixelHashes $path)) {
            if ($FxSoundArtworkPixels -contains $pixels) {
                throw "T-B5: $name has a frame of FxSound LLC's artwork ($pixels)"
            }
        }
        $checked++
    }
    Write-Host "T-B5: $checked images, none of them FxSound LLC's artwork"
}

# ---------------------------------------------------------------------------- the .msi's tables

# Reads columns of an .msi's table through the Windows Installer automation interface, which
# opens the database read-only and registers nothing: one string per row, or, with -Columns
# above 1, one array of strings per row.
function Get-MsiRows([string]$msi, [string]$query, [int]$Columns = 1) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $database = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, @($msi, 0))
    $view = $database.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $database, @($query))
    $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null) | Out-Null
    $rows = New-Object System.Collections.Generic.List[object]
    while ($true) {
        $record = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
        if ($null -eq $record) {
            break
        }
        $cells = @(for ($c = 1; $c -le $Columns; $c++) {
                [string]$record.GetType().InvokeMember('StringData', 'GetProperty', $null, $record, @($c))
            })
        if ($Columns -eq 1) {
            $rows.Add($cells[0])
        } else {
            # A method's argument is never unrolled: the row goes in as one array.
            $rows.Add([object[]]$cells)
        }
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($record)
    }
    $view.GetType().InvokeMember('Close', 'InvokeMethod', $null, $view, $null) | Out-Null
    foreach ($com in @($view, $database, $installer)) {
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($com)
    }
    return , $rows.ToArray()
}

function Get-MsiColumn([string]$msi, [string]$query) {
    # The rows as strings, one by one (Get-MsiRows hands its array over whole).
    return (Get-MsiRows $msi $query)
}

# The long name of a Directory or File table's name column: "short|long", or "target:source"
# for a directory, whose target half is where it installs.
function Get-MsiLongName([string]$value) {
    $target = ($value -split ':')[0]
    return ($target -split '\|')[-1]
}

# The .msi's files as @{ '<folder>\<name>' (from INSTALLFOLDER down, lower case) = @{ Feature;
# Component; Directory } }: File joined with Component (Directory_) and FeatureComponents, and the
# folder followed up the Directory table to INSTALLFOLDER. A file outside INSTALLFOLDER or in no
# feature, or in two, fails.
function Get-MsiPayload([string]$msi) {
    $parents = @{}
    foreach ($row in (Get-MsiRows $msi 'SELECT `Directory`, `Directory_Parent`, `DefaultDir` FROM `Directory`' 3)) {
        $parents[$row[0]] = @{ Parent = $row[1]; Name = (Get-MsiLongName $row[2]) }
    }
    $componentDirectory = @{}
    foreach ($row in (Get-MsiRows $msi 'SELECT `Component`, `Directory_` FROM `Component`' 2)) {
        $componentDirectory[$row[0]] = $row[1]
    }
    $componentFeatures = @{}
    foreach ($row in (Get-MsiRows $msi 'SELECT `Feature_`, `Component_` FROM `FeatureComponents`' 2)) {
        if ($componentFeatures.ContainsKey($row[1])) {
            throw "T-B2: the .msi's component $($row[1]) is in the features $($componentFeatures[$row[1]]) and $($row[0])"
        }
        $componentFeatures[$row[1]] = $row[0]
    }
    $payload = @{}
    foreach ($row in (Get-MsiRows $msi 'SELECT `File`, `Component_`, `FileName` FROM `File`' 3)) {
        $component = $row[1]
        $directory = $componentDirectory[$component]
        $parts = New-Object System.Collections.Generic.List[string]
        $d = $directory
        while ($d -and $d -ne 'INSTALLFOLDER') {
            if (-not $parents.ContainsKey($d)) {
                throw "T-B2: the .msi's file $($row[0]) is in $directory, outside CrossFX's folder"
            }
            $parts.Insert(0, $parents[$d].Name)
            $d = $parents[$d].Parent
        }
        if ($d -ne 'INSTALLFOLDER') {
            throw "T-B2: the .msi's file $($row[0]) is in $directory, outside CrossFX's folder"
        }
        $parts.Add((Get-MsiLongName $row[2]))
        $relative = (($parts | Where-Object { $_ -and $_ -ne '.' }) -join '\').ToLowerInvariant()
        if (-not $componentFeatures.ContainsKey($component)) {
            throw "T-B2: the .msi's file $relative is in no feature"
        }
        if ($payload.ContainsKey($relative)) {
            throw "T-B2: the .msi installs $relative twice"
        }
        $payload[$relative] = @{ Feature = $componentFeatures[$component]; Component = $component; Directory = $directory; File = $row[0] }
    }
    return $payload
}

# T-B2 over a built .msi: exactly the expected files, each in the expected feature;
# $expected = @{ '<relative path, lower case>' = '<feature>' }.
function Assert-MsiPayload([string]$msi, [hashtable]$expected) {
    $name = Split-Path -Leaf $msi
    $payload = Get-MsiPayload $msi
    $problems = New-Object System.Collections.Generic.List[string]
    foreach ($path in $expected.Keys) {
        if (-not $payload.ContainsKey($path)) {
            $problems.Add("missing $path")
        } elseif ($payload[$path].Feature -ne $expected[$path]) {
            $problems.Add("$path in the feature $($payload[$path].Feature), not $($expected[$path])")
        }
    }
    foreach ($path in $payload.Keys) {
        if (-not $expected.ContainsKey($path)) {
            $problems.Add("unexpected $path (feature $($payload[$path].Feature))")
        }
    }
    if ($problems.Count -gt 0) {
        throw "T-B2: $name's tables are not the stage's: $($problems -join '; ')"
    }
    $byFeature = $payload.Values | Group-Object { $_.Feature } | ForEach-Object { "$($_.Name) $($_.Count)" }
    Write-Host "T-B2 ${name}: $($payload.Count) files by folder and name ($($byFeature -join ', '))"
}

# ------------------------------------------------------------------------- the payload checks

# The names nothing CrossFX builds may carry (rev 2 T-B2): FxSound LLC's own installer tools.
$ForeignToolPattern = '^(fxdevcon|dfxinstall|dfxsetupdrv)'
# An APO's file (D25, T-B7): crossfx_apo.dll, crossfx-apo-setup.exe or anything named so.
$ApoPattern = '(^|[-_.])apo([-_.]|$)'

# T-B2 and T-B7 over a list of relative paths a payload holds.
function Assert-NoForeignFiles([string]$what, [string[]]$paths) {
    foreach ($path in $paths) {
        $leaf = ($path -split '[\\/]')[-1]
        if ($leaf -match $ForeignToolPattern) {
            throw "T-B2: $what holds $path, an FxSound LLC installer tool"
        }
        if ($leaf -match $ApoPattern) {
            throw "T-B7: $what holds $path; no 1.1.0 build carries an APO (D25)"
        }
    }
}

# The setup program's manifest (Inno's OutputManifestFile): @{ '<source path, lower case>' =
# '<SHA-256>' }.
function Read-InnoManifest([string]$path) {
    $lines = [System.IO.File]::ReadAllLines($path, [System.Text.Encoding]::UTF8)
    if ($lines.Count -lt 1) {
        throw "T-B2: $path is empty"
    }
    $header = $lines[0].Split("`t")
    $sourceColumn = [Array]::IndexOf($header, 'SourceFilename')
    $shaColumn = [Array]::IndexOf($header, 'SHA256Sum')
    if ($sourceColumn -lt 0 -or $shaColumn -lt 0) {
        throw "T-B2: $path has no SourceFilename and SHA256Sum columns: $($lines[0])"
    }
    $files = @{}
    foreach ($line in ($lines | Select-Object -Skip 1)) {
        if (-not $line) {
            continue
        }
        $cells = $line.Split("`t")
        $files[[System.IO.Path]::GetFullPath($cells[$sourceColumn]).ToLowerInvariant()] = $cells[$shaColumn].ToLowerInvariant()
    }
    return $files
}

# T-B2 over the setup program: the files compiled into it are exactly $expected (full paths), each
# with the SHA-256 the file has on disk, which is the stage's.
function Assert-InnoPayload([string]$setup, [string]$manifest, [string[]]$expected) {
    $name = Split-Path -Leaf $setup
    $packed = Read-InnoManifest $manifest
    $want = @{}
    foreach ($file in $expected) {
        $want[[System.IO.Path]::GetFullPath($file).ToLowerInvariant()] = $file
    }
    $problems = New-Object System.Collections.Generic.List[string]
    foreach ($key in $want.Keys) {
        if (-not $packed.ContainsKey($key)) {
            $problems.Add("missing $($want[$key])")
        } elseif ($packed[$key] -ne (Get-FileSha256 $want[$key])) {
            $problems.Add("$($want[$key]) packed with SHA-256 $($packed[$key]), not the staged file's")
        }
    }
    foreach ($key in $packed.Keys) {
        if (-not $want.ContainsKey($key)) {
            $problems.Add("unexpected $key")
        }
    }
    if ($problems.Count -gt 0) {
        throw "T-B2: $name's files are not the stage's: $($problems -join '; ')"
    }
    Assert-NoForeignFiles $name @($packed.Keys)
    Write-Host "T-B2 ${name}: $($packed.Count) files compiled in, each the staged file"
}

# The file's FileDescription, from its version information.
function Get-FileDescription([string]$path) {
    # Trimmed: Inno pads the version strings with spaces.
    return ([string][System.Diagnostics.FileVersionInfo]::GetVersionInfo($path).FileDescription).Trim()
}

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

# ------------------------------------------------------------------- what this run may build

$lite = ($Edition -ne 'installers')
$installers = ($Edition -ne 'lite')
$repoManifest = Join-Path $here 'fxvad\manifest.toml'

if (-not $installers -and ($Driver -or $FxvadDir -or $CiVariants -or $FxvadManifest -or $FxvadTestHooks)) {
    # The lite job never sees the driver: no fetch-fxvad.ps1 output, no helper (section 3.9, T-B4).
    throw 'the lite edition carries no driver, no driver licence and no helper: -Driver, -FxvadDir, -CiVariants, -FxvadManifest and -FxvadTestHooks are for the installers'
}
if (($Driver -or $CiVariants) -and -not $FxvadDir) {
    throw '-Driver and -CiVariants need -FxvadDir, fetch-fxvad.ps1''s checked output; nothing is fetched here'
}
if ($FxvadTestHooks -and -not $FxvadManifest) {
    throw '-FxvadTestHooks replaces the signature checks and goes only with a fixture -FxvadManifest'
}
if ($inCi -and ($FxvadManifest -or $FxvadTestHooks)) {
    throw 'CI builds the installers from the repository manifest''s checked files only: -FxvadManifest and -FxvadTestHooks are a local test build''s'
}
$fxvadManifestPath = if ($FxvadManifest) { (Resolve-Path -LiteralPath $FxvadManifest).Path } else { $repoManifest }

# The driver for both installers or neither (section 3.9): in CI only where the manifest and the
# run allow it. A tag build follows the reviewed manifest (bundle = true only after the release
# gate, T-U1), and a workflow_dispatch run may opt in (its input driver: true); a push or
# pull-request build never carries it (rev 2 section 3.9).
if ($inCi -and $installers) {
    $bundle = Get-ManifestBundle $repoManifest
    if ($env:GITHUB_REF_TYPE -eq 'tag') {
        if ($bundle -and -not $Driver) {
            throw 'a tag build with bundle = true in the manifest carries the driver in both installers: pass -Driver'
        }
        if (-not $bundle -and $Driver) {
            throw 'a tag build with bundle = false in the manifest carries no driver (the release gate has not passed, section 7.4)'
        }
    } elseif ($env:GITHUB_EVENT_NAME -ne 'workflow_dispatch' -and $Driver) {
        throw "a $($env:GITHUB_EVENT_NAME) build never carries the driver; only a tag build with bundle = true or a workflow_dispatch run with driver: true"
    }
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

$what = if ($installers -and $Driver) { "$Edition, with FxSound LLC's driver" } elseif ($installers) { "$Edition, without the driver" } else { $Edition }
Write-Step "CrossFX $treeVersion (files named $base; edition $what)"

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
    # The driver helper every installer carries (crossfx.iss's HelperFile, driver design rev 3 D2)
    # and the .msi's custom actions: those built beside the given binary.
    $helper = Join-Path (Split-Path -Parent $exe) 'crossfx-driver-setup.exe'
    $msiActions = Join-Path (Split-Path -Parent $exe) 'crossfx_msi_actions.dll'
    if ($installers) {
        foreach ($beside in @($helper, $msiActions)) {
            if (-not (Test-Path -LiteralPath $beside -PathType Leaf)) {
                throw "$beside does not exist: -Binary needs crossfx-driver-setup.exe and crossfx_msi_actions.dll beside it for the installers"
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
        Invoke-Tool $cargo.Source $cargoArgs
        if ($installers) {
            # The driver helper (driver design rev 3 section 3.2 item 4): its own binary of the
            # workspace, with the same static C runtime. Its build script compiles in the package's
            # hashes from packaging\windows\fxvad\manifest.toml and links it with the DLL search
            # restricted to System32 (/DEPENDENTLOADFLAG:0x800, the non-KnownDLLs delay-loaded).
            Write-Step 'cargo build --release --locked -p crossfx-driver-setup'
            Invoke-Tool $cargo.Source @('build', '--release', '--locked', '-p', 'crossfx-driver-setup', '--bin', 'crossfx-driver-setup')
            # The .msi's custom actions (crossfx.wxs, MsiActionsFile; section 3.5 item 5), the same
            # static C runtime and /DEPENDENTLOADFLAG:0x800. Every form of the build makes it, so
            # that a build without the driver checks it too; only a .msi with the driver packs it.
            Write-Step 'cargo build --release --locked -p crossfx-msi-actions'
            Invoke-Tool $cargo.Source @('build', '--release', '--locked', '-p', 'crossfx-msi-actions', '--lib')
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
}
if (-not (Test-Path -LiteralPath $exe -PathType Leaf)) {
    throw "$exe does not exist"
}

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

if ($installers) {
    foreach ($file in @($helper, $msiActions)) {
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
    Assert-HardenedImage $helper -DelayLoaded (Get-HardeningDelayLoaded)
    Assert-HardenedImage $msiActions -AlsoAllowed @('msi.dll')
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

$staged = @(Get-ChildItem -LiteralPath $stage -Recurse -File | Sort-Object FullName)
foreach ($file in $staged) {
    Write-Host ("  {0,10}  {1}" -f $file.Length, $file.FullName.Substring($stage.Length + 1))
}
$stagedRelative = @($staged | ForEach-Object { $_.FullName.Substring($stage.Length + 1) })
Assert-NoForeignFiles 'the stage' $stagedRelative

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
    $FxvadDir = (Resolve-Path -LiteralPath $FxvadDir).Path
    if (-not (Test-Path -LiteralPath (Join-Path $FxvadDir 'fetch-fxvad.out') -PathType Leaf)) {
        throw "$FxvadDir is not fetch-fxvad.ps1's output (no fetch-fxvad.out): the driver's files come from its checked output only"
    }
    $hasPackage = Test-Path -LiteralPath (Join-Path $FxvadDir 'drivers\fxvad\x64') -PathType Container
    if (($Driver -or $CiVariants) -and -not $hasPackage) {
        throw "$FxvadDir holds the driver's licences only (fetch-fxvad.ps1 -Only licences); -Driver and -CiVariants need the package"
    }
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
Assert-NoFxSoundArtwork $images

$artefacts = New-Object System.Collections.Generic.List[string]

# ------------------------------------------------------------------------------- the installers

# The stage's files as the .msi lays them out: @{ '<relative path, lower case>' = 'CrossFX' }.
function Get-StageMsiExpectation {
    $expected = @{}
    foreach ($relative in $stagedRelative) {
        $expected[$relative.ToLowerInvariant()] = 'CrossFX'
    }
    $expected['crossfx-driver-setup.exe'] = 'CrossFX'
    return $expected
}

function Invoke-Iscc([string]$outputDir, [string]$outputBase, [string]$manifest, [string[]]$defines, [string]$log) {
    Invoke-Tool $iscc @(
        "/DAppVersion=$treeVersion",
        "/DAppVersionNumeric=$numeric.0",
        "/DStageDir=$stage",
        # Never staged: the .zip packs the stage and carries no helper (crossfx.iss, HelperFile).
        "/DHelperFile=$helper",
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
        $defines += @('-d', 'Fxvad=1', '-d', "DriverStageDir=$driverStage", '-d', "MsiActionsFile=$msiActions")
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
        # Never staged, as for the setup program; every form of the .msi installs it too.
        '-d', "HelperFile=$helper",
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

# T-B2, T-B4m and T-B7 over one built .msi.
function Assert-MsiForm([string]$msi, [switch]$WithDriver, [string]$LicenceDir, [switch]$CiServer) {
    $name = Split-Path -Leaf $msi
    $expected = Get-StageMsiExpectation
    if ($WithDriver -or $LicenceDir) {
        foreach ($licence in $licenceNames) {
            $expected["drivers\fxvad\$($licence.ToLowerInvariant())"] = 'CrossFX'
        }
    }
    if ($WithDriver) {
        foreach ($package in $packageNames) {
            $expected["drivers\fxvad\x64\$package"] = 'FxvadDriver'
        }
    }
    Assert-MsiPayload $msi $expected
    $features = @(Get-MsiColumn $msi 'SELECT `Feature` FROM `Feature`' | Sort-Object)
    $wantFeatures = @(@('CrossFX') + $(if ($WithDriver) { @('FxvadDriver') } else { @() }) | Sort-Object)
    if (@(Compare-Object $wantFeatures $features).Count -gt 0) {
        throw "T-B2: $name's features are $($features -join ', '), not $($wantFeatures -join ', ')"
    }
    $binaries = @(Get-MsiColumn $msi 'SELECT `Name` FROM `Binary`')
    $actions = @(Get-MsiColumn $msi 'SELECT `Action` FROM `CustomAction`')
    # T-B7: no APO anywhere in the package (D25): no binary, action or file of one.
    foreach ($item in @($binaries + $actions)) {
        # The identifiers are PascalCase: Apo as a word of one (ApoInstall, CrossFxApo), or APO.
        if ($item -cmatch 'Apo([A-Z_0-9]|$)|(^|_)apo|APO') {
            throw "T-B7: $name has $item; no 1.1.0 build carries an APO (D25)"
        }
    }
    Assert-NoForeignFiles $name @((Get-MsiPayload $msi).Keys)
    # The custom-action DLL only where the driver's actions are, WiX's own in every form.
    $wantDll = [bool]$WithDriver
    if (($binaries -contains 'CrossFxMsiActions') -ne $wantDll) {
        throw "T-B4m: $name $(if ($wantDll) { 'lacks' } else { 'has' }) crossfx_msi_actions.dll (Binary CrossFxMsiActions)"
    }
    if (@($binaries | Where-Object { $_ -like 'Wix4UtilCA_*' }).Count -ne 1) {
        throw "T-B4m: $name does not carry WiX's Util custom actions once: $($binaries -join ', ')"
    }
    # T-B4m: the CI-only actions only in CI's server build.
    $ciActions = @($actions | Where-Object { $_ -like 'Ci*' })
    if ($CiServer -and $ciActions.Count -eq 0) {
        throw "T-B4m: $name is CI's server build but has no CI-only action"
    }
    if (-not $CiServer -and $ciActions.Count -gt 0) {
        throw "T-B4m: $name has CI-only actions ($($ciActions -join ', ')); it was built with CiServerDriverTest"
    }
    $bundled = @(Get-MsiColumn $msi 'SELECT `Value` FROM `Registry` WHERE `Name` = ''FxvadBundled''')
    $wantBundled = if ($WithDriver) { '#1' } else { '#0' }
    if ($bundled.Count -ne 1 -or $bundled[0] -ne $wantBundled) {
        throw "T-B4m: $name writes FxvadBundled = $($bundled -join ', '), not $wantBundled"
    }
    Write-Host "T-B4m/T-B7 ${name}: features $($features -join ', '); binaries $($binaries -join ', '); $($actions.Count) custom actions, none of them an APO's$(if ($CiServer) { '' } else { ' or CI-only' })"
}

# T-B2, T-B4 and T-B7 over one built setup program.
function Assert-SetupForm([string]$setup, [string]$manifest, [switch]$WithDriver, [switch]$CiServer) {
    $expected = @($staged | ForEach-Object { $_.FullName }) + @($helper)
    if ($WithDriver) {
        $expected += @($driverFiles | ForEach-Object { $_.FullName })
    }
    Assert-InnoPayload $setup $manifest $expected
    $description = Get-FileDescription $setup
    $ciDescription = 'CrossFX Setup (CI-only server test build, never published)'
    if ($CiServer) {
        if ($description -cne $ciDescription) {
            throw "T-B4: $(Split-Path -Leaf $setup) is CI's server build but says '$description'"
        }
    } elseif ($description -cne 'CrossFX Setup') {
        throw "T-B4: $(Split-Path -Leaf $setup) says '$description'; the published setup program is built without CiServerDriverTest"
    }
}

if ($installers) {
    $driverDefines = @()
    if ($Driver) {
        $driverDefines = @("/DDriverStageDir=$driverStage")
    }

    # ---------------------------------------------------------------------- the setup program

    $setup = Join-Path $dist "$base-setup.exe"
    $setupManifest = Join-Path $work 'setup-manifest.txt'
    Write-Step "Inno Setup: $setup"
    Invoke-Iscc $dist "$base-setup" $setupManifest $driverDefines (Join-Path $work 'iscc.log')
    Assert-SetupForm $setup $setupManifest -WithDriver:$Driver
    $artefacts.Add($setup)

    # ------------------------------------------------------------ the Windows Installer package

    $msi = Join-Path $dist "$base.msi"
    Write-Step "WiX: $msi"
    $msiLicences = if ($Driver) { $null } else { $licenceStage }
    Invoke-WixBuild $msi 'msi' -WithDriver:$Driver -LicenceDir $msiLicences
    Assert-MsiForm $msi -WithDriver:$Driver -LicenceDir $msiLicences
    $artefacts.Add($msi)

    # ------------------------------------------------- the CI-only installers (never uploaded)

    if ($CiVariants) {
        # Under target\, never in dist\: no upload step names this folder, and every name says
        # what it is (driver design rev 2 section 6.3, rev 3 section 7.2; T-B4, T-B4m).
        $ciOnly = Join-Path $work 'ci-only'
        New-Item -ItemType Directory -Path $ciOnly | Out-Null
        Write-Step "CI-only installers in $ciOnly"
        $ciSetup = Join-Path $ciOnly 'crossfx-ci-server-test-setup.exe'
        $ciSetupManifest = Join-Path $work 'ci-server-setup-manifest.txt'
        Invoke-Iscc $ciOnly 'crossfx-ci-server-test-setup' $ciSetupManifest @("/DDriverStageDir=$driverStage", '/DCiServerDriverTest=1') (Join-Path $work 'iscc-ci-server.log')
        Assert-SetupForm $ciSetup $ciSetupManifest -WithDriver -CiServer
        foreach ($form in @(@('crossfx-ci-server-test.msi', 'ci-server'), @('crossfx-ci-server-test-rebuild.msi', 'ci-server-rebuild'))) {
            $ciMsi = Join-Path $ciOnly $form[0]
            Invoke-WixBuild $ciMsi $form[1] -WithDriver -CiServer
            Assert-MsiForm $ciMsi -WithDriver -CiServer
        }
        $codes = @(@('crossfx-ci-server-test.msi', 'crossfx-ci-server-test-rebuild.msi') | ForEach-Object {
                @(Get-MsiColumn (Join-Path $ciOnly $_) 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductCode''')[0]
            })
        if ($codes[0] -eq $codes[1]) {
            throw "the second CI server .msi has the first one's product code $($codes[0]); T-C4m's same-version upgrade needs another"
        }
        $ciNoDriver = Join-Path $ciOnly 'crossfx-ci-nodriver.msi'
        Invoke-WixBuild $ciNoDriver 'ci-nodriver' -LicenceDir $licenceStage
        Assert-MsiForm $ciNoDriver -LicenceDir $licenceStage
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

    # T-B4: the .zip is the stage and nothing else, read back from the archive: no driver file, no
    # licence of the driver, no helper and no custom-action DLL (rev 2 T-B4, section 2.7).
    $archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entries = @($archive.Entries | Where-Object { $_.Name } | ForEach-Object { $_.FullName })
    } finally {
        $archive.Dispose()
    }
    $wantEntries = @($stagedRelative | ForEach-Object { "$base/" + $_.Replace('\', '/') })
    $difference = @(Compare-Object ($wantEntries | Sort-Object) ($entries | Sort-Object))
    if ($difference.Count -gt 0) {
        throw "T-B4: the .zip is not the stage: $($difference | Out-String)"
    }
    foreach ($entry in $entries) {
        $leaf = ($entry -split '/')[-1]
        if ($entry -match '(?i)/drivers/' -or $leaf -match '(?i)^(fxvad|license\.rtf$|crossfx-driver-setup|crossfx_msi_actions)') {
            throw "T-B4: the .zip holds $entry; the lite edition carries no driver, no driver licence and no helper"
        }
    }
    Assert-NoForeignFiles (Split-Path -Leaf $zip) $entries
    Write-Host "T-B4 $(Split-Path -Leaf $zip): $($entries.Count) files, the stage's"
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
foreach ($artifact in $artefacts) {
    Write-Output $artifact
}
