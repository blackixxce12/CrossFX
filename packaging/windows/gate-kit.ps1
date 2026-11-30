<#
.SYNOPSIS
    Assembles the driver gate's kit (driver design rev 3, section 8, T-B8): the gate's two
    installers, the second build of the same commit for T-M10, the crash-test setup program for
    T-M8a, the driver's source archive and the owner's step files, with kit-sha256.txt, the
    SHA-256 of every kit file.

.DESCRIPTION
    CI runs this in the workflow_dispatch run that builds the gate's installers with the driver
    (driver: true), after build-windows.ps1 has built and checked them (T-B2 to T-B7, T-B9 with
    -AdminImage), built the second build with -UpgradeStamp from the same binaries, and built the
    crash-test setup program (-CrashTest). The kit is uploaded as an artefact of its own, never one
    named package-*, which release.yml merges: nothing in it is ever published.

    What goes in, flat (one folder, as the owner's step files expect, section 8):
      crossfx-<v>-windows-x64-setup.exe and crossfx-<v>-windows-x64.msi            the gate's build
      crossfx-<v'>-upgradetest-windows-x64-setup.exe and .msi                       T-M10 (DR-5 (a))
      crossfx-<v>-crashtest-windows-x64-setup.exe                                   T-M8a (DR-6 (b))
      fxsound-driver-<tag>-source.zip   the source of the driver both installers carry (section 2.7:
                                        a driver-bearing upload always carries it)
      every file of packaging\windows\gate-kit\ but FOLDER.txt  the checklist and the step files (W9)
      kit-info.txt                      the commit, the run and what each file is
      kit-sha256.txt                    every file above, sha256sum's format (T-B8)

    The checks, each failing the run before anything is written to -OutDir's final place:
      - the gate's pair and the second pair are each one setup program and one .msi of one version,
        each file the SHA-256 its .sha256 says; the gate's says "CrossFX Setup", the second one
        "gate upgrade test, never published" (T-B4); both carry the driver (the .msi's
        FxvadDriver feature, the package in the setup program's manifest);
      - the second build is the same commit's: the files compiled into its setup program are the
        gate's, byte for byte (their Inno manifests), its .msi installs the same files; and its
        version is higher, in the .msi's ProductVersion and the setup program's FileVersion;
      - the crash-test setup program is named crossfx-<v>-crashtest-windows-x64-setup.exe for the
        gate's own <v>, and it is the only kit file whose name says crashtest; its version
        information says "crash-test build, never published" (T-B4); the files compiled into it
        are the gate's, byte for byte, but crossfx.exe, the crash-test binary (its Inno manifest,
        -CrashTestManifest): the same commit's build, so that a repeat of T-M8a after a fix runs
        on that fixed commit's own kit (section 4.8, R4-2);
      - the source archive is the manifest's [source] archive;
      - no kit file is an APO's or an FxSound LLC installer tool (T-B7, the gate's kit included);
        the step files carry no program, package or driver file;
      - kit-sha256.txt lists every file once with its SHA-256 (T-B8, read back).
    It prints kit-sha256.txt's own SHA-256, which the agent gives the owner in the chat, and adds
    it to the job summary.

    Written for Windows PowerShell 5.1. ASCII only.

.PARAMETER OutDir
    The kit's folder: must not exist (or be empty). In CI outside the repository (RUNNER_TEMP).

.PARAMETER CrashTestSetup
    The crash-test setup program (build-windows.ps1 -CrashTest). Required in CI; a local test may
    leave it out, and the kit then says it has none.

.PARAMETER CrashTestManifest
    The crash-test setup program's Inno manifest; target\windows-package-crashtest\setup-manifest.txt
    when omitted.

.PARAMETER SourceZip
    fetch-fxvad.ps1 -SourceZip's archive.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$OutDir,
    [string]$GateDir,
    [string]$GateManifest,
    [string]$UpgradeDir,
    [string]$UpgradeManifest,
    [string]$CrashTestSetup,
    [string]$CrashTestManifest,
    [Parameter(Mandatory = $true)]
    [string]$SourceZip,
    [string]$StepsDir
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

