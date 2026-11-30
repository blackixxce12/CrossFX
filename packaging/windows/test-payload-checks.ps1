<#
.SYNOPSIS
    The payload checks of build-windows.ps1 (payload-checks.ps1: T-B2, T-B4, T-B4m, T-B5, T-B6,
    T-B7, and the refusals of what a build may be given) on made-up inputs: each passes what it
    must and fails what it must.

.DESCRIPTION
    Nothing is built, installed or run here. The .msi checks get made-up table rows (the same
    function reads a built package's rows in build-windows.ps1); the setup program's check gets a
    made-up Inno manifest over files written in -WorkDir; the .zip check gets zips written here;
    T-B5 gets images drawn here and CrossFX's own icons from assets\; T-B6 reads the PE tables of
    -HelperExe (the debug crossfx-driver-setup.exe cargo built for the test) and of a copy whose
    DependentLoadFlags this script sets to 0; the refusals run build-windows.ps1 itself only for
    combinations it refuses before anything is built.

    crates/crossfx-driver-setup/tests/payload_checks.rs runs this script in the Windows test
    suite. Exit code 0 when every case passed, 1 otherwise. ASCII only (Windows PowerShell 5.1).
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$WorkDir,
    [string]$HelperExe
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$root = (Resolve-Path -LiteralPath (Join-Path $here '..\..')).Path
. (Join-Path $here 'payload-checks.ps1')

$WorkDir = [System.IO.Path]::GetFullPath($WorkDir)
if (Test-Path -LiteralPath $WorkDir) { Remove-Item -LiteralPath $WorkDir -Recurse -Force }
[void](New-Item -ItemType Directory -Path $WorkDir)
$script:failures = New-Object System.Collections.ArrayList
$script:passed = 0

function Test-Case([string]$name, [scriptblock]$body) {
    try {
        & $body *> $null
        $script:passed++
        Write-Output "ok   $name"
    } catch {
        [void]$script:failures.Add($name)
        Write-Output "FAIL $name"
        Write-Output "     $($_.Exception.Message)"
    }
}

# The block has to throw, with a message that starts with $prefix and holds $part.
function Assert-Throws([scriptblock]$block, [string]$prefix, [string]$part = '') {
    $message = $null
    try {
        & $block *> $null
    } catch {
        $message = $_.Exception.Message
    }
    if ($null -eq $message) { throw "expected a failure '$prefix ... $part', but it passed" }
    if (-not $message.StartsWith($prefix, [System.StringComparison]::Ordinal)) { throw "expected '$prefix...', got: $message" }
    if ($part -and $message.IndexOf($part, [System.StringComparison]::Ordinal) -lt 0) { throw "expected '$part' in: $message" }
}

# ---- T-B2: the .msi's tables, by folder, name and feature ----

$directories = @(
    , @('TARGETDIR', '', 'SourceDir')
    , @('ProgramFiles64Folder', 'TARGETDIR', '.')
    , @('INSTALLFOLDER', 'ProgramFiles64Folder', 'crossfx|CrossFX')
    , @('dirPresets', 'INSTALLFOLDER', 'presets')
    , @('dirFactsoft', 'dirPresets', 'factsoft|Factsoft')
    , @('FxvadParentFolder', 'INSTALLFOLDER', 'drivers')
    , @('FxvadFolder', 'FxvadParentFolder', 'fxvad')
    , @('FxvadPackageFolder', 'FxvadFolder', 'x64')
    , @('LocalAppDataFolder', 'TARGETDIR', '.')
    , @('NotificationIconFolder', 'LocalAppDataFolder', 'CrossFX')
)
function New-Tables([object[]]$files, [object[]]$features) {
    $components = @($files | ForEach-Object { , @($_[1], $_[3]) })
    return @{
        Directory = $directories
        Component = $components
        FeatureComponents = $features
        File = @($files | ForEach-Object { , @($_[0], $_[1], $_[2]) })
    }
}
# File id, component, FileName, the component's directory.
$goodFiles = @(
    , @('CrossFXExe', 'cExe', 'crossfx.exe', 'INSTALLFOLDER')
    , @('fLicence', 'cLicence', 'LICENSE', 'INSTALLFOLDER')
    , @('fPreset', 'cPreset', '1.fac', 'dirFactsoft')
    , @('fHelper', 'cHelper', 'crossf~1.exe|crossfx-driver-setup.exe', 'INSTALLFOLDER')
    , @('FxvadLicence', 'cFxLicence', 'LICENSE', 'FxvadFolder')
    , @('FxvadInf', 'cInf', 'fxvad.inf', 'FxvadPackageFolder')
)
$goodFeatures = @(
    , @('CrossFX', 'cExe')
    , @('CrossFX', 'cLicence')
    , @('CrossFX', 'cPreset')
    , @('CrossFX', 'cHelper')
    , @('CrossFX', 'cFxLicence')
    , @('FxvadDriver', 'cInf')
)
$goodExpected = @{
    'crossfx.exe' = 'CrossFX'; 'license' = 'CrossFX'; 'presets\factsoft\1.fac' = 'CrossFX'
    'crossfx-driver-setup.exe' = 'CrossFX'; 'drivers\fxvad\license' = 'CrossFX'; 'drivers\fxvad\x64\fxvad.inf' = 'FxvadDriver'
}

Test-Case 'T-B2 .msi: files by folder, name and feature pass' {
    $payload = ConvertTo-MsiPayload (New-Tables $goodFiles $goodFeatures)
    if ($payload.Count -ne 6) { throw "payload has $($payload.Count) files" }
    if ($payload['drivers\fxvad\x64\fxvad.inf'].Feature -ne 'FxvadDriver') { throw 'the INF is not in FxvadDriver' }
    if ($payload['presets\factsoft\1.fac'].Directory -ne 'dirFactsoft') { throw 'the preset is not in dirFactsoft' }
    Assert-MsiPayload 'fixture.msi' $payload $goodExpected
}
Test-Case 'T-B2 .msi: a package file in the main feature fails' {
    $features = @($goodFeatures | ForEach-Object { if ($_[1] -eq 'cInf') { , @('CrossFX', 'cInf') } else { , $_ } })
    Assert-Throws { Assert-MsiPayload 'fixture.msi' (ConvertTo-MsiPayload (New-Tables $goodFiles $features)) $goodExpected } 'T-B2:' 'in the feature CrossFX, not FxvadDriver'
}
Test-Case 'T-B2 .msi: the driver licence in the package folder fails (a name-only check would pass it)' {
    $files = @($goodFiles | ForEach-Object { if ($_[0] -eq 'FxvadLicence') { , @('FxvadLicence', 'cFxLicence', 'LICENSE', 'FxvadPackageFolder') } else { , $_ } })
    Assert-Throws { Assert-MsiPayload 'fixture.msi' (ConvertTo-MsiPayload (New-Tables $files $goodFeatures)) $goodExpected } 'T-B2:' 'missing drivers\fxvad\license'
}
Test-Case 'T-B2 .msi: an extra file fails' {
    $files = $goodFiles + @(, @('fExtra', 'cExtra', 'extra.dll', 'INSTALLFOLDER'))
    $features = $goodFeatures + @(, @('CrossFX', 'cExtra'))
    Assert-Throws { Assert-MsiPayload 'fixture.msi' (ConvertTo-MsiPayload (New-Tables $files $features)) $goodExpected } 'T-B2:' 'unexpected extra.dll'
}
Test-Case 'T-B2 .msi: a component in two features fails' {
    Assert-Throws { ConvertTo-MsiPayload (New-Tables $goodFiles ($goodFeatures + @(, @('FxvadDriver', 'cExe')))) } 'T-B2:' 'is in the features'
}
Test-Case 'T-B2 .msi: a component in no feature fails' {
    Assert-Throws { ConvertTo-MsiPayload (New-Tables $goodFiles @($goodFeatures | Where-Object { $_[1] -ne 'cPreset' })) } 'T-B2:' 'in no feature'
}
Test-Case 'T-B2 .msi: a file outside CrossFX''s folder fails' {
    $files = $goodFiles + @(, @('fIcon', 'cIcon', 'notification.png', 'NotificationIconFolder'))
    Assert-Throws { ConvertTo-MsiPayload (New-Tables $files ($goodFeatures + @(, @('CrossFX', 'cIcon')))) } 'T-B2:' 'outside CrossFX''s folder'
}

# ---- T-B2, T-B4m, T-B7: the .msi's form ----

function New-Facts([switch]$Driver, [switch]$Ci) {
    $files = @($goodFiles | Where-Object { $Driver -or $_[0] -ne 'FxvadInf' })
    $features = @($goodFeatures | Where-Object { $Driver -or $_[1] -ne 'cInf' })
    $binaries = @('Wix4UtilCA_X64', 'WixUI_Bmp_Banner')
    $actions = @('ForgetAutostart', 'FxvadRemove', 'FxvadForgetOutcome')
    if ($Driver) {
        $binaries += 'CrossFxMsiActions'
        $actions += @('FxvadRunInit', 'FxvadInstall', 'FxvadInstallRollback', 'FxvadRestartCheck', 'FxvadOutcomeEnsure')
    }
    if ($Ci) {
        $actions += @('CiFailAfterFxvadInstall', 'CiHideFxvadHelper')
    }
    return @{
        Payload = ConvertTo-MsiPayload (New-Tables $files $features)
        Features = @('CrossFX') + $(if ($Driver) { @('FxvadDriver') } else { @() })
        Binaries = $binaries
        Actions = $actions
        Bundled = @($(if ($Driver) { '#1' } else { '#0' }))
    }
}
$noDriverExpected = @{}
foreach ($k in $goodExpected.Keys) { if ($goodExpected[$k] -eq 'CrossFX') { $noDriverExpected[$k] = 'CrossFX' } }

Test-Case 'T-B4m: the three forms pass (with the driver, CI''s server build, without the driver)' {
    Assert-MsiForm 'driver.msi' (New-Facts -Driver) $goodExpected -WithDriver
    Assert-MsiForm 'ci.msi' (New-Facts -Driver -Ci) $goodExpected -WithDriver -CiServer
    Assert-MsiForm 'nodriver.msi' (New-Facts) $noDriverExpected
}
Test-Case 'T-B4m: a published .msi with a CI-only action fails' {
    Assert-Throws { Assert-MsiForm 'driver.msi' (New-Facts -Driver -Ci) $goodExpected -WithDriver } 'T-B4m:' 'CiFailAfterFxvadInstall'
}
Test-Case 'T-B4m: CI''s server build without its actions fails' {
    Assert-Throws { Assert-MsiForm 'ci.msi' (New-Facts -Driver) $goodExpected -WithDriver -CiServer } 'T-B4m:' 'no CI-only action'
}
Test-Case 'T-B4m: the custom-action DLL in a .msi without the driver fails' {
    $facts = New-Facts
    $facts.Binaries = @($facts.Binaries) + 'CrossFxMsiActions'
    Assert-Throws { Assert-MsiForm 'nodriver.msi' $facts $noDriverExpected } 'T-B4m:' 'has crossfx_msi_actions.dll'
}
Test-Case 'T-B4m: FxvadBundled other than the form''s fails' {
    $facts = New-Facts -Driver
    $facts.Bundled = @('#0')
    Assert-Throws { Assert-MsiForm 'driver.msi' $facts $goodExpected -WithDriver } 'T-B4m:' 'FxvadBundled'
}
Test-Case 'T-B2: the driver feature in a .msi without the driver fails' {
    $facts = New-Facts
    $facts.Features = @('CrossFX', 'FxvadDriver')
    Assert-Throws { Assert-MsiForm 'nodriver.msi' $facts $noDriverExpected } 'T-B2:' 'features'
}
Test-Case 'T-B7: an APO action or binary fails' {
    foreach ($item in @('ApoInstall', 'CrossFxApo', 'FxvadApoStep', 'APOREGISTER')) {
        $facts = New-Facts -Driver
        $facts.Actions = @($facts.Actions) + $item
        Assert-Throws { Assert-MsiForm 'driver.msi' $facts $goodExpected -WithDriver } 'T-B7:' $item
    }
}
Test-Case 'T-B7: no false alarm on words that only hold the letters' {
    $facts = New-Facts -Driver
    $facts.Actions = @($facts.Actions) + @('WixCloseApplications', 'Vapour', 'SetApostrophe2')
    Assert-MsiForm 'driver.msi' $facts $goodExpected -WithDriver
}
Test-Case 'T-B2: an FxSound LLC installer tool in the payload fails' {
    $files = $goodFiles + @(, @('fTool', 'cTool', 'DfxSetupDrv.exe', 'INSTALLFOLDER'))
    $facts = New-Facts -Driver
    $facts.Payload = ConvertTo-MsiPayload (New-Tables $files ($goodFeatures + @(, @('CrossFX', 'cTool'))))
    $expected = $goodExpected.Clone()
    $expected['dfxsetupdrv.exe'] = 'CrossFX'
    Assert-Throws { Assert-MsiForm 'driver.msi' $facts $expected -WithDriver } 'T-B2:' 'installer tool'
}

# ---- T-B2 and T-B7 over names ----

Test-Case 'T-B7: APO file names fail, other names pass' {
    Assert-Throws { Assert-NoForeignFiles 'stage' @('crossfx_apo.dll') } 'T-B7:'
    Assert-Throws { Assert-NoForeignFiles 'stage' @('x\crossfx-apo-setup.exe') } 'T-B7:'
    Assert-Throws { Assert-NoForeignFiles 'stage' @('fxdevcon64.exe') } 'T-B2:'
    Assert-Throws { Assert-NoForeignFiles 'stage' @('drivers/DfxInstall.exe') } 'T-B2:'
    Assert-NoForeignFiles 'stage' @('presets\BonusPresets\Apollo.fac', 'crossfx.exe', 'LICENSE', 'happy.toml')
}

# ---- T-B2: the setup program's manifest ----

$innoDir = Join-Path $WorkDir 'inno'
[void](New-Item -ItemType Directory -Path $innoDir)
$innoFiles = @('crossfx.exe', 'LICENSE', 'crossfx-driver-setup.exe') | ForEach-Object {
    $p = Join-Path $innoDir $_
    [System.IO.File]::WriteAllText($p, "made-up $_")
    $p
}
function Write-InnoManifest([string]$path, [string[]]$files, [hashtable]$shaOverride = @{}) {
    $lines = @("Index`tSourceFilename`tTimeStamp`tVersion`tSHA256Sum`tOriginalSize")
    $i = 0
    foreach ($f in $files) {
        $sha = if ($shaOverride.ContainsKey($f)) { $shaOverride[$f] } else { Get-FileSha256 $f }
        $lines += "$i`t$f`t2026-11-30 12:00:00.000`t`t$sha`t1"
        $i++
    }
    [System.IO.File]::WriteAllLines($path, [string[]]$lines, (New-Object System.Text.UTF8Encoding $true))
}

Test-Case 'T-B2 setup: the files compiled in are the staged ones' {
    $m = Join-Path $WorkDir 'inno-good.txt'
    Write-InnoManifest $m $innoFiles
    Assert-InnoPayload 'setup.exe' $m $innoFiles
}
Test-Case 'T-B2 setup: a file the stage does not hold fails' {
    $m = Join-Path $WorkDir 'inno-extra.txt'
    $extra = Join-Path $innoDir 'fxvad.sys'
    [System.IO.File]::WriteAllText($extra, 'made-up')
    Write-InnoManifest $m ($innoFiles + $extra)
    Assert-Throws { Assert-InnoPayload 'setup.exe' $m $innoFiles } 'T-B2:' 'unexpected'
}
Test-Case 'T-B2 setup: a missing file fails' {
    $m = Join-Path $WorkDir 'inno-missing.txt'
    Write-InnoManifest $m @($innoFiles[0], $innoFiles[1])
    Assert-Throws { Assert-InnoPayload 'setup.exe' $m $innoFiles } 'T-B2:' 'missing'
}
Test-Case 'T-B2 setup: other bytes than the staged file''s fail' {
    $m = Join-Path $WorkDir 'inno-sha.txt'
    Write-InnoManifest $m $innoFiles @{ $innoFiles[1] = ('0' * 64) }
    Assert-Throws { Assert-InnoPayload 'setup.exe' $m $innoFiles } 'T-B2:' 'not the staged file'
}

# ---- T-B4: the .zip ----

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem
function New-Zip([string]$name, [string[]]$entries) {
    $path = Join-Path $WorkDir $name
    $archive = [System.IO.Compression.ZipFile]::Open($path, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        foreach ($e in $entries) {
            $entry = $archive.CreateEntry($e)
            $w = New-Object System.IO.StreamWriter($entry.Open())
            try { $w.Write("made-up $e") } finally { $w.Dispose() }
        }
    } finally {
        $archive.Dispose()
    }
    return $path
}
$zipBase = 'crossfx-0.0.0-windows-x64'
$zipStage = @('crossfx.exe', 'LICENSE', 'README.txt', 'presets\Factsoft\1.fac')
$zipGood = @($zipStage | ForEach-Object { "$zipBase/" + $_.Replace('\', '/') })

Test-Case 'T-B4: the stage and nothing else passes' {
    Assert-LiteZip (New-Zip 'good.zip' $zipGood) $zipBase $zipStage
}
Test-Case 'T-B4: the driver''s files, licence or helper in the .zip fail' {
    foreach ($bad in @("$zipBase/drivers/fxvad/LICENSE", "$zipBase/crossfx-driver-setup.exe", "$zipBase/crossfx_msi_actions.dll", "$zipBase/license.rtf", "$zipBase/fxvad.inf")) {
        $zip = New-Zip "bad-$([Math]::Abs($bad.GetHashCode())).zip" ($zipGood + $bad)
        Assert-Throws { Assert-LiteZip $zip $zipBase $zipStage } 'T-B4:' $bad
    }
}
Test-Case 'T-B4: a missing or extra file fails' {
    Assert-Throws { Assert-LiteZip (New-Zip 'missing.zip' @($zipGood | Select-Object -Skip 1)) $zipBase $zipStage } 'T-B4:' 'not the stage'
    Assert-Throws { Assert-LiteZip (New-Zip 'extra.zip' ($zipGood + "$zipBase/extra.txt")) $zipBase $zipStage } 'T-B4:' 'not the stage'
}

# ---- T-B5: the artwork ----

Add-Type -AssemblyName System.Drawing
function New-Bitmap {
    $bmp = New-Object System.Drawing.Bitmap 3, 2, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    $colours = @([System.Drawing.Color]::FromArgb(255, 200, 10, 10), [System.Drawing.Color]::FromArgb(128, 0, 200, 0), [System.Drawing.Color]::FromArgb(0, 0, 0, 255))
    for ($x = 0; $x -lt 3; $x++) { for ($y = 0; $y -lt 2; $y++) { $bmp.SetPixel($x, $y, $colours[($x + $y) % 3]) } }
    return $bmp
}
$artDir = Join-Path $WorkDir 'art'
[void](New-Item -ItemType Directory -Path $artDir)
$png = Join-Path $artDir 'made-up.png'
$bmpFile = Join-Path $artDir 'made-up-again.png'
$b = New-Bitmap
try {
    $b.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
} finally {
    $b.Dispose()
}
# The same pixels in other bytes: a PNG with a text chunk before its end.
$bytes = [System.IO.File]::ReadAllBytes($png)
$chunk = [byte[]](0, 0, 0, 4) + [System.Text.Encoding]::ASCII.GetBytes('tEXtabcd') + [byte[]](0, 0, 0, 0)
$iend = $bytes.Length - 12
[System.IO.File]::WriteAllBytes($bmpFile, [byte[]]($bytes[0..($iend - 1)] + $chunk + $bytes[$iend..($bytes.Length - 1)]))
# An icon whose one frame is that PNG.
$ico = Join-Path $artDir 'made-up.ico'
$icoBytes = [byte[]](0, 0, 1, 0, 1, 0, 3, 2, 0, 0, 1, 0, 32, 0) + [BitConverter]::GetBytes([int]$bytes.Length) + [BitConverter]::GetBytes([int]22) + $bytes
[System.IO.File]::WriteAllBytes($ico, $icoBytes)
$pngPixels = @(Get-ImagePixelHashes $png)

Test-Case 'T-B5: decoding gives one frame of the drawn size, the same in other bytes and in an icon' {
    if ($pngPixels.Count -ne 1 -or -not $pngPixels[0].StartsWith('3x2:')) { throw "pixels: $($pngPixels -join ', ')" }
    if ((Get-FileSha256 $png) -eq (Get-FileSha256 $bmpFile)) { throw 'the second file has the same bytes' }
    if (@(Get-ImagePixelHashes $bmpFile)[0] -ne $pngPixels[0]) { throw 'the same pixels decode differently' }
    if (@(Get-ImagePixelHashes $ico)[0] -ne $pngPixels[0]) { throw 'the icon''s frame decodes differently' }
}
Test-Case 'T-B5: CrossFX''s icon decodes to the frames of its PNG sizes (both frame forms)' {
    $frames = @(Get-ImagePixelHashes (Join-Path $root 'assets\windows\crossfx.ico'))
    if ($frames.Count -lt 5) { throw "crossfx.ico has $($frames.Count) frames" }
    foreach ($size in @(16, 32, 256)) {
        $p = @(Get-ImagePixelHashes (Join-Path $root "assets\icons\apps\crossfx-$size.png"))[0]
        if ($frames -notcontains $p) { throw "no frame of crossfx.ico equals crossfx-$size.png ($p)" }
    }
}
Test-Case 'T-B5: an image equal by bytes or by pixels fails' {
    Assert-Throws { Assert-NoFxSoundArtwork @($png) -ReferenceFiles @(Get-FileSha256 $png) -ReferencePixels @() } 'T-B5:' 'byte for byte'
    Assert-Throws { Assert-NoFxSoundArtwork @($bmpFile) -ReferenceFiles @() -ReferencePixels $pngPixels } 'T-B5:' 'frame'
    Assert-Throws { Assert-NoFxSoundArtwork @($ico) -ReferenceFiles @() -ReferencePixels $pngPixels } 'T-B5:' 'frame'
}
Test-Case 'T-B5: the tree''s own icons are not FxSound LLC''s' {
    $images = @(Get-ChildItem -LiteralPath (Join-Path $root 'assets') -Recurse -File | Where-Object { @('.png', '.ico', '.svg') -contains $_.Extension.ToLowerInvariant() } | ForEach-Object { $_.FullName })
    if ($images.Count -lt 10) { throw "only $($images.Count) images" }
    Assert-NoFxSoundArtwork $images $root
}
Test-Case 'T-B5: the reference lists are FxSound LLC''s old files (16 by bytes, 12 frames)' {
    if ($FxSoundArtworkFiles.Count -ne 16 -or $FxSoundArtworkPixels.Count -ne 12) { throw "$($FxSoundArtworkFiles.Count) / $($FxSoundArtworkPixels.Count)" }
    foreach ($h in $FxSoundArtworkFiles) { if ($h -notmatch '^[0-9a-f]{64}$') { throw $h } }
    foreach ($h in $FxSoundArtworkPixels) { if ($h -notmatch '^\d+x\d+:[0-9a-f]{64}$') { throw $h } }
}

# ---- T-B6: the PE tables ----

if ($HelperExe) {
    $helperDelay = @(Get-HardeningDelayLoaded $root)
    Test-Case 'T-B6: crossfx_hardening::dll::DELAY_LOADED is read whole' {
        if ($helperDelay.Count -ne 6 -or $helperDelay -notcontains 'newdev.dll' -or $helperDelay -notcontains 'wtsapi32.dll') { throw "read: $($helperDelay -join ', ')" }
    }
    Test-Case 'T-B6: the helper''s link flags: DependentLoadFlags 0x800, newdev.dll delay-loaded and not static' {
        if ((Get-DependentLoadFlags $HelperExe) -ne 0x800) { throw ("DependentLoadFlags 0x{0:x}" -f (Get-DependentLoadFlags $HelperExe)) }
        $delayed = @(Get-DelayLoadedDlls $HelperExe | ForEach-Object { $_.ToLowerInvariant() })
        $static = @(Get-ImportedDlls $HelperExe | ForEach-Object { $_.ToLowerInvariant() })
        foreach ($dll in @('newdev.dll', 'cfgmgr32.dll', 'msi.dll')) {
            if ($delayed -notcontains $dll) { throw "$dll is not delay-loaded: $($delayed -join ', ')" }
            if ($static -contains $dll) { throw "$dll is a static import" }
        }
        if ($static -notcontains 'kernel32.dll') { throw "no kernel32.dll among $($static -join ', ')" }
    }
    Test-Case 'T-B6: a copy without the link flag fails' {
        $copy = Join-Path $WorkDir 'helper-no-flag.exe'
        $image = Read-PeImage $HelperExe
        $at = (Get-PeOffset $image (Get-PeDirectory $image 10)[0]) + 78
        $patched = [byte[]]$image.Bytes.Clone()
        $patched[$at] = 0
        $patched[$at + 1] = 0
        [System.IO.File]::WriteAllBytes($copy, $patched)
        if ((Get-DependentLoadFlags $copy) -ne 0) { throw 'the patched copy still reads a flag' }
        Assert-Throws { Assert-HardenedImage $copy -DelayLoaded $helperDelay } 'T-B6:'
    }
    Test-Case 'T-B6: a listed DLL imported statically fails' {
        # The helper as it is, held to a list that names one of its static imports.
        Assert-Throws { Assert-HardenedImage $HelperExe -DelayLoaded @('setupapi.dll') } 'T-B6:'
    }
}

# ---- what a build may be given ----

Test-Case 'refusals: the lite edition and missing inputs' {
    foreach ($case in @(
            @{ Edition = 'lite'; Driver = $true; FxvadDir = 'x' },
            @{ Edition = 'lite'; FxvadDir = 'x' },
            @{ Edition = 'lite'; CiVariants = $true; FxvadDir = 'x' },
            @{ Edition = 'installers'; Driver = $true },
            @{ Edition = 'installers'; CiVariants = $true },
            @{ Edition = 'installers'; FxvadDir = 'x'; FxvadTestHooks = 'h' }
        )) {
        if (-not (Get-BuildRefusal @case)) { throw "not refused: $($case | Out-String)" }
    }
    if (Get-BuildRefusal -Edition 'installers' -Driver -FxvadDir 'x' -FxvadManifest 'm' -FxvadTestHooks 'h') { throw 'a local fixture build is refused' }
    if (Get-BuildRefusal -Edition 'all') { throw 'a plain local build is refused' }
}
Test-Case 'refusals: CI carries the driver as the run and the manifest allow' {
    $ci = @{ Edition = 'installers'; FxvadDir = 'x'; InCi = $true }
    $no = {
        param($extra)
        $a = $ci.Clone(); foreach ($k in $extra.Keys) { $a[$k] = $extra[$k] }
        if (-not (Get-BuildRefusal @a)) { throw "not refused: $($extra | Out-String)" }
    }
    $yes = {
        param($extra)
        $a = $ci.Clone(); foreach ($k in $extra.Keys) { $a[$k] = $extra[$k] }
        $r = Get-BuildRefusal @a
        if ($r) { throw "refused ($r): $($extra | Out-String)" }
    }
    & $no @{ Driver = $true; RefType = 'branch'; EventName = 'push' }
    & $no @{ Driver = $true; RefType = 'branch'; EventName = 'pull_request' }
    & $no @{ Driver = $true; RefType = 'branch'; EventName = 'schedule' }
    & $no @{ Driver = $true; RefType = 'tag'; EventName = 'push'; Bundle = $false }
    & $no @{ RefType = 'tag'; EventName = 'push'; Bundle = $true }
    & $no @{ FxvadManifest = 'm' }
    & $yes @{ Driver = $true; RefType = 'tag'; EventName = 'push'; Bundle = $true }
    & $yes @{ RefType = 'tag'; EventName = 'push'; Bundle = $false }
    & $yes @{ Driver = $true; RefType = 'branch'; EventName = 'workflow_dispatch' }
    & $yes @{ RefType = 'branch'; EventName = 'push' }
    & $yes @{ CiVariants = $true; RefType = 'branch'; EventName = 'push' }
    if (Get-BuildRefusal -Edition 'lite' -InCi -RefType 'tag' -Bundle) { throw 'the lite edition is refused in a bundle = true tag build' }
}
Test-Case 'refusals: -FxvadDir must be fetch-fxvad.ps1''s output, with the package where needed' {
    $d = Join-Path $WorkDir 'fxvad-out'
    [void](New-Item -ItemType Directory -Path (Join-Path $d 'drivers\fxvad') -Force)
    foreach ($n in @('LICENSE', 'license.rtf')) { [System.IO.File]::WriteAllText((Join-Path $d "drivers\fxvad\$n"), 'made-up') }
    if (-not (Get-FxvadDirRefusal $d)) { throw 'a folder without the marker passes' }
    [System.IO.File]::WriteAllText((Join-Path $d 'fetch-fxvad.out'), 'marker')
    if (Get-FxvadDirRefusal $d) { throw 'a licences-only output is refused for the licences' }
    if (-not (Get-FxvadDirRefusal $d -NeedPackage)) { throw 'a licences-only output passes for the package' }
}
Test-Case 'refusals: build-windows.ps1 stops before building anything' {
    $build = Join-Path $here 'build-windows.ps1'
    # The child's error output is its refusal; here it must not stop this script.
    $ErrorActionPreference = 'Continue'
    foreach ($a in @(@('-Edition', 'lite', '-Driver', '-FxvadDir', $WorkDir), @('-Edition', 'installers', '-Driver'))) {
        $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $build @a 2>&1 | Out-String
        if ($LASTEXITCODE -eq 0) { throw "build-windows.ps1 $($a -join ' ') did not fail" }
        if ($out -match '==> cargo build|Staging') { throw "build-windows.ps1 $($a -join ' ') started building: $out" }
    }
}
Test-Case 'refusals: the manifest''s bundle is read from its top level' {
    $m = Join-Path $WorkDir 'bundle.toml'
    [System.IO.File]::WriteAllText($m, "schema = 1`nbundle = true # reviewed`n[package]`nbundle = false`n")
    if (-not (Get-ManifestBundle $m)) { throw 'bundle = true read as false' }
    [System.IO.File]::WriteAllText($m, "schema = 1`n[package]`nbundle = true`n")
    Assert-Throws { Get-ManifestBundle $m } '' 'no top-level bundle'
    # The repository's manifest is readable (its value is the release gate's business, T-U1).
    [void](Get-ManifestBundle (Join-Path $here 'fxvad\manifest.toml'))
}

Write-Output ''
Write-Output "$($script:passed) passed, $($script:failures.Count) failed"
if ($script:failures.Count -gt 0) { exit 1 }
exit 0
