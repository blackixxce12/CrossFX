<#
.SYNOPSIS
    The driver's CI legs for the setup program, T-C3 and T-C4, and for the .msi, T-C2, T-C4m,
    T-C4r and T-C10m (driver design rev 3, section 7.2; rev 2, section 6.3). They install and uninstall CrossFX for real, on a throw-away GitHub-hosted
    runner only, and refuse everywhere else.

.DESCRIPTION
    T-C3: the published setup.exe, silent, without a task switch; then the CI-only setup program
    (built with /DCiServerDriverTest=1, which offers the driver on Windows Server too), silent,
    without a task switch. Each has to install CrossFX with its edition values, the driver's
    licences and notice when it carries the driver, and no driver: no new ROOT\FXVAD devnode, no
    new fxvad.inf package in the driver store, no record under HKLM\SOFTWARE\CrossFX\Fxvad. The
    CI-only build would offer the task on the runner, so its silent install proves the silent
    opt-in (OD2): no /MERGETASKS="fxvad", no driver. The CI-only build then installs once more with
    /CIFORCEELEVATEDPLAN=1 (a switch only that build has): the plan as the original user is taken
    for one that did not start, so that the elevated fallback RunPlanElevated runs on the runner
    (it extracts the helper again, holds it, checks its SHA-256 and runs it): its log has to say
    "The driver plan ran elevated: exit code 0" and never that the copy is not the packed one.

    T-C4: the CI-only setup program, silent, /MERGETASKS="fxvad". The helper's "install" has to
    run from the setup (its lines in the setup log). What it ends with depends on T-C0's branch
    (-Branch):
      * none (until branch A or B exists): Windows Server never loads the attestation-signed
        driver, so the install fails and is rolled back: setup exit code 100, the helper's
        FxvadOutcome a failure, and nothing of the driver left;
      * A or B: setup exit code 0, a record committed for a ROOT\FXVAD devnode CrossFX created;
        then the adoption of a device with only its tag (fix round 1 of wave 3a, pa2): the
        installed helper's "forget" drops the record and leaves the devnode, and a second silent
        setup without a task switch has to find it (the plan), run "install --owned-only", rebuild
        the record from the tag (row 4) with the same RecordId and the same devnode, and create
        no new device; the silent uninstall then takes the question's default, Yes, and removes
        the devnode, the package and the record.
    Either way the uninstaller's driver step has to run (its lines in the uninstall log), and the
    uninstall has to leave no edition value, outcome value or record behind.
    Then, in any branch, a setup with /MERGETASKS="fxvad" /CIHELPERNOTSTART=1 (a switch only the
    CI-only build has: the helper's name is a file that is not there): the helper does not start,
    the setup exits with 100 and records the failure itself (FxvadOutcome = 20, R2), which the
    uninstall then deletes.

    Every leg logs, read-only, "pnputil /enum-devices /deviceid ROOT\FXVAD /drivers" and
    "pnputil /enum-drivers /class MEDIA" before and after.

    The .msi's legs (section 3.5; W3m):

    T-C2: the published .msi, msiexec /qn without ADDLOCAL. CrossFX, the driver helper, the
    edition values (Edition = msi) and, when the package carries the driver, its licences and
    notice; no driver: no package files, no devnode, no package, no record; the helper's install
    never ran (FxvadInstall skipped). The uninstall runs FxvadRemove (the helper's
    "remove --dry-run") and leaves no edition or outcome value behind.

    T-C4m: the CI-only .msi (built with -d CiServerDriverTest=1), msiexec /qn ADDLOCAL=ALL.
    FxvadRunInit makes the run's id and FxvadInstall runs "install --record-id <that id>"; branch
    none: the helper's FxvadOutcome a failure, msiexec 0 all the same (Return="ignore"), nothing
    of the driver on the system; A or B: a record committed whose RecordId is the run's id, then a
    same-version upgrade (-CiServerMsiRebuild, a second build of the same version, whose product
    code differs) that keeps the RecordId, a maintenance run and a repair (REINSTALL=ALL) that
    both run "install --owned-only" and keep the record and the devnode, then Modify with
    REMOVE=FxvadDriver, whose FxvadRemove removes the devnode, the package and the record while
    the licences stay; the uninstall then runs FxvadRemove with nothing left to remove. In branch
    none the uninstall's silent default (remove on the dry run's 0) has nothing to remove either.
    Last, in any branch (R2), a fresh install with ADDLOCAL=ALL CROSSFXCIHELPERNOTSTART=1: the
    build's CI-only action renames the helper right before FxvadInstall, which cannot start it;
    msiexec still exits 0, FxvadOutcomeEnsure records FxvadOutcome = 20, and nothing of the driver
    is on the system; the leg renames the helper back, and the uninstall is clean.

    T-C4r: the CI-only .msi, msiexec /qn ADDLOCAL=ALL CROSSFXCIFAILAFTERDRIVER=1: a deferred
    action of that build fails right after FxvadInstall, so the installation is rolled back
    (msiexec 1603) and FxvadInstallRollback runs "rollback --record-id <the run's id>", shown by
    the helper's own rollback line in the log: nothing of CrossFX and nothing of the driver is
    left. Only branch A or B shows the rollback undoing a device.

    T-C10m: the CI-only .msi with ADDLOCAL=ALL, upgraded to a .msi without the driver
    (-NoDriverMsi, bundle = false, built with -d DriverLicenceDir), then uninstalled. The
    upgrade's removal of the old version runs no driver step; the record (A or B) and with it the
    licences stay (section 3.5 item 8), the package files go; the uninstall of the version
    without the driver removes the devnode, the package and the record.

    Wired into the windows-driver-legs job by W4 (section 3.9). Never run on a developer's or the
    owner's computer: no driver, no setup program, no .msi and no uninstaller runs there
    (section 7.5).

