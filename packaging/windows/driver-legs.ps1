<#
.SYNOPSIS
    The driver's CI legs for the setup program, T-C3 and T-C4 (driver design rev 3, section 7.2;
    rev 2, section 6.3). They install and uninstall CrossFX for real, on a throw-away GitHub-hosted
    runner only, and refuse everywhere else.

.DESCRIPTION
    T-C3: the published setup.exe, silent, without a task switch; then the CI-only setup program
    (built with /DCiServerDriverTest=1, which offers the driver on Windows Server too), silent,
    without a task switch. Each has to install CrossFX with its edition values, the driver's
    licences and notice when it carries the driver, and no driver: no new ROOT\FXVAD devnode, no
    new fxvad.inf package in the driver store, no record under HKLM\SOFTWARE\CrossFX\Fxvad. The
    CI-only build would offer the task on the runner, so its silent install proves the silent
    opt-in (OD2): no /MERGETASKS="fxvad", no driver.

    T-C4: the CI-only setup program, silent, /MERGETASKS="fxvad". The helper's "install" has to
    run from the setup (its lines in the setup log). What it ends with depends on T-C0's branch
    (-Branch):
      * none (until branch A or B exists): Windows Server never loads the attestation-signed
        driver, so the install fails and is rolled back: setup exit code 100, the helper's
        FxvadOutcome a failure, and nothing of the driver left;
      * A or B: setup exit code 0, a record committed for a ROOT\FXVAD devnode CrossFX created;
        the silent uninstall then takes the question's default, Yes, and removes the devnode,
        the package and the record.
    Either way the uninstaller's driver step has to run (its lines in the uninstall log), and the
    uninstall has to leave no edition value, outcome value or record behind.

    Every leg logs, read-only, "pnputil /enum-devices /deviceid ROOT\FXVAD /drivers" and
    "pnputil /enum-drivers /class MEDIA" before and after.

    Wired into the windows-driver-legs job by W4 (section 3.9); the .msi legs (T-C2, T-C4m,
    T-C4r, T-C10m) are W3m's and go beside these. Never run on a developer's or the owner's
    computer: no driver, no setup program and no uninstaller runs there (section 7.5).

.PARAMETER Leg
    The legs to run: T-C3, T-C4 or both (the default).