if (-not $GateDir) { $GateDir = Join-Path $root 'dist' }
if (-not $GateManifest) { $GateManifest = Join-Path $root 'target\windows-package\setup-manifest.txt' }
if (-not $UpgradeDir) { $UpgradeDir = Join-Path $root 'target\windows-package-upgradetest\out' }
if (-not $UpgradeManifest) { $UpgradeManifest = Join-Path $root 'target\windows-package-upgradetest\setup-manifest.txt' }
if (-not $StepsDir) { $StepsDir = Join-Path $here 'gate-kit' }
if (-not $CrashTestManifest) { $CrashTestManifest = Join-Path $root 'target\windows-package-crashtest\setup-manifest.txt' }
$OutDir = [System.IO.Path]::GetFullPath($OutDir)

$refusal = Get-KitRefusal -InCi:$inCi -ReleaseBuild:($env:CROSSFX_RELEASE_BUILD -eq '1') -CrashTestSetup $CrashTestSetup `
    -OutDir $OutDir -Root $root
if ($refusal) {
    throw $refusal
}

# The one setup program and the one .msi of a build in $folder, named for one version; each file
# the SHA-256 its .sha256 beside it gives.
function Get-InstallerPair([string]$folder, [string]$what) {
    $setups = @(Get-ChildItem -LiteralPath $folder -File -Filter 'crossfx-*-windows-x64-setup.exe')
    $msis = @(Get-ChildItem -LiteralPath $folder -File -Filter 'crossfx-*-windows-x64.msi')
    if ($setups.Count -ne 1 -or $msis.Count -ne 1) {
        throw "$what in ${folder}: $($setups.Count) setup programs and $($msis.Count) .msi files, not one of each"
    }
    $version = $setups[0].Name -replace '^crossfx-(.+)-windows-x64-setup\.exe$', '$1'
    if ($msis[0].Name -cne "crossfx-$version-windows-x64.msi") {
        throw "$what in ${folder}: $($setups[0].Name) and $($msis[0].Name) are not one version's"
    }
    foreach ($file in @($setups[0], $msis[0])) {
        Assert-SidecarSha256 $file.FullName
    }
    return @{ Version = $version; Setup = $setups[0].FullName; Msi = $msis[0].FullName }
}

Write-Step 'The gate''s build'
$gate = Get-InstallerPair $GateDir 'the gate''s build'
if ($gate.Version -match '(?i)crashtest|upgradetest|(^|-)ci-') {
    throw "the gate's build is named $($gate.Version); it is the ordinary build"
}
Write-Step 'The second build for T-M10'
$upgrade = Get-InstallerPair $UpgradeDir 'the second build'
Assert-UpgradeFacts (Read-InstallerFacts $gate (Read-InnoManifest $GateManifest)) (Read-InstallerFacts $upgrade (Read-InnoManifest $UpgradeManifest))

$crash = $null
if ($CrashTestSetup) {
    Write-Step 'The crash-test setup program for T-M8a'
    $crash = (Resolve-Path -LiteralPath $CrashTestSetup).Path
    if ((Split-Path -Leaf $crash) -cnotmatch '^crossfx-.+-crashtest-windows-x64-setup\.exe$') {
        throw "$crash is not named crossfx-<version>-crashtest-windows-x64-setup.exe"
    }
    Assert-SidecarSha256 $crash
    Assert-CrashTestFacts (Read-SetupFacts $gate.Setup (Read-InnoManifest $GateManifest)) (Read-SetupFacts $crash (Read-InnoManifest $CrashTestManifest))
}

Write-Step 'The driver''s source archive'
$SourceZip = (Resolve-Path -LiteralPath $SourceZip).Path
$archive = Get-ManifestSourceArchive (Join-Path $here 'fxvad\manifest.toml')
if ((Split-Path -Leaf $SourceZip) -cne $archive) {
    throw "$SourceZip is not the manifest's source archive $archive"
}

Write-Step "The step files from $StepsDir"
$steps = @(Get-KitStepFiles $StepsDir)
foreach ($step in $steps) {
    Write-Host "    $(Split-Path -Leaf $step)"
}

# ------------------------------------------------------------------------------- the kit

$partial = "$OutDir.partial"
foreach ($d in @($partial)) {
    if (Test-Path -LiteralPath $d) { Remove-Item -LiteralPath $d -Recurse -Force }
}
[void](New-Item -ItemType Directory -Path $partial)
$sources = @($gate.Setup, $gate.Msi, $upgrade.Setup, $upgrade.Msi, $SourceZip) + $(if ($crash) { @($crash) } else { @() }) + $steps
$names = @{}
foreach ($source in $sources) {
    $leaf = Split-Path -Leaf $source
    if ($names.ContainsKey($leaf.ToLowerInvariant()) -or @('kit-info.txt', $KitHashListName) -contains $leaf.ToLowerInvariant()) {
        throw "two kit files are named $leaf"
    }
    $names[$leaf.ToLowerInvariant()] = $true
    Copy-Item -LiteralPath $source -Destination (Join-Path $partial $leaf)
}

# The commit the kit's builds are of: the checkout's (a T-M8a repeat dispatches this workflow with
# ref = the fixed commit, R4-2), and the run's GITHUB_SHA apart, which names the head of the branch
# the run was started from (Get-BuildCommit).
$built = Get-BuildCommit $root -InCi:$inCi
$commit = $built.Commit
$dispatchedAt = if ($built.DispatchedAt) { $built.DispatchedAt } else { 'none (not a GitHub Actions run)' }
$run = if ($env:GITHUB_RUN_ID) {
    "$($env:GITHUB_SERVER_URL)/$($env:GITHUB_REPOSITORY)/actions/runs/$($env:GITHUB_RUN_ID) (attempt $($env:GITHUB_RUN_ATTEMPT))"
} else {
    'a local build (never for the owner''s PC)'
}
$info = @(
    'CrossFX: the driver gate''s kit (driver design rev 3, section 8). Never published.',
    "commit:  $commit",
    "run:     $run",
    "started: $dispatchedAt",
    '         (GITHUB_SHA: the head of the branch the run was started from; every build of this',
    '         kit is of the commit above, the checked-out tree, which a run given a ref differs from)',
    "made:    $([DateTime]::UtcNow.ToString('yyyy-MM-dd HH:mm:ss')) UTC",
    '',
    "the gate's build ($($gate.Version)):",
    "    $(Split-Path -Leaf $gate.Setup)",
    "    $(Split-Path -Leaf $gate.Msi)",
    "the second build of the same commit for T-M10 ($($upgrade.Version)):",
    "    $(Split-Path -Leaf $upgrade.Setup)",
    "    $(Split-Path -Leaf $upgrade.Msi)",
    'the crash-test setup program for T-M8a:',
    "    $(if ($crash) { Split-Path -Leaf $crash } else { 'none in this kit' })",
    '    (this commit''s; a repeat of T-M8a after a fix takes the fixed commit''s own kit)',
    "the driver's source:",
    "    $(Split-Path -Leaf $SourceZip)",
    'the checklist and the step files:'
) + @($steps | ForEach-Object { "    $(Split-Path -Leaf $_)" }) + @(
    '',
    "$KitHashListName lists the SHA-256 of every file here but itself.")
[System.IO.File]::WriteAllText((Join-Path $partial 'kit-info.txt'), (($info -join "`r`n") + "`r`n"), (New-Object System.Text.UTF8Encoding $false))

Write-Step 'T-B7, T-B8: the kit'
Assert-KitNames $partial
[void](Write-KitHashList $partial)
$listSha = Assert-KitHashList $partial
if (Test-Path -LiteralPath $OutDir) {
    Remove-Item -LiteralPath $OutDir -Recurse -Force
}
Move-Item -LiteralPath $partial -Destination $OutDir

Write-Host ''
Write-Host "The kit is in $OutDir."
Write-Host "SHA-256 of ${KitHashListName}: $listSha"
if ($env:GITHUB_STEP_SUMMARY) {
    [System.IO.File]::AppendAllLines($env:GITHUB_STEP_SUMMARY, [string[]]@(
            '### The driver gate''s kit', '',
            "SHA-256 of ``$KitHashListName``: ``$listSha``", '',
            '```') + [string[]][System.IO.File]::ReadAllLines((Join-Path $OutDir $KitHashListName)) + [string[]]@('```'))
}