.PARAMETER Leg
    The legs to run: any of T-C2, T-C3, T-C4, T-C4m, T-C4r, T-C10m (the default: the setup
    program's T-C3 and T-C4).

.PARAMETER PublishedSetup
    The published crossfx-<v>-windows-x64-setup.exe (T-C3's first half).

.PARAMETER CiServerSetup
    The CI-only setup program built with /DCiServerDriverTest=1 over the driver tree; never
    uploaded (T-B4).

.PARAMETER PublishedMsi
    The published crossfx-<v>-windows-x64.msi (T-C2).

.PARAMETER CiServerMsi
    The CI-only .msi built with -d Fxvad=1 -d CiServerDriverTest=1 over the driver tree; never
    uploaded (T-B4m). T-C4m, T-C4r, T-C10m.

.PARAMETER CiServerMsiRebuild
    A second build of CiServerMsi from the same tree (the same version, another product code):
    T-C4m's same-version upgrade (A or B).

.PARAMETER NoDriverMsi
    A .msi without the driver (bundle = false) with the driver's licences (-d DriverLicenceDir),
    of CiServerMsi's version or a later one: T-C10m.

.PARAMETER Branch
    T-C0's branch: none, A or B.

.PARAMETER LogDir
    Where the setup and uninstall logs and the pnputil listings go (kept as the job's artefact).
#>
[CmdletBinding()]
param(
    [ValidateSet('T-C2', 'T-C3', 'T-C4', 'T-C4m', 'T-C4r', 'T-C10m')]
    [string[]]$Leg = @('T-C3', 'T-C4'),
    [string]$PublishedSetup,
    [string]$CiServerSetup,
    [string]$PublishedMsi,
    [string]$CiServerMsi,
    [string]$CiServerMsiRebuild,
    [string]$NoDriverMsi,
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

# The installed helper (crossfx-driver-setup.exe in CrossFX's folder) with one command; its lines
# into $output. The runner is elevated, which the helper's changing commands need.
function Invoke-Helper([string]$helperArguments, [string]$output) {
    $helper = Join-Path $installDir 'crossfx-driver-setup.exe'
    Assert (Test-Path -LiteralPath $helper -PathType Leaf) "$helper does not exist"
    $process = Start-Process -FilePath $helper -ArgumentList $helperArguments -Wait -PassThru -NoNewWindow -RedirectStandardOutput $output -RedirectStandardError "$output.err"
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
function Assert-SetupInstalled([string]$what, [string]$edition = 'setup') {
    Assert (Test-Path -LiteralPath (Join-Path $installDir 'crossfx.exe') -PathType Leaf) "$what installed no crossfx.exe"
    Assert (Test-Path -LiteralPath (Join-Path $installDir 'crossfx-driver-setup.exe') -PathType Leaf) "$what installed no driver helper"
    Assert ((Get-HklmValue $crossFxKey 'Edition') -eq $edition) "$what recorded no Edition = $edition"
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
function Test-SilentWithoutSwitch([string]$setup, [string]$name, [string]$extraArguments = '', [switch]$ElevatedPlan) {
    Assert-CleanRunner $name
    $log = Join-Path $LogDir "$name-install.log"
    $code = Invoke-Setup $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- $extraArguments /LOG=`"$log`""
    Assert ($code -eq 0) "$name exited with $code"
    $bundled = Assert-SetupInstalled $name
    Assert-NoDriver $name
    $text = Get-LogText $log
    if ($bundled -eq 1) {
        Assert ($text.Contains('A silent install without /MERGETASKS="fxvad": the driver is not offered')) "$name's log does not say the silent install left the driver out"
    }
    Assert (-not $text.Contains('The driver step: crossfx-driver-setup.exe install')) "$name ran the helper's install"
    if ($ElevatedPlan) {
        # RunPlanElevated (fix round 1 of wave 3a, pa1; R3): forced by the CI-only build's switch,
        # it extracts the helper again, holds it, finds the packed SHA-256 and runs the plan.
        Assert ($text.Contains('The driver plan did not start as the original user; running it elevated')) "$name's plan did not take the elevated fallback"
        Assert ($text.Contains('The driver plan ran elevated: exit code 0')) "$name's elevated plan did not run to exit code 0"
        Assert (-not $text.Contains('is not the one this setup carries')) "$name's elevated plan found another helper than the packed one"
        Assert (-not $text.Contains('The driver plan ran as the original user')) "$name's plan ran as the original user although it was skipped"
    } else {
        Assert (-not $text.Contains('The driver plan ran elevated')) "$name's plan fell back to the elevated run"
    }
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
    Write-Step 'T-C3: the CI-only setup program, silent, no task switch, the plan forced to its elevated fallback'
    Test-SilentWithoutSwitch $CiServerSetup 'T-C3-ci-server-elevated-plan' '/CIFORCEELEVATEDPLAN=1' -ElevatedPlan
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
    # The plan ran as the original user, not through the elevated fallback (pa5): the setup runs
    # elevated on the runner, so the original user is the same token, and its run writes the
    # output file in {tmp}.
    Assert ($text.Contains('The driver plan ran as the original user: exit code 0')) "$name's plan did not run as the original user"
    Assert (-not $text.Contains('The driver plan ran elevated')) "$name's plan fell back to the elevated run"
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
        # The adoption of CrossFX's device with only its tag, as an uninstall that kept the device
        # leaves it (fix round 1 of wave 3a, pa2; R3): the installed helper's "forget" drops the
        # record and writes the tag; a later silent setup, with no task switch, has to find the
        # device with the plan, run "install --owned-only" and rebuild the record from the tag.
        $recordId = Get-HklmValue $recordKey 'RecordId'
        $instance = Get-HklmValue $recordKey 'DeviceInstanceId'
        $devnodes = @(Get-FxvadDevnodes)
        $forgetCode = Invoke-Helper 'forget' (Join-Path $LogDir "$name-forget.txt")
        Assert ($forgetCode -eq 0) "$name's 'forget' exited with $forgetCode, not 0"
        Assert (-not (Test-Record)) "$name's 'forget' left the record"
        Assert ((@(Get-FxvadDevnodes) -join ',') -eq ($devnodes -join ',')) "$name's 'forget' changed the devnodes"
        $adoptLog = Join-Path $LogDir "$name-adopt.log"
        $adoptCode = Invoke-Setup $CiServerSetup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$adoptLog`""
        Assert ($adoptCode -eq 0) "$name's setup over the tagged device exited with $adoptCode, not 0"
        $adoptText = Get-LogText $adoptLog
        Assert ($adoptText.Contains('The driver step: crossfx-driver-setup.exe install --owned-only')) "$name's setup did not run install --owned-only for the tagged device"
        Assert ($adoptText.Contains('row 4: the record is rebuilt from')) "$name's helper did not rebuild the record from the tag"
        Assert (-not $adoptText.Contains('setup.action=none')) "$name's helper found nothing of CrossFX's"
        Assert (Test-Record) "$name's setup left no record for the tagged device"
        Assert ((Get-HklmValue $recordKey 'RecordId') -eq $recordId) "$name's rebuilt record has another RecordId"
        Assert ((Get-HklmValue $recordKey 'DeviceInstanceId') -eq $instance) "$name's rebuilt record names another devnode"
        Assert ((@(Get-FxvadDevnodes) -join ',') -eq ($devnodes -join ',')) "$name's adoption created or removed a devnode"
        Write-PnpListing "$name-adopted"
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

    # A helper that does not start (R2): the CI-only build's /CIHELPERNOTSTART=1 names a helper
    # that is not there. Nobody else writes an outcome, so the setup records the failure itself.
    $name = 'T-C4-nohelper'
    Assert-CleanRunner $name
    $log = Join-Path $LogDir "$name-install.log"
    $code = Invoke-Setup $CiServerSetup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /MERGETASKS=`"fxvad`" /CIHELPERNOTSTART=1 /LOG=`"$log`""
    Assert ($code -eq 100) "$name's setup exited with $code, not 100 (the driver step failed)"
    $null = Assert-SetupInstalled $name
    $text = Get-LogText $log
    Assert ($text.Contains('The driver helper is not there')) "$name's helper was found"
    Assert ($text.Contains('The helper left no FxvadOutcome for this run: 20 (failed) is recorded')) "$name's setup did not record the failure"
    Assert ((Get-HklmValue $crossFxKey 'FxvadOutcome') -eq 20) "$name's FxvadOutcome is not 20"
    Assert-NoDriverOnSystem $name
    $uninstallLog = Join-Path $LogDir "$name-uninstall.log"
    Invoke-Uninstall $uninstallLog
    Assert-Uninstalled $name
    Write-Host "  $name`: setup exit code $code, FxvadOutcome 20 recorded by the setup, uninstalled clean"
}

# ------------------------------------------------------------------------------ the .msi's legs

function Invoke-Msi([string]$arguments) {
    $process = Start-Process -FilePath 'msiexec.exe' -ArgumentList $arguments -Wait -PassThru
    return $process.ExitCode
}

function Install-Msi([string]$msi, [string]$properties, [string]$log) {
    return Invoke-Msi "/i `"$msi`" /qn /norestart $properties /l*v `"$log`""
}

# The product's own uninstall, by the package it was installed from; 0, or 3010 when the helper's
# remove asked for a restart (which the .msi does not pass on: section 3.5 item 5).
function Uninstall-Msi([string]$msi, [string]$log) {
    $code = Invoke-Msi "/x `"$msi`" /qn /norestart /l*v `"$log`""
    Assert ($code -eq 0 -or $code -eq 3010) "the .msi's uninstall exited with $code"
    Assert (@(Get-UninstallEntries).Count -eq 0) 'the .msi''s uninstall left its Apps and Features entry behind'
    Assert (-not (Test-Path -LiteralPath $installDir)) "the .msi's uninstall left $installDir behind"
}

# The current UTC time as a FILETIME, the helper's clock for FxvadOutcomeTime.
function Get-FileTimeNow {
    return [DateTime]::UtcNow.ToFileTimeUtc()
}

# The helper's outcome of an install started after $since: its code, or $null when no install ran.
function Get-OutcomeSince([long]$since) {
    $time = Get-HklmValue $crossFxKey 'FxvadOutcomeTime'
    if ($null -eq $time -or [long]$time -lt $since) {
        return $null
    }
    return [int](Get-HklmValue $crossFxKey 'FxvadOutcome')
}

# The run's id FxvadRunInit logged ("FxvadRunInit: FXVADRUNID = {...}").
function Get-RunId([string]$text, [string]$what) {
    $found = [regex]::Match($text, 'FxvadRunInit: FXVADRUNID = (\{[0-9A-F]{8}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{4}-[0-9A-F]{12}\})')
    Assert $found.Success "$what's log has no run id from FxvadRunInit"
    return $found.Groups[1].Value
}

# A deferred action of the package ran (Windows Installer logs the op as the script runs it). In a
# major upgrade the old version's removal logs into the same /l*v file, so the old version's
# FxvadRemove shows here too (pb4); "Skipping action" lines say nothing of which product they are.
function Test-ActionRan([string]$text, [string]$action) {
    return $text.Contains("Executing op: CustomActionSchedule(Action=$action,")
}

# After a committed install (branch A or B): the record names a present devnode of the hardware id
# above and the run's id.
function Assert-Committed([string]$what, [string]$runId) {
    Assert (Test-Record) "$what committed no record"
    Assert ((Get-HklmValue $recordKey 'State') -eq 'installed') "$what's record is not in the state installed"
    $instance = Get-HklmValue $recordKey 'DeviceInstanceId'
    Assert ($instance -and (@(Get-FxvadDevnodes) -contains $instance)) "$what's record names '$instance', which is not a present $hardwareId devnode"
    Assert ((Get-HklmValue $recordKey 'RecordId') -eq $runId) "$what's RecordId is not the run's id $runId"
    Assert (@(Get-FxvadPackages).Count -gt 0) "$what left no fxvad.inf package in the driver store"
}

if ($Leg -contains 'T-C2') {
    Write-Step 'T-C2: the published .msi, /qn, no ADDLOCAL'
    Assert ($PublishedMsi -and (Test-Path -LiteralPath $PublishedMsi -PathType Leaf)) 'T-C2 needs -PublishedMsi'
    $name = 'T-C2'
    Assert-CleanRunner $name
    $since = Get-FileTimeNow
    $log = Join-Path $LogDir "$name-install.log"
    $code = Install-Msi $PublishedMsi '' $log
    Assert ($code -eq 0) "$name's install exited with $code"
    $bundled = Assert-SetupInstalled $name 'msi'
    Assert-NoDriver $name
    $text = Get-LogText $log
    Assert (-not (Test-ActionRan $text 'FxvadInstall')) "$name ran the helper's install"
    Assert ($null -eq (Get-OutcomeSince $since)) "$name's helper ran an install (FxvadOutcome written)"
    Write-PnpListing "$name-installed"
    $uninstallLog = Join-Path $LogDir "$name-uninstall.log"
    Uninstall-Msi $PublishedMsi $uninstallLog
    $uninstallText = Get-LogText $uninstallLog
    Assert (Test-ActionRan $uninstallText 'FxvadRemove') "$name's uninstall did not run its driver step"
    Assert ($uninstallText.Contains('remove --dry-run')) "$name's uninstall log does not show the helper's dry run"
    Assert-Uninstalled $name
    Write-PnpListing "$name-uninstalled"
    Write-Host "  $name`: installed without the driver (FxvadBundled = $bundled), uninstalled clean"
}

if ($Leg -contains 'T-C4m') {
    Write-Step "T-C4m: the CI-only .msi, /qn ADDLOCAL=ALL (branch $Branch)"
    Assert ($CiServerMsi -and (Test-Path -LiteralPath $CiServerMsi -PathType Leaf)) 'T-C4m needs -CiServerMsi'
    $name = 'T-C4m'
    Assert-CleanRunner $name
    $since = Get-FileTimeNow
    $log = Join-Path $LogDir "$name-install.log"
    $code = Install-Msi $CiServerMsi 'ADDLOCAL=ALL' $log
    $bundled = Assert-SetupInstalled $name 'msi'
    Assert ($bundled -eq 1) 'the CI-only .msi carries no driver'
    foreach ($relative in $packageFiles) {
        Assert (Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf) "$name installed no $relative"
    }
    $text = Get-LogText $log
    $runId = Get-RunId $text $name
    Assert (Test-ActionRan $text 'FxvadInstall') "$name did not run FxvadInstall"
    Assert ($text.Contains("install --record-id $runId")) "$name's FxvadInstall was not given the run's id"
    $outcome = Get-OutcomeSince $since
    Assert ($null -ne $outcome) "$name's helper wrote no FxvadOutcome"
    Write-Host "  msiexec exit code $code, run id $runId, the helper's FxvadOutcome $outcome"
    Write-PnpListing "$name-installed"
    if ($Branch -eq 'none') {
        # Server refuses the driver: the helper rolled itself back; the installation goes on.
        Assert ($code -eq 0) "$name's install exited with $code, not 0 (the driver step never fails it)"
        Assert (@(12, 20) -contains $outcome) "$name's FxvadOutcome is '$outcome', not 20 (or 12 before the first pin)"
        Assert-NoDriverOnSystem $name
    } else {
        Assert ($code -eq 0) "$name's install exited with $code, not 0"
        Assert ($outcome -eq 0) "$name's FxvadOutcome is '$outcome', not 0"
        Assert-Committed $name $runId
        $instance = Get-HklmValue $recordKey 'DeviceInstanceId'
        # A same-version upgrade (another build, another product code): the feature's state carried
        # over, FxvadInstall with a new run id, which finds CrossFX's device current (row 6) and
        # keeps the RecordId and the devnode.
        Assert ($CiServerMsiRebuild -and (Test-Path -LiteralPath $CiServerMsiRebuild -PathType Leaf)) 'T-C4m (A or B) needs -CiServerMsiRebuild'
        $upgradeLog = Join-Path $LogDir "$name-upgrade.log"
        $code = Install-Msi $CiServerMsiRebuild '' $upgradeLog
        Assert ($code -eq 0) "$name's same-version upgrade exited with $code"
        $upgradeText = Get-LogText $upgradeLog
        Assert (-not (Test-ActionRan $upgradeText 'FxvadRemove')) "$name's upgrade ran the old version's FxvadRemove"
        Assert ((Get-RunId $upgradeText "$name's upgrade") -ne $runId) "$name's upgrade reused the run id"
        Assert-Committed "$name's upgrade" $runId
        Assert ((Get-HklmValue $recordKey 'DeviceInstanceId') -eq $instance) "$name's upgrade changed the devnode"
        $CiServerMsi = $CiServerMsiRebuild
        # The maintenance branches (section 3.5 items 3 and 6; fix round 1 of wave 3a, pb6, pb8).
        # A maintenance run that leaves the feature as it is, then a repair: both "install
        # --owned-only", never "install" with a new id, and the record and the devnode stay.
        foreach ($pass in @(@('maintenance', ''), @('repair', 'REINSTALL=ALL REINSTALLMODE=omus'))) {
            $passLog = Join-Path $LogDir "$name-$($pass[0]).log"
            $code = Install-Msi $CiServerMsi $pass[1] $passLog
            Assert ($code -eq 0) "$name's $($pass[0]) exited with $code"
            $passText = Get-LogText $passLog
            Assert (Test-ActionRan $passText 'FxvadInstall') "$name's $($pass[0]) did not run FxvadInstall"
            Assert ($passText.Contains('install --owned-only')) "$name's $($pass[0]) did not run install --owned-only"
            Assert (-not $passText.Contains('crossfx-driver-setup.exe" install --record-id')) "$name's $($pass[0]) ran a full install"
            Assert (-not (Test-ActionRan $passText 'FxvadRemove')) "$name's $($pass[0]) ran FxvadRemove"
            Assert-Committed "$name's $($pass[0])" $runId
            Assert ((Get-HklmValue $recordKey 'DeviceInstanceId') -eq $instance) "$name's $($pass[0]) changed the devnode"
        }
        # Modify removes the driver feature: FxvadRemove's dry run says 0 and "remove" takes the
        # devnode, the package and the record; Windows Installer takes the package files; the
        # licences stay with CrossFX (the main feature's).
        $modifyLog = Join-Path $LogDir "$name-modify-remove.log"
        $code = Install-Msi $CiServerMsi 'REMOVE=FxvadDriver' $modifyLog
        Assert ($code -eq 0 -or $code -eq 3010) "$name's Modify (REMOVE=FxvadDriver) exited with $code"
        $modifyText = Get-LogText $modifyLog
        Assert (Test-ActionRan $modifyText 'FxvadRemove') "$name's Modify did not run FxvadRemove"
        Assert (-not (Test-ActionRan $modifyText 'FxvadInstall')) "$name's Modify ran FxvadInstall"
        Assert-NoDriver "$name's Modify"
        foreach ($relative in $driverLicences) {
            Assert (Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf) "$name's Modify removed $relative"
        }
        Assert ((Get-HklmValue $crossFxKey 'Edition') -eq 'msi') "$name's Modify removed the edition"
    }
    $uninstallLog = Join-Path $LogDir "$name-uninstall.log"
    Uninstall-Msi $CiServerMsi $uninstallLog
    Assert (Test-ActionRan (Get-LogText $uninstallLog) 'FxvadRemove') "$name's uninstall did not run its driver step"
    Assert-Uninstalled $name
    Write-PnpListing "$name-uninstalled"
    Write-Host "  $name`: branch $Branch, uninstalled clean"

    # A helper that does not start (R2): the CI-only build's CROSSFXCIHELPERNOTSTART=1 renames the
    # installed helper right before FxvadInstall. The install still succeeds, nobody but the
    # package can write an outcome, and FxvadOutcomeEnsure records the failure.
    $name = 'T-C4m-nohelper'
    Assert-CleanRunner $name
    $since = Get-FileTimeNow
    $log = Join-Path $LogDir "$name-install.log"
    $code = Install-Msi $CiServerMsi 'ADDLOCAL=ALL CROSSFXCIHELPERNOTSTART=1' $log
    # The leg puts the helper back first, whatever happens next, so that the uninstall finds it.
    $helperPath = Join-Path $installDir 'crossfx-driver-setup.exe'
    $hiddenPath = "$helperPath.ci-hidden"
    $hidden = Test-Path -LiteralPath $hiddenPath -PathType Leaf
    if ($hidden) {
        Rename-Item -LiteralPath $hiddenPath -NewName 'crossfx-driver-setup.exe'
    }
    Assert ($code -eq 0) "$name's install exited with $code, not 0 (the driver step never fails it)"
    Assert $hidden "$name's CI-only action did not hide the helper"
    $null = Assert-SetupInstalled $name 'msi'
    $text = Get-LogText $log
    Assert (Test-ActionRan $text 'FxvadInstall') "$name did not run FxvadInstall"
    Assert (Test-ActionRan $text 'FxvadOutcomeEnsure') "$name did not run FxvadOutcomeEnsure"
    Assert ($text.Contains('FxvadOutcomeEnsure: the helper recorded no outcome for this run')) "$name's FxvadOutcomeEnsure did not record the failure"
    Assert ((Get-OutcomeSince $since) -eq 20) "$name's FxvadOutcome is not 20, or is not from this run"
    Assert-NoDriverOnSystem $name
    $uninstallLog = Join-Path $LogDir "$name-uninstall.log"
    Uninstall-Msi $CiServerMsi $uninstallLog
    Assert-Uninstalled $name
    Write-Host "  $name`: msiexec exit code $code, FxvadOutcome 20 recorded by the package, uninstalled clean"
}

if ($Leg -contains 'T-C4r') {
    Write-Step "T-C4r: the CI-only .msi, /qn ADDLOCAL=ALL, failing after FxvadInstall (branch $Branch)"
    Assert ($CiServerMsi -and (Test-Path -LiteralPath $CiServerMsi -PathType Leaf)) 'T-C4r needs -CiServerMsi'
    $name = 'T-C4r'
    Assert-CleanRunner $name
    $since = Get-FileTimeNow
    $log = Join-Path $LogDir "$name-install.log"
    $code = Install-Msi $CiServerMsi 'ADDLOCAL=ALL CROSSFXCIFAILAFTERDRIVER=1' $log
    Assert ($code -eq 1603) "$name's install exited with $code, not 1603 (rolled back)"
    $text = Get-LogText $log
    $runId = Get-RunId $text $name
    Assert (Test-ActionRan $text 'FxvadInstall') "$name did not run FxvadInstall"
    Assert ($text.Contains("rollback --record-id $runId")) "$name's rollback did not name the run's id"
    Assert ($text.Contains('CiFailAfterFxvadInstall')) "$name's failing action did not run"
    # The rollback action ran (pb5), not only its scheduling: its command line above is logged
    # when the script records the op, so the proof is the helper's own "rollback" line, which
    # WixQuietExec logs as the helper runs. Branch none: the helper's install rolled itself back
    # and deleted the record, so rollback finds none; only branch A or B shows it undoing a device.
    if ($Branch -eq 'none') {
        Assert ($text.Contains('no record: nothing of that run to undo')) "$name's FxvadInstallRollback did not run"
    } else {
        Assert ($text.Contains("rollback of the run $runId")) "$name's FxvadInstallRollback did not undo the run"
    }
    $outcome = Get-OutcomeSince $since
    Write-Host "  msiexec exit code $code, run id $runId, the helper's FxvadOutcome $outcome"
    # Nothing of CrossFX, nothing of the driver.
    Assert (@(Get-UninstallEntries).Count -eq 0) "$name's rollback left an Apps and Features entry"
    Assert (-not (Test-Path -LiteralPath $installDir)) "$name's rollback left $installDir"
    Assert-NoDriverOnSystem $name
    foreach ($value in @('Edition', 'FxvadBundled')) {
        Assert ($null -eq (Get-HklmValue $crossFxKey $value)) "$name's rollback left HKLM\$crossFxKey $value"
    }
    # The helper's outcome values are written outside the installation's script, so a rollback
    # leaves them (they say what the last run of the helper did); taken away here so that the next
    # leg starts clean.
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $base.OpenSubKey($crossFxKey, $true)
        if ($null -ne $key) {
            try {
                foreach ($value in @('FxvadOutcome', 'FxvadOutcomeTime')) {
                    $key.DeleteValue($value, $false)
                }
            } finally {
                $key.Dispose()
            }
        }
    } finally {
        $base.Dispose()
    }
    Write-PnpListing "$name-rolled-back"
    Write-Host "  $name`: branch $Branch, rolled back clean"
}

if ($Leg -contains 'T-C10m') {
    Write-Step "T-C10m: the CI-only .msi with the driver, upgraded to one without it, uninstalled (branch $Branch)"
    Assert ($CiServerMsi -and (Test-Path -LiteralPath $CiServerMsi -PathType Leaf)) 'T-C10m needs -CiServerMsi'
    Assert ($NoDriverMsi -and (Test-Path -LiteralPath $NoDriverMsi -PathType Leaf)) 'T-C10m needs -NoDriverMsi'
    $name = 'T-C10m'
    Assert-CleanRunner $name
    $log = Join-Path $LogDir "$name-install.log"
    $code = Install-Msi $CiServerMsi 'ADDLOCAL=ALL' $log
    Assert ($code -eq 0) "$name's install exited with $code"
    $runId = Get-RunId (Get-LogText $log) $name
    $recorded = $Branch -ne 'none'
    if ($recorded) {
        Assert-Committed $name $runId
    }
    Write-PnpListing "$name-installed"
    $upgradeLog = Join-Path $LogDir "$name-upgrade.log"
    $code = Install-Msi $NoDriverMsi '' $upgradeLog
    Assert ($code -eq 0) "$name's upgrade to the .msi without the driver exited with $code"
    $upgradeText = Get-LogText $upgradeLog
    Assert (-not (Test-ActionRan $upgradeText 'FxvadRemove')) "$name's upgrade ran the old version's FxvadRemove"
    Assert ((Get-HklmValue $crossFxKey 'Edition') -eq 'msi') "$name's upgrade recorded no Edition = msi"
    Assert ((Get-HklmValue $crossFxKey 'FxvadBundled') -eq 0) "$name's upgrade did not record FxvadBundled = 0"
    foreach ($relative in $packageFiles) {
        Assert (-not (Test-Path -LiteralPath (Join-Path $installDir $relative))) "$name's upgrade kept $relative"
    }
    # The licences while the record exists (section 3.5 item 8), and only then.
    foreach ($relative in $driverLicences) {
        $present = Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf
        Assert ($present -eq $recorded) "$name's upgrade: $relative present = $present with the record present = $recorded"
    }
    if ($recorded) {
        Assert-Committed "$name's upgrade" $runId
    } else {
        Assert-NoDriverOnSystem $name
    }
    Write-PnpListing "$name-upgraded"
    $uninstallLog = Join-Path $LogDir "$name-uninstall.log"
    Uninstall-Msi $NoDriverMsi $uninstallLog
    Assert (Test-ActionRan (Get-LogText $uninstallLog) 'FxvadRemove') "$name's uninstall did not run its driver step"
    Assert-Uninstalled $name
    Write-PnpListing "$name-uninstalled"
    Write-Host "  $name`: branch $Branch, the device and the record removed by the version without the driver"
}

Write-Host ''
Write-Host "The driver legs $($Leg -join ', ') check out."
