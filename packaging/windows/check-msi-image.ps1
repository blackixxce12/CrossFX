<#
.SYNOPSIS
    T-B3 and T-B9's second half: makes the .msi's administrative image (msiexec /a, on a
    GitHub-hosted runner only) and checks every file in it against the stage the .msi was built
    from, the driver's licences and package against the manifest, and the package against its
    catalog.

.DESCRIPTION
    Driver design rev 3, sections 3.9 and 7.3 (D27, OD25). An administrative install unpacks
    every file of the .msi's File table into a folder, laid out by the Directory table's source
    names (CrossFX's folder is PFiles64\CrossFX there), and changes nothing on the machine: no
    feature is installed, no custom action runs (the package's AdminExecuteSequence has none), no
    registry value is written. It is still Windows Installer, so it runs only on GitHub's hosted
    runners (GITHUB_ACTIONS=true, RUNNER_ENVIRONMENT=github-hosted); anywhere else this script
    checks an image that already exists (-FromImage), which is how it is tested here, on a fixture
    folder.

    The checks, each failing the run (and so the job, before any upload):
      T-B3   the .msi's File table is exactly the expected files (the stage, the driver helper,
             the APO's crossfx-apo-setup.exe and crossfx_apo.dll.new, and the driver's licences
             and package as built); the image's CrossFX folder holds exactly those, each with
             the staged file's SHA-256; nothing else is in the image but the administrative copy
             of the .msi; no FxSound LLC installer tool (T-B2, T-B7); drivers\fxvad\NOTICE.txt
             is the repository's packaging\windows\fxvad\NOTICE.txt.
      T-B9   fetch-fxvad.ps1 -CheckDir over CrossFX's folder in the image: each driver file's
             size and SHA-256 against the manifest's placed values (placed_sha256 for the INF),
             and, with the package, `signtool verify /c fxvadntamd64.cat` for the INF and the .sys
             under the manifest's [verify] signtool_policy, plus the catalog byte search.
      T-B10  no file of the image holds the crash-test build's marker (design section 4.8).

    build-windows.ps1 -AdminImage runs this for the published .msi of a CI build. Written for
    Windows PowerShell 5.1. ASCII only.

.PARAMETER Msi
    The built .msi.

.PARAMETER ImageDir
    Where the image goes: a folder that does not exist or is empty (msiexec /a's TARGETDIR). With
    -FromImage, the image already made.

.PARAMETER FromImage
    Check -ImageDir as it is; make no image. Refused in CI, which makes the image itself.

.PARAMETER StageDir
    The stage the .msi was built from (build-windows.ps1's target\windows-package\stage).

.PARAMETER HelperFile
    The crossfx-driver-setup.exe the .msi was built with.

.PARAMETER ApoDllFile
    The crossfx_apo.dll the .msi was built with, staged as crossfx_apo.dll.new (R4-D43).

.PARAMETER ApoHelperFile
    The crossfx-apo-setup.exe the .msi was built with.

.PARAMETER DriverStageDir
    The driver's checked tree the .msi was built with (-d DriverStageDir): its licences and
    package. Not with -LicenceDir.

.PARAMETER LicenceDir
    The driver's checked licences a .msi without the driver was built with (-d DriverLicenceDir).

.PARAMETER FxvadManifest
    A fixture manifest (a local test only; refused in CI); the repository's when omitted.

.PARAMETER FxvadTestHooks
    The fixture's replacements for the signature checks (a local test only; refused in CI).

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File packaging\windows\check-msi-image.ps1 -Msi dist\crossfx-1.2.0-windows-x64.msi -ImageDir $env:RUNNER_TEMP\msi-image -StageDir target\windows-package\stage -HelperFile target\release\crossfx-driver-setup.exe -ApoDllFile target\release\crossfx_apo.dll -ApoHelperFile target\release\crossfx-apo-setup.exe -DriverStageDir target\windows-package\stage-driver
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Msi,
    [Parameter(Mandatory = $true)]
    [string]$ImageDir,
    [switch]$FromImage,
    [Parameter(Mandatory = $true)]
    [string]$StageDir,
    [Parameter(Mandatory = $true)]
    [string]$HelperFile,
    [Parameter(Mandatory = $true)]
    [string]$ApoDllFile,
    [Parameter(Mandatory = $true)]
    [string]$ApoHelperFile,
    [string]$DriverStageDir,
    [string]$LicenceDir,
    [string]$FxvadManifest,
    [string]$FxvadTestHooks
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$root = (Resolve-Path -LiteralPath (Join-Path $here '..\..')).Path
$inCi = ($env:GITHUB_ACTIONS -eq 'true')
. (Join-Path $here 'payload-checks.ps1')

function Write-Step([string]$text) {
    Write-Host ''
    Write-Host "==> $text"
}

# ------------------------------------------------------------------------- what may run here

if ($DriverStageDir -and $LicenceDir) {
    throw '-DriverStageDir and -LicenceDir are two forms of the .msi; name one'
}
if ($FxvadTestHooks -and -not $FxvadManifest) {
    throw '-FxvadTestHooks replaces the signature checks and goes only with a fixture -FxvadManifest'
}
$driver = if ($DriverStageDir) { 'all' } elseif ($LicenceDir) { 'licences' } else { 'none' }
$refusal = Get-MsiImageRefusal -FromImage:$FromImage -InCi:$inCi -RunnerEnvironment $env:RUNNER_ENVIRONMENT `
    -Fixture:([bool]($FxvadManifest -or $FxvadTestHooks)) -Driver $driver
if ($refusal) {
    throw $refusal
}

$Msi = (Resolve-Path -LiteralPath $Msi).Path
$msiLeaf = Split-Path -Leaf $Msi
$StageDir = (Resolve-Path -LiteralPath $StageDir).Path
$HelperFile = (Resolve-Path -LiteralPath $HelperFile).Path
$ApoDllFile = (Resolve-Path -LiteralPath $ApoDllFile).Path
$ApoHelperFile = (Resolve-Path -LiteralPath $ApoHelperFile).Path
$ImageDir = [System.IO.Path]::GetFullPath($ImageDir)
$manifest = if ($FxvadManifest) { (Resolve-Path -LiteralPath $FxvadManifest).Path } else { Join-Path $here 'fxvad\manifest.toml' }

# ------------------------------------------------------------------------------- the image

if (-not $FromImage) {
    if ($ImageDir.Contains('"')) {
        throw "-ImageDir $ImageDir holds a quote"
    }
    if (Test-Path -LiteralPath $ImageDir) {
        if (@(Get-ChildItem -LiteralPath $ImageDir -Force).Count -gt 0) {
            throw "-ImageDir $ImageDir is not empty; the image goes into a folder of its own"
        }
    } else {
        [void](New-Item -ItemType Directory -Path $ImageDir)
    }
    $log = "$ImageDir.msiexec.log"
    Write-Step "Administrative image of $msiLeaf in $ImageDir (msiexec /a; installs nothing)"
    $msiexec = Join-Path $env:SystemRoot 'System32\msiexec.exe'
    # msiexec reads PROPERTY="value" itself; the package path and the log path are quoted whole.
    $line = "/a `"$Msi`" /qn TARGETDIR=`"$($ImageDir.TrimEnd('\'))`" /l*v `"$log`""
    Write-Host "$msiexec $line"
    $process = Start-Process -FilePath $msiexec -ArgumentList $line -NoNewWindow -PassThru
    # Read once now, so that the exit code is still there after the wait (Start-Process -PassThru).
    $null = $process.Handle
    if (-not $process.WaitForExit(600000)) {
        throw "msiexec /a was still running after 10 minutes"
    }
    if ($process.ExitCode -ne 0) {
        if (Test-Path -LiteralPath $log) {
            Get-Content -LiteralPath $log -Tail 60 | ForEach-Object { Write-Host $_ }
        }
        throw "msiexec /a failed with exit code $($process.ExitCode) (log: $log)"
    }
} elseif (-not (Test-Path -LiteralPath $ImageDir -PathType Container)) {
    throw "-FromImage: $ImageDir does not exist"
}

# --------------------------------------------------------------------------------- the checks

Write-Step "T-B3, T-B9: $msiLeaf's administrative image against its stage"
$expected = @{}
foreach ($entry in (Get-FolderFiles $StageDir).GetEnumerator()) {
    $expected[$entry.Key] = $entry.Value.Path
}
$expected['crossfx-driver-setup.exe'] = $HelperFile
# 1.2.0's APO files in every x64 form: the helper and the DLL staged as .new (R4-D43). The
# administrative image has the package's File table names, so the DLL is crossfx_apo.dll.new.
$expected['crossfx-apo-setup.exe'] = $ApoHelperFile
$expected['crossfx_apo.dll.new'] = $ApoDllFile
$driverTree = if ($DriverStageDir) { $DriverStageDir } elseif ($LicenceDir) { $LicenceDir } else { $null }
if ($driverTree) {
    $driverTree = (Resolve-Path -LiteralPath $driverTree).Path
    foreach ($entry in (Get-FolderFiles $driverTree).GetEnumerator()) {
        if (-not $entry.Key.StartsWith('drivers\fxvad\', [System.StringComparison]::Ordinal)) {
            throw "$driverTree holds $($entry.Value.Name), outside drivers\fxvad\"
        }
        $expected[$entry.Key] = $entry.Value.Path
    }
}

$fetch = Join-Path $here 'fetch-fxvad.ps1'
$checkPlaced = {
    param([string]$folder, [string]$what)
    # The child's error output is its refusal, shown here; the exit code decides (in Windows
    # PowerShell a native program's error output would otherwise stop this script mid-line).
    $ErrorActionPreference = 'Continue'
    $arguments = @('-NoProfile', '-ExecutionPolicy', 'Bypass', '-File', $fetch, '-Manifest', $manifest, '-CheckDir', $folder)
    if ($what -eq 'licences') {
        $arguments += @('-Only', 'licences')
    }
    if ($FxvadTestHooks) {
        $arguments += @('-TestHooks', (Resolve-Path -LiteralPath $FxvadTestHooks).Path)
    }
    & (Join-Path $PSHOME 'powershell.exe') @arguments 2>&1 | ForEach-Object { Write-Host "    $_" }
    if ($LASTEXITCODE -ne 0) {
        throw "T-B9: fetch-fxvad.ps1 -CheckDir rejects the driver's files in $msiLeaf's administrative image (exit $LASTEXITCODE)"
    }
}

Invoke-MsiImageCheck $ImageDir $msiLeaf (Read-MsiTables $Msi) $expected -Driver $driver `
    -noticeSource (Join-Path $here 'fxvad\NOTICE.txt') -CheckPlaced $checkPlaced

# T-B10: nothing in the image is the crash-test build's (section 4.8): every file of it, CrossFX's
# folder and the administrative copy of the package alike, is scanned for the crash-test marker.
Write-Step "T-B10: $msiLeaf's administrative image holds nothing of the crash-test build"
Assert-NoCrashTestMarker "$msiLeaf's administrative image" @($ImageDir)
Write-Host "The administrative image of $msiLeaf checks."