.PARAMETER PublishedSetup
    The published crossfx-<v>-windows-x64-setup.exe (T-C3's first half).

.PARAMETER CiServerSetup
    The CI-only setup program built with /DCiServerDriverTest=1 over the driver tree; never
    uploaded (T-B4).

.PARAMETER Branch
    T-C0's branch: none, A or B.

.PARAMETER LogDir
    Where the setup and uninstall logs and the pnputil listings go (kept as the job's artefact).
#>
[CmdletBinding()]
param(
    [ValidateSet('T-C3', 'T-C4')]
    [string[]]$Leg = @('T-C3', 'T-C4'),
    [string]$PublishedSetup,
    [string]$CiServerSetup,
    [ValidateSet('none', 'A', 'B')]
    [string]$Branch = 'none',
    [string]$LogDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# The guards of rev 2 section 6.3: a GitHub-hosted runner, thrown away after the job.
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    [Console]::Error.WriteLine('these legs install a driver and CrossFX; they run only on a throw-away GitHub-hosted runner')
    exit 1
}

$product = 'CrossFX'
$programFiles = [System.Environment]::GetFolderPath('ProgramFiles')
$installDir = Join-Path $programFiles $product
$crossFxKey = 'SOFTWARE\CrossFX'
$recordKey = 'SOFTWARE\CrossFX\Fxvad'
$hardwareId = 'ROOT\FXVAD'
# The original FxSound's Windows Installer upgrade code (crossfx_core::fxvad::FXSOUND_UPGRADE_CODE),
# asked of Windows Installer only.
$fxsoundUpgradeCode = '{1CA2081B-0D5A-41DF-86E8-2788204CE340}'
$driverLicences = @('drivers\fxvad\LICENSE', 'drivers\fxvad\license.rtf', 'drivers\fxvad\NOTICE.txt')
$packageFiles = @('drivers\fxvad\x64\fxvad.inf', 'drivers\fxvad\x64\fxvad.sys', 'drivers\fxvad\x64\fxvadntamd64.cat')
if (-not $LogDir) {
    $LogDir = Join-Path (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path 'target\windows-package\driver-legs'
}
New-Item -ItemType Directory -Path $LogDir -Force | Out-Null

function Write-Step([string]$text) {
    Write-Host ''
    Write-Host "==> $text"
}

function Assert([bool]$condition, [string]$message) {
    if (-not $condition) {
        Write-Host "::error::$message"
        throw $message
    }
}

# A value under HKLM\SOFTWARE\CrossFX (or a key below it), through the 64-bit view.
function Get-HklmValue([string]$subKey, [string]$name) {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $base.OpenSubKey($subKey)
        if ($null -eq $key) {
            return $null
        }
        try {
            return $key.GetValue($name, $null)
        } finally {
            $key.Dispose()
        }
    } finally {
        $base.Dispose()
    }
}

function Test-Record {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $base.OpenSubKey($recordKey)
        if ($null -eq $key) {
            return $false
        }
        $key.Dispose()
        return $true
    } finally {
        $base.Dispose()
    }
}

# The instance ids of the present devnodes whose hardware ids name ROOT\FXVAD in any spelling.
function Get-FxvadDevnodes {
    return @(Get-CimInstance -ClassName Win32_PnPEntity |
        Where-Object { $_.HardwareID -and (@($_.HardwareID) -contains $hardwareId) } |
        ForEach-Object { $_.DeviceID } | Sort-Object)
}

# The driver store's packages whose original name is fxvad.inf, as their published oemNN.inf names.
function Get-FxvadPackages {
    return @(Get-WindowsDriver -Online |
        Where-Object { $_.OriginalFileName -and ((Split-Path -Leaf $_.OriginalFileName) -eq 'fxvad.inf') } |
        ForEach-Object { $_.Driver } | Sort-Object)
}

function Test-FxsoundInstalled {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $related = [System.__ComObject].InvokeMember('RelatedProducts', [System.Reflection.BindingFlags]::GetProperty, $null, $installer, @($fxsoundUpgradeCode))
    return @($related).Count -gt 0
}

# The read-only listings every leg logs.
function Write-PnpListing([string]$name) {
    $file = Join-Path $LogDir "$name-pnputil.txt"
    $lines = @()
    $lines += & pnputil.exe /enum-devices /deviceid $hardwareId /drivers 2>&1 | ForEach-Object { "$_" }
    $lines += ''
    $lines += & pnputil.exe /enum-drivers /class MEDIA 2>&1 | ForEach-Object { "$_" }
    [System.IO.File]::WriteAllLines($file, [string[]]$lines)
}

function Get-UninstallEntries {
    $keys = @(
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
    )
    return @(Get-ItemProperty -Path $keys -ErrorAction SilentlyContinue |
        Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq $product })
}

function Invoke-Setup([string]$file, [string]$arguments) {
    $process = Start-Process -FilePath $file -ArgumentList $arguments -Wait -PassThru
    return $process.ExitCode
}

# The uninstaller hands over to a copy of itself in %TEMP% and exits at once; the entry in Apps
# and Features going away says the uninstall has ended.
function Invoke-Uninstall([string]$log) {
    $uninstaller = Join-Path $installDir 'unins000.exe'
    Assert (Test-Path -LiteralPath $uninstaller -PathType Leaf) "$uninstaller does not exist"
    $null = Invoke-Setup $uninstaller "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=`"$log`""
    $deadline = (Get-Date).AddMinutes(5)
    while ((@(Get-UninstallEntries).Count -gt 0 -or (Test-Path -LiteralPath $installDir)) -and (Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 1
    }
    Assert (@(Get-UninstallEntries).Count -eq 0) 'the uninstall left its Apps and Features entry behind'
    Assert (-not (Test-Path -LiteralPath $installDir)) "the uninstall left $installDir behind"
}

function Get-LogText([string]$log) {
    Assert (Test-Path -LiteralPath $log -PathType Leaf) "no log at $log"
    return [System.IO.File]::ReadAllText($log)
}

# What every leg starts from: no CrossFX, no FxSound, no FXVAD devnode, no fxvad.inf package, no
# record (the foreign-devnode tool's guards, rev 2 section 6.3).
function Assert-CleanRunner([string]$name) {
    Assert (-not (Test-Path -LiteralPath $installDir)) "$installDir exists already"
    Assert (-not (Test-FxsoundInstalled)) 'the original FxSound is registered on this runner'
    Assert (@(Get-Process -Name 'FxSound' -ErrorAction SilentlyContinue).Count -eq 0) 'a program named FxSound.exe runs on this runner'
    Assert (@(Get-FxvadDevnodes).Count -eq 0) "a $hardwareId devnode exists already: $(@(Get-FxvadDevnodes) -join ', ')"
    Assert (@(Get-FxvadPackages).Count -eq 0) "an fxvad.inf package is staged already: $(@(Get-FxvadPackages) -join ', ')"
    Assert (-not (Test-Record)) "HKLM\$recordKey exists already"
    Write-PnpListing "$name-before"
}

# Installed, with the edition values; the licences and the notice when the setup carries the
# driver (F2); returns FxvadBundled.
function Assert-SetupInstalled([string]$what) {
    Assert (Test-Path -LiteralPath (Join-Path $installDir 'crossfx.exe') -PathType Leaf) "$what installed no crossfx.exe"
    Assert (Test-Path -LiteralPath (Join-Path $installDir 'crossfx-driver-setup.exe') -PathType Leaf) "$what installed no driver helper"
    Assert ((Get-HklmValue $crossFxKey 'Edition') -eq 'setup') "$what recorded no Edition = setup"
    $bundled = Get-HklmValue $crossFxKey 'FxvadBundled'
    Assert ($bundled -eq 0 -or $bundled -eq 1) "$what recorded FxvadBundled = '$bundled'"
    foreach ($relative in $driverLicences) {
        $present = Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf
        if ($bundled -eq 1) {
            Assert $present "$what carries the driver but installed no $relative"
        } else {
            Assert (-not $present) "$what carries no driver but installed $relative"
        }
    }
    return $bundled
}

# Nothing of the driver: no package files in CrossFX's folder, then nothing on the system.
function Assert-NoDriver([string]$what) {
    foreach ($relative in $packageFiles) {
        Assert (-not (Test-Path -LiteralPath (Join-Path $installDir $relative))) "$what installed $relative"
    }
    Assert-NoDriverOnSystem $what
}

# No devnode, package or record (the package files in CrossFX's folder aside: a chosen task
# installs them before the helper runs, and they go with the uninstall).
function Assert-NoDriverOnSystem([string]$what) {
    Assert (@(Get-FxvadDevnodes).Count -eq 0) "$what left a $hardwareId devnode: $(@(Get-FxvadDevnodes) -join ', ')"
    Assert (@(Get-FxvadPackages).Count -eq 0) "$what left an fxvad.inf package: $(@(Get-FxvadPackages) -join ', ')"
    Assert (-not (Test-Record)) "$what left HKLM\$recordKey"
}

function Assert-Uninstalled([string]$what) {
    foreach ($name in @('Edition', 'FxvadBundled', 'FxvadOutcome', 'FxvadOutcomeTime')) {
        Assert ($null -eq (Get-HklmValue $crossFxKey $name)) "$what left HKLM\$crossFxKey $name behind"
    }
    Assert-NoDriver $what
}

# A silent install without a task switch: CrossFX and no driver.
function Test-SilentWithoutSwitch([string]$setup, [string]$name) {
    Assert-CleanRunner $name
    $log = Join-Path $LogDir "$name-install.log"
    $code = Invoke-Setup $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$log`""
    Assert ($code -eq 0) "$name exited with $code"
    $bundled = Assert-SetupInstalled $name
    Assert-NoDriver $name
    $text = Get-LogText $log
    if ($bundled -eq 1) {
        Assert ($text.Contains('A silent install without /MERGETASKS="fxvad": the driver is not offered')) "$name's log does not say the silent install left the driver out"
    }
    Assert (-not $text.Contains('The driver step: crossfx-driver-setup.exe install')) "$name ran the helper's install"
    Write-PnpListing "$name-installed"
    $uninstallLog = Join-Path $LogDir "$name-uninstall.log"
    Invoke-Uninstall $uninstallLog
    Assert ((Get-LogText $uninstallLog).Contains('The driver step: crossfx-driver-setup.exe remove --dry-run')) "$name's uninstaller did not run its driver step"
    Assert-Uninstalled $name
    Write-PnpListing "$name-uninstalled"
    Write-Host "  $name`: installed without the driver (FxvadBundled = $bundled), uninstalled clean"
}

if ($Leg -contains 'T-C3') {
    Write-Step 'T-C3: the published setup program, silent, no task switch'
    Assert ($PublishedSetup -and (Test-Path -LiteralPath $PublishedSetup -PathType Leaf)) 'T-C3 needs -PublishedSetup'
    Test-SilentWithoutSwitch $PublishedSetup 'T-C3-published'
    Write-Step 'T-C3: the CI-only setup program, silent, no task switch'
    Assert ($CiServerSetup -and (Test-Path -LiteralPath $CiServerSetup -PathType Leaf)) 'T-C3 needs -CiServerSetup'
    Test-SilentWithoutSwitch $CiServerSetup 'T-C3-ci-server'
}

if ($Leg -contains 'T-C4') {
    Write-Step "T-C4: the CI-only setup program, silent, /MERGETASKS=`"fxvad`" (branch $Branch)"
    Assert ($CiServerSetup -and (Test-Path -LiteralPath $CiServerSetup -PathType Leaf)) 'T-C4 needs -CiServerSetup'
    $name = 'T-C4'
    Assert-CleanRunner $name
    $log = Join-Path $LogDir "$name-install.log"
    $code = Invoke-Setup $CiServerSetup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /MERGETASKS=`"fxvad`" /LOG=`"$log`""
    $bundled = Assert-SetupInstalled $name
    Assert ($bundled -eq 1) 'the CI-only setup program carries no driver'
    $text = Get-LogText $log
    Assert ($text.Contains('The driver is offered')) "$name's setup did not offer the driver on the runner"
    Assert ($text.Contains('The driver step: crossfx-driver-setup.exe install')) "$name's setup did not run the helper's install"
    $outcome = Get-HklmValue $crossFxKey 'FxvadOutcome'
    Write-Host "  setup exit code $code, the helper's FxvadOutcome $outcome"
    Write-PnpListing "$name-installed"
    if ($Branch -eq 'none') {
        # Server refuses the driver: failed and rolled back, nothing of it left.
        Assert ($code -eq 100) "$name's setup exited with $code, not 100 (the driver step failed and was rolled back)"
        Assert ($null -ne $outcome -and @(12, 20) -contains [int]$outcome) "$name's FxvadOutcome is '$outcome', not 20 (or 12 before the first pin)"
        Assert-NoDriverOnSystem $name
        Assert ($text.Contains('driver helper: ')) "$name's setup log holds none of the helper's lines"
    } else {
        Assert ($code -eq 0) "$name's setup exited with $code, not 0"
        Assert ([int]$outcome -eq 0) "$name's FxvadOutcome is '$outcome', not 0"
        Assert (Test-Record) "$name committed no record"
        Assert ((Get-HklmValue $recordKey 'State') -eq 'installed') "$name's record is not in the state installed"
        $instance = Get-HklmValue $recordKey 'DeviceInstanceId'
        Assert ($instance -and (@(Get-FxvadDevnodes) -contains $instance)) "$name's record names '$instance', which is not a present $hardwareId devnode"
        Assert ($text.Contains('setup.action=install')) "$name's helper did not run row 11"
        foreach ($relative in $packageFiles) {
            Assert (Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf) "$name installed no $relative"
        }
    }
    # The silent uninstall takes the question's default: Yes on exit 0, so the device, the package
    # and the record go (rev 2 section 3.4.3).
    $uninstallLog = Join-Path $LogDir "$name-uninstall.log"
    Invoke-Uninstall $uninstallLog
    $uninstallText = Get-LogText $uninstallLog
    Assert ($uninstallText.Contains('The driver step: crossfx-driver-setup.exe remove --dry-run')) "$name's uninstaller did not run its driver step"
    if ($Branch -ne 'none') {
        Assert ($uninstallText.Contains('crossfx-driver-setup.exe remove ended with exit code 0')) "$name's uninstaller did not run remove to its end"
    }
    Assert-Uninstalled $name
    Write-PnpListing "$name-uninstalled"
    Write-Host "  $name`: branch $Branch, setup exit code $code, uninstalled clean"
}

Write-Host ''
Write-Host "The driver legs $($Leg -join ', ') check out."
