<#
.SYNOPSIS
    The driver's CI legs: T-C0's probe, for the setup program T-C3 and T-C4, for the .msi T-C2,
    T-C4m, T-C4r and T-C10m, for the helper's crash points T-C5, for a foreign device T-C6, for
    both installers while CrossFX runs T-C13, for the helper's DLL search T-C14, and for the crash
    guard T-C15 (driver design rev 3, section 7.2; rev 2, section 6.3). They install and uninstall
    CrossFX for real, on a throw-away GitHub-hosted runner only, and refuse everywhere else.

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
      * none (T-C0's probe found no branch A): Windows Server never loads the attestation-signed
        driver, so the install fails and is rolled back: setup exit code 100, the helper's
        FxvadOutcome a failure, and nothing of the driver left;
      * A (the CI-only installers carry the helper's CI-only build, -CiHelper of
        build-windows.ps1, whose ci-server-accept takes problem code 52 or 39 on Windows Server as
        installed): setup exit code 0, a record committed for a ROOT\FXVAD devnode CrossFX created;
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

    T-C15 (section 7.2, D30; the owner's DR-6 (b)): the crash guard's restart, with the test-only
    build of crossfx.exe that has the cargo feature crash-test (never shipped: T-B10, T-R10), on
    the runner, no sound (effective mode none, an empty claimed-defaults record). A hidden start
    with its guard; 61 s later the main instance panics (0xC0000409). The guard outlives it and
    starts exactly one crossfx.exe --hide --after-crash of the same image, after writing
    guard-restart.toml, then ends; the restarted instance never panics (the feature arms only the
    main instance started without --after-crash), and its own guard still runs 61 s after its
    start; a --watch call of the test build, kept open past 61 s, does not panic either.
    The restarted instance ended with taskkill /F (exit 1) is not restarted; the test build
    started once more without --after-crash panics within 10 minutes of the restart and is not
    restarted (two panics in all). The guard's log has to say each decision. N11's line and
    last-panic.txt are W7's (the panic hook and the notice): asserted when -N11Line is given,
    reported as not yet asserted otherwise. No repair of the defaults is asserted here.

    T-C13 (rev 2 section 6.3, R28; wave 1's guard): the published setup program installed, CrossFX
    started from it (crossfx.exe --hide and its guard), Restart Manager's RmGetList for crossfx.exe
    logged (each process's ApplicationType and the reboot reasons: how Restart Manager classes the
    guard's hidden window is [open]), then the same setup program run again over it, silent: exit
    code 0, 'Need to restart Windows? No' in its log, both processes closed and none started again
    (no --after-crash start, RestartApplications=no); CrossFX started again and uninstalled: both
    closed, nothing left for a restart (the folder gone). Then the published .msi: installed,
    CrossFX started, every file rewritten (REINSTALL=ALL REINSTALLMODE=amus, standing in for an
    upgrade, as no second version is at hand here) and then uninstalled, each while CrossFX runs:
    msiexec 0, never 3010, both processes closed, no --after-crash start, the folder gone.

    T-C14 (rev 2 section 6.3, R26): the published helper, taken from the .msi's administrative
    image (msiexec /a, no install), copied alone into one folder and beside four copies of the
    decoy DLL (-DecoyDll, packaging\windows\decoy-dll.rs: it writes <its path>.loaded when loaded)
    named newdev.dll, cfgmgr32.dll, msi.dll and bcryptprimitives.dll into another, the working
    directory that folder too; 'plan --summary' and 'plan --json' run in both: the same exit codes,
    and no mark. A control copy of the decoy, loaded on purpose, has to leave its mark, and the
    decoy may import none of the four names itself.

    T-C0 (rev 2 section 6.3; wave 5): the probe. On the base the next three legs share (the CI-only
    setup program with the task and /CIHELPERNOTSTART=1: CrossFX and the package files, nothing of
    the driver), the helper's CI-only build is put at the helper's path and runs "install
    --ci-probe": its acceptance off, Windows Server refuses the driver somewhere, and the run is
    undone. Get-ProbeBranch (payload-checks.ps1) reads the point from its line: problem code 52 or
    39 after E4 is branch A, staging (E1), the install (E4) or another problem code is branch none.
    The branch is the step's output 'branch', which the later legs get as -Branch; the refusal
    point (stage for E1, install for E4, none otherwise) is its output 'refused', -RefusedAt.

    T-C5 (rev 2 section 6.3): install with a fault injected right after each crash point (the
    CI-only helper's --ci-fault-after: stage, create, register, tag, install), then an ordinary
    install: it takes up the interrupted run first (row 3) and finishes (branch A: one device,
    which remove takes away again) or undoes everything (branch none). The fault at stage may leave
    the one unused package rev 2 section 3.2.4 accepts, which the leg deletes on the runner.

    T-C6 (rev 2 section 6.3): a foreign device. The CI-only tool examples\foreign-devnode.rs makes
    a driverless devnode of the driver's hardware id after its guards; plan --summary exits 6,
    install exits 6 and changes nothing, remove exits 2 and leaves it; a second create is refused
    by the tool's guard; the tool removes only the instance it recorded.

    Not here: T-C7 to T-C12 of rev 2 section 6.3. T-C4, T-C4m, T-C4r and T-C10m cover their
    success, idempotency, record and removal paths in branch A; branch B (a test-signed
    null-driver package, [open: feasibility] in rev 2) is not built.

    Wired into the windows-driver-legs job by W4 (section 3.9). Never run on a developer's or the
    owner's computer: no driver, no setup program, no .msi and no uninstaller runs there
    (section 7.5).

.PARAMETER Leg
    The legs to run: any of T-C0, T-C2, T-C3, T-C4, T-C4m, T-C4r, T-C5, T-C6, T-C10m, T-C13, T-C14,
    T-C15 (the default: the setup program's T-C3 and T-C4).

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
    T-C0's branch: none or A (B, a test-signed null-driver package, is not built: rev 2 leaves it
    [open: feasibility], and no leg here needs it). The T-C0 leg sets it for the legs of the same
    call and gives it to the job as its step's output 'branch'.

.PARAMETER RefusedAt
    T-C0's refusal point in branch none: 'stage' (staging, E1, refused), 'install' (E4's
    DiInstallDevice refused) or 'none' (a refusal after E4, or none). T-C5 injects faults only
    after the crash points before it (Test-FaultFires); a run with a fault at or after it is a
    plain refusal. The T-C0 leg sets it for the legs of the same call and gives it to the job as
    its step's output 'refused'.

.PARAMETER CiHelper
    T-C0 and T-C5: the helper's CI-only build (cargo features ci-faults and ci-server-accept,
    target-ci), put at the installed helper's path for the leg and taken away afterwards. Never
    uploaded, never in a published installer (T-B4).

.PARAMETER ForeignDevnodeTool
    T-C6: examples\foreign-devnode.rs built with the cargo feature ci-foreign-devnode (target-ci).

.PARAMETER DecoyDll
    T-C14: the decoy DLL built from packaging\windows\decoy-dll.rs (rustc alone; never shipped).

.PARAMETER CrashTestExe
    T-C15: the test-only crossfx.exe built with the cargo feature crash-test, in a folder laid out
    like the .zip's (presets beside it); never uploaded, never shipped (T-B10).

.PARAMETER N11Line
    T-C15: the line the restarted instance logs for its notice N11, and with it last-panic.txt
    (both W7's). Empty: those two rows are reported as not yet asserted.

.PARAMETER N11Log
    T-C15: the log file N11's line is looked for in (W7's).

.PARAMETER LogDir
    Where the setup and uninstall logs and the pnputil listings go (kept as the job's artefact).
#>
[CmdletBinding()]
param(
    [ValidateSet('T-C0', 'T-C2', 'T-C3', 'T-C4', 'T-C4m', 'T-C4r', 'T-C5', 'T-C6', 'T-C10m', 'T-C13', 'T-C14', 'T-C15')]
    [string[]]$Leg = @('T-C3', 'T-C4'),
    [string]$PublishedSetup,
    [string]$CiServerSetup,
    [string]$PublishedMsi,
    [string]$CiServerMsi,
    [string]$CiServerMsiRebuild,
    [string]$NoDriverMsi,
    [ValidateSet('none', 'A', 'B')]
    [string]$Branch = 'none',
    [ValidateSet('none', 'stage', 'install')]
    [string]$RefusedAt = 'none',
    [string]$CiHelper,
    [string]$ForeignDevnodeTool,
    [string]$DecoyDll,
    [string]$CrashTestExe,
    [string]$N11Line,
    [string]$N11Log,
    [string]$LogDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# The guards of rev 2 section 6.3: a GitHub-hosted runner, thrown away after the job.
if ($env:GITHUB_ACTIONS -ne 'true' -or $env:RUNNER_ENVIRONMENT -ne 'github-hosted') {
    [Console]::Error.WriteLine('these legs install a driver and CrossFX; they run only on a throw-away GitHub-hosted runner')
    exit 1
}

# The CI-only rules the legs share with build-windows.ps1 and its tests: the CI-only helper's
# marker, T-C5's crash points and exit code, Get-ProbeBranch (T-C0) and Get-StageFaultLeftover
# (T-C5). Functions and values only.
. (Join-Path $PSScriptRoot 'payload-checks.ps1')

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
    return (Read-SharedText $log)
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
    # Since 1.2.1 the package files are in CrossFX's folder in every driver-bearing installer,
    # chosen or not (so "Install driver" in Settings can install them later).
    foreach ($relative in $packageFiles) {
        $present = Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf
        if ($bundled -eq 1) {
            Assert $present "$what carries the driver but installed no $relative"
        } else {
            Assert (-not $present) "$what carries no driver but installed $relative"
        }
    }
    return $bundled
}

# No driver on the system (devnode, package in the driver store, record). The package files in
# CrossFX's folder are the installer's business (Assert-SetupInstalled): since 1.2.1 a
# driver-bearing installer lays them down whether or not the driver itself is installed.
function Assert-NoDriver([string]$what) {
    Assert-NoDriverOnSystem $what
    Assert ($null -eq (Get-HklmValue $crossFxKey 'FxvadDriverFeature')) "$what left the FxvadDriver feature marker"
}

# No devnode, package or record.
function Assert-NoDriverOnSystem([string]$what) {
    Assert (@(Get-FxvadDevnodes).Count -eq 0) "$what left a $hardwareId devnode: $(@(Get-FxvadDevnodes) -join ', ')"
    Assert (@(Get-FxvadPackages).Count -eq 0) "$what left an fxvad.inf package: $(@(Get-FxvadPackages) -join ', ')"
    Assert (-not (Test-Record)) "$what left HKLM\$recordKey"
}

function Assert-Uninstalled([string]$what) {
    foreach ($name in @('Edition', 'FxvadBundled', 'FxvadOutcome', 'FxvadOutcomeTime', 'FxvadDeclined', 'FxvadDriverFeature', 'ApoEffectFeature')) {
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

# ------------------------------------- the CI-only helper's legs: T-C0, T-C5 and T-C6 (rev 2 6.3)

# The base of T-C0, T-C5 and T-C6: the CI-only setup program with the task and a helper that does
# not start (/CIHELPERNOTSTART=1, as T-C4-nohelper): CrossFX and the package files in its folder,
# where the helper's place check and its package check want them, and nothing of the driver on
# the system.
function Install-LegBase([string]$name) {
    Assert ($CiServerSetup -and (Test-Path -LiteralPath $CiServerSetup -PathType Leaf)) "$name needs -CiServerSetup"
    Assert-CleanRunner $name
    $log = Join-Path $LogDir "$name-base-install.log"
    $code = Invoke-Setup $CiServerSetup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /MERGETASKS=`"fxvad`" /CIHELPERNOTSTART=1 /LOG=`"$log`""
    Assert ($code -eq 100) "$name's base install exited with $code, not 100 (its helper was not to start)"
    $null = Assert-SetupInstalled $name
    foreach ($relative in $packageFiles) {
        Assert (Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf) "$name's base install has no $relative"
    }
    Assert-NoDriverOnSystem $name
}

# The helper's CI-only build at the helper's path, the installed one kept outside the log folder
# (which may hold no program) and put back by Restore-InstalledHelper (rev 2 section 6.3: "the
# CI-only helper is put at the helper's path and taken away afterwards"). Its --version line has
# to be the CI-only build's.
$keptHelper = Join-Path $env:RUNNER_TEMP 'driver-legs-kept-helper\crossfx-driver-setup.exe'
function Use-CiHelper([string]$name) {
    Assert ($CiHelper -and (Test-Path -LiteralPath $CiHelper -PathType Leaf)) "$name needs -CiHelper"
    $installed = Join-Path $installDir 'crossfx-driver-setup.exe'
    New-Item -ItemType Directory -Path (Split-Path -Parent $keptHelper) -Force | Out-Null
    Copy-Item -LiteralPath $installed -Destination $keptHelper -Force
    Copy-Item -LiteralPath $CiHelper -Destination $installed -Force
    $out = Join-Path $LogDir "$name-ci-helper-version.txt"
    $code = Invoke-Helper '--version' $out
    $said = (Read-SharedText $out).Trim()
    Assert ($code -eq 0 -and $said.Contains($CiOnlyMarker)) "${name}: the helper at the helper's path says '$said', not the CI-only build's line"
    Write-Host "  ${name}: the CI-only helper at the helper's path: $said"
}
function Restore-InstalledHelper([string]$name) {
    Copy-Item -LiteralPath $keptHelper -Destination (Join-Path $installDir 'crossfx-driver-setup.exe') -Force
    Remove-Item -LiteralPath $keptHelper -Force
    Write-Host "  ${name}: the installed helper is back"
}

# The installed helper's exit code and its lines (Invoke-Helper's output file).
function Invoke-HelperLines([string]$helperArguments, [string]$output) {
    $code = Invoke-Helper $helperArguments $output
    $lines = @()
    if (Test-Path -LiteralPath $output -PathType Leaf) {
        $lines = @(Get-Content -LiteralPath $output)
    }
    return @{ Code = $code; Lines = $lines; Text = ($lines -join "`n") }
}

function Remove-LegBase([string]$name) {
    $uninstallLog = Join-Path $LogDir "$name-uninstall.log"
    Invoke-Uninstall $uninstallLog
    Assert-Uninstalled $name
    Write-PnpListing "$name-uninstalled"
}

# T-C0: the probe (rev 2 section 6.3). The CI-only helper, with --ci-probe (its acceptance off),
# stages the verified package and installs it on a new devnode; Windows Server refuses it at
# staging (E1), at the install (E4) or at the load (a problem code after E4), and the run is undone.
# Get-ProbeBranch reads the point from the helper's line: problem code 52 or 39 is branch A (the
# CI-only acceptance takes exactly that as E5's success), anything else branch none. The branch
# goes to $Branch for the legs of this call, to <LogDir>\T-C0-branch.txt and to the step's output
# 'branch' for the later steps.
if ($Leg -contains 'T-C0') {
    Write-Step 'T-C0: the probe: where Windows Server refuses the driver'
    $name = 'T-C0'
    Install-LegBase $name
    Use-CiHelper $name
    $probe = Invoke-HelperLines 'install --ci-probe' (Join-Path $LogDir "$name-probe.txt")
    Write-PnpListing "$name-probed"
    $result = Get-ProbeBranch $probe.Lines $probe.Code
    Write-Host "  the probe's exit code: $($probe.Code)"
    Write-Host "  the refusal point: $($result.Point)"
    Write-Host "  the branch: $($result.Branch)"
    if ($result.Committed) {
        # The driver bound without a refusal: what the run committed is removed again.
        $removed = Invoke-HelperLines 'remove' (Join-Path $LogDir "$name-remove.txt")
        Assert ($removed.Code -eq 0) "${name}: remove after the probe's install exited with $($removed.Code), not 0"
    }
    Assert-NoDriverOnSystem $name
    Restore-InstalledHelper $name
    Remove-LegBase $name
    [System.IO.File]::WriteAllLines((Join-Path $LogDir "$name-branch.txt"), [string[]]@(
            "branch=$($result.Branch)",
            "point=$($result.Point)",
            "refused=$($result.Refused)",
            "exit=$($probe.Code)"))
    if ($env:GITHUB_OUTPUT) {
        Add-Content -LiteralPath $env:GITHUB_OUTPUT -Value "branch=$($result.Branch)"
        Add-Content -LiteralPath $env:GITHUB_OUTPUT -Value "refused=$($result.Refused)"
    }
    $Branch = $result.Branch
    $RefusedAt = $result.Refused
    Write-Host "  ${name}: branch $Branch, refused at $RefusedAt"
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
        Assert ($null -ne $outcome -and [int]$outcome -eq 20) "$name's FxvadOutcome is '$outcome', not 20"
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
    $firstCiServerMsi = $CiServerMsi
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
        Assert ($outcome -eq 20) "$name's FxvadOutcome is '$outcome', not 20"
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
        # devnode, the package from the driver store and the record; the package files and the
        # licences stay with CrossFX (the main feature's since 1.2.1), so it can be installed
        # again with "Install driver".
        $modifyLog = Join-Path $LogDir "$name-modify-remove.log"
        $code = Install-Msi $CiServerMsi 'REMOVE=FxvadDriver' $modifyLog
        Assert ($code -eq 0 -or $code -eq 3010) "$name's Modify (REMOVE=FxvadDriver) exited with $code"
        $modifyText = Get-LogText $modifyLog
        Assert (Test-ActionRan $modifyText 'FxvadRemove') "$name's Modify did not run FxvadRemove"
        Assert (-not (Test-ActionRan $modifyText 'FxvadInstall')) "$name's Modify ran FxvadInstall"
        Assert-NoDriver "$name's Modify"
        foreach ($relative in $driverLicences + $packageFiles) {
            Assert (Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf) "$name's Modify removed $relative"
        }
        Assert ((Get-HklmValue $crossFxKey 'Edition') -eq 'msi') "$name's Modify removed the edition"
        # The removal records FxvadDeclined = 1. A same-version upgrade to the first package after
        # it must keep the feature absent (FxvadDeclinedState and the quoted Level condition), run
        # no FxvadInstall, keep the package files and the marker for the app and installers.
        Assert ((Get-HklmValue $crossFxKey 'FxvadDeclined') -eq 1) "$name's Modify did not record the declined marker"
        $declinedLog = Join-Path $LogDir "$name-upgrade-after-removal.log"
        $code = Install-Msi $firstCiServerMsi '' $declinedLog
        Assert ($code -eq 0 -or $code -eq 3010) "$name's upgrade after the removal exited with $code"
        $declinedText = Get-LogText $declinedLog
        Assert (-not (Test-ActionRan $declinedText 'FxvadInstall')) "$name's upgrade after the removal restored the driver"
        Assert-NoDriver "$name's upgrade after the removal"
        foreach ($relative in $packageFiles) {
            Assert (Test-Path -LiteralPath (Join-Path $installDir $relative) -PathType Leaf) "$name's upgrade after the removal lost $relative"
        }
        Assert ((Get-HklmValue $crossFxKey 'FxvadDeclined') -eq 1) "$name's upgrade after the removal lost the declined marker"
        $CiServerMsi = $firstCiServerMsi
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

# T-C5 (rev 2 section 6.3): install with a fault injected right after each of its crash points
# (the CI-only helper's --ci-fault-after, ci-faults: TerminateProcess, exit $CiFaultExit, no
# outcome, the write-ahead record left in the state Installing), then an ordinary install of the
# same CI-only helper: it finishes or undoes the interrupted run first (row 3) and then installs.
# Branch none: Windows Server refuses the driver, so that run fails (exit 20) and nothing of the
# driver is left. Branch A: it commits one device (never two), which remove takes away again.
# After the fault at stage, the one unused package rev 2 section 3.2.4 accepts ("CrossFX never
# deletes it, because it cannot prove it added it") is deleted on the runner with pnputil
# /delete-driver, never /force (Get-StageFaultLeftover); any other leftover fails the leg.
# In branch none, a fault fires only after a crash point before T-C0's refusal point ($RefusedAt,
# Test-FaultFires): the fault acts only after a call that succeeded, so with staging (E1) refused
# no fault fires, and with the install (E4) refused the fault after install does not. Such a run
# is a plain refusal: exit 20, no record, nothing of the driver left.
if ($Leg -contains 'T-C5') {
    Write-Step "T-C5: a fault after each crash point of install, then the next run (branch $Branch, refused at $RefusedAt)"
    $name = 'T-C5'
    Assert ($Branch -eq 'none' -or $RefusedAt -eq 'none') "T-C5: branch $Branch with a refusal at $RefusedAt (branch A follows only a refusal after E4)"
    Install-LegBase $name
    Use-CiHelper $name
    foreach ($point in $CiFaultPoints) {
        $step = "$name-$point"
        if (-not (Test-FaultFires $RefusedAt $point)) {
            $refusal = Invoke-HelperLines "install --ci-fault-after $point" (Join-Path $LogDir "$step-refused.txt")
            Assert ($refusal.Code -eq 20) "${step}: the run with the fault after the refusal point ($RefusedAt) exited with $($refusal.Code), not 20 (refused by Windows Server and undone)"
            Assert (-not $refusal.Text.Contains('CI fault injected')) "${step}: a fault fired at or after T-C0's refusal point ($RefusedAt)"
            Assert (-not (Test-Record)) "${step}: the refused run left the record"
            Write-PnpListing "$step-refused"
            Assert-NoDriverOnSystem $step
            Write-Host "  ${step}: refused at $RefusedAt before the fault could fire (exit 20), nothing of the driver left"
            continue
        }
        $fault = Invoke-HelperLines "install --ci-fault-after $point" (Join-Path $LogDir "$step-fault.txt")
        Assert ($fault.Code -eq $CiFaultExit) "${step}: the faulted run exited with $($fault.Code), not $CiFaultExit (the injected fault)"
        Assert ($fault.Text.Contains("CI fault injected after $point")) "${step}: the faulted run did not say where it ended"
        Assert (Test-Record) "${step}: the faulted run left no write-ahead record"
        Assert ((Get-HklmValue $recordKey 'State') -eq 'Installing') "${step}: the record is not in the state Installing"
        Write-PnpListing "$step-faulted"
        $next = Invoke-HelperLines 'install' (Join-Path $LogDir "$step-next.txt")
        Assert ($next.Text.Contains('row 3')) "${step}: the next run did not take up the interrupted one first (row 3)"
        if ($Branch -eq 'none') {
            Assert ($next.Code -eq 20) "${step}: the next run exited with $($next.Code), not 20 (refused by Windows Server and undone)"
            Assert (-not (Test-Record)) "${step}: the next run left the record"
        } else {
            Assert ($next.Code -eq 0) "${step}: the next run exited with $($next.Code), not 0"
            Assert ((Get-HklmValue $recordKey 'State') -eq 'Installed') "${step}: the next run committed no record"
            $instance = Get-HklmValue $recordKey 'DeviceInstanceId'
            $devnodes = @(Get-FxvadDevnodes)
            Assert ($devnodes.Count -eq 1 -and $devnodes[0] -eq $instance) "${step}: one device, the record's, never two: $($devnodes -join ', ')"
            $removed = Invoke-HelperLines 'remove' (Join-Path $LogDir "$step-remove.txt")
            Assert ($removed.Code -eq 0) "${step}: remove exited with $($removed.Code), not 0"
        }
        Write-PnpListing "$step-after"
        $leftover = Get-StageFaultLeftover $point @(Get-FxvadPackages) @(Get-FxvadDevnodes)
        if ($leftover) {
            Write-Host "  ${step}: the unused package $leftover rev 2 section 3.2.4 leaves (CrossFX never deletes it) is deleted on the runner"
            $deleted = @(& pnputil.exe /delete-driver $leftover 2>&1 | ForEach-Object { "$_" })
            [System.IO.File]::WriteAllLines((Join-Path $LogDir "$step-delete-driver.txt"), [string[]]$deleted)
            Assert ($LASTEXITCODE -eq 0) "${step}: pnputil /delete-driver $leftover exited with $LASTEXITCODE"
        }
        Assert-NoDriverOnSystem $step
        Write-Host "  ${step}: the fault ended the run, the next run exited with $($next.Code), nothing of the driver left"
    }
    Restore-InstalledHelper $name
    Remove-LegBase $name
    Write-Host "  ${name}: branch $Branch, every crash point recovered"
}

# T-C6 (rev 2 section 6.3): a foreign device. The CI-only tool examples\foreign-devnode.rs
# (-ForeignDevnodeTool, the cargo feature ci-foreign-devnode) creates a driverless devnode of the
# driver's hardware id, after its guards (a GitHub-hosted runner, FxSound neither registered nor
# running, no FXVAD or DFX devnode at all), and records its instance id. The installed helper then
# has to leave it alone: plan --summary exits 6 (another program's device, not working), install
# exits 6 and changes nothing (no device, no package, no record), remove exits 2 (nothing of
# CrossFX's) and leaves it. A second create, with the devnode there, is refused by the tool's own
# guard. Last the tool removes the one instance it recorded, and nothing else.
function Invoke-ForeignTool([string]$toolArguments, [string]$output) {
    $process = Start-Process -FilePath $ForeignDevnodeTool -ArgumentList $toolArguments -Wait -PassThru -NoNewWindow `
        -RedirectStandardOutput $output -RedirectStandardError "$output.err"
    return $process.ExitCode
}

if ($Leg -contains 'T-C6') {
    Write-Step 'T-C6: a foreign, driverless devnode of the driver''s hardware id'
    Assert ($ForeignDevnodeTool -and (Test-Path -LiteralPath $ForeignDevnodeTool -PathType Leaf)) 'T-C6 needs -ForeignDevnodeTool'
    $name = 'T-C6'
    Install-LegBase $name
    $recordFile = Join-Path $LogDir "$name-foreign-instance.txt"
    $code = Invoke-ForeignTool "create `"$recordFile`"" (Join-Path $LogDir "$name-create.txt")
    Assert ($code -eq 0) "${name}: the tool's create exited with $code"
    $instance = (Read-SharedText $recordFile).Trim()
    $devnodes = @(Get-FxvadDevnodes)
    Assert ($devnodes.Count -eq 1 -and $devnodes[0] -eq $instance) "${name}: the tool recorded '$instance', the devnodes are $($devnodes -join ', ')"
    Write-PnpListing "$name-foreign"
    $secondFile = Join-Path $LogDir "$name-second-instance.txt"
    $code = Invoke-ForeignTool "create `"$secondFile`"" (Join-Path $LogDir "$name-create-second.txt")
    Assert ($code -ne 0) "${name}: the tool created a second devnode beside the first"
    Assert (-not (Test-Path -LiteralPath $secondFile)) "${name}: the refused create wrote a record file"
    Assert ((@(Get-FxvadDevnodes) -join ',') -eq $instance) "${name}: the refused create changed the devnodes"
    $plan = Invoke-HelperLines 'plan --summary' (Join-Path $LogDir "$name-plan.txt")
    Assert ($plan.Code -eq 6) "${name}: plan --summary exited with $($plan.Code), not 6 (another program's device, not working)"
    $install = Invoke-HelperLines 'install' (Join-Path $LogDir "$name-install.txt")
    Assert ($install.Code -eq 6) "${name}: install exited with $($install.Code), not 6"
    Assert ((@(Get-FxvadDevnodes) -join ',') -eq $instance) "${name}: install changed the devnodes"
    Assert (@(Get-FxvadPackages).Count -eq 0) "${name}: install staged a package: $(@(Get-FxvadPackages) -join ', ')"
    Assert (-not (Test-Record)) "${name}: install wrote a record"
    $remove = Invoke-HelperLines 'remove' (Join-Path $LogDir "$name-remove.txt")
    Assert ($remove.Code -eq 2) "${name}: remove exited with $($remove.Code), not 2 (nothing of CrossFX's)"
    Assert ((@(Get-FxvadDevnodes) -join ',') -eq $instance) "${name}: remove did not leave the foreign devnode"
    Write-PnpListing "$name-after-helper"
    $code = Invoke-ForeignTool "remove `"$recordFile`"" (Join-Path $LogDir "$name-tool-remove.txt")
    Assert ($code -eq 0) "${name}: the tool's remove exited with $code"
    Assert (@(Get-FxvadDevnodes).Count -eq 0) "${name}: the tool left $(@(Get-FxvadDevnodes) -join ', ')"
    Assert (-not (Test-Path -LiteralPath $recordFile)) "${name}: the tool kept its record file"
    Remove-LegBase $name
    Write-Host "  ${name}: plan 6, install 6 with no change, remove 2 leaving it; the tool removed only $instance"
}

# --------------------------------------- T-C13: an upgrade and an uninstall while CrossFX runs

# Restart Manager's view of a file: who has it open, how RmGetList classes each (ApplicationType:
# 0 unknown, 1 main window, 2 other window, 3 service, 4 Explorer, 5 console, 1000 critical) and
# the reboot reasons. Read only: a session that registers the file and lists, never shuts down.
function Get-RmList([string]$file) {
    if (-not ('CrossFxLegs.Rm' -as [type])) {
        Add-Type -TypeDefinition @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;

namespace CrossFxLegs {
    public static class Rm {
        [StructLayout(LayoutKind.Sequential)]
        struct RM_UNIQUE_PROCESS {
            public int dwProcessId;
            public System.Runtime.InteropServices.ComTypes.FILETIME ProcessStartTime;
        }

        [StructLayout(LayoutKind.Sequential, CharSet = CharSet.Unicode)]
        struct RM_PROCESS_INFO {
            public RM_UNIQUE_PROCESS Process;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 256)] public string strAppName;
            [MarshalAs(UnmanagedType.ByValTStr, SizeConst = 64)] public string strServiceShortName;
            public int ApplicationType;
            public uint AppStatus;
            public uint TSSessionId;
            [MarshalAs(UnmanagedType.Bool)] public bool bRestartable;
        }

        [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)]
        static extern int RmStartSession(out uint session, int flags, StringBuilder key);

        [DllImport("rstrtmgr.dll")]
        static extern int RmEndSession(uint session);

        [DllImport("rstrtmgr.dll", CharSet = CharSet.Unicode)]
        static extern int RmRegisterResources(uint session, uint files, string[] fileNames,
            uint applications, IntPtr uniqueProcesses, uint services, string[] serviceNames);

        [DllImport("rstrtmgr.dll")]
        static extern int RmGetList(uint session, out uint needed, ref uint count,
            [In, Out] RM_PROCESS_INFO[] processes, out uint rebootReasons);

        public static string[] List(string file) {
            uint session;
            int rc = RmStartSession(out session, 0, new StringBuilder(64));
            if (rc != 0) { throw new InvalidOperationException("RmStartSession: " + rc); }
            try {
                rc = RmRegisterResources(session, 1, new string[] { file }, 0, IntPtr.Zero, 0, null);
                if (rc != 0) { throw new InvalidOperationException("RmRegisterResources: " + rc); }
                uint needed = 0, count = 0, reasons = 0;
                RM_PROCESS_INFO[] processes = new RM_PROCESS_INFO[0];
                for (int attempt = 0; attempt < 5; attempt++) {
                    count = (uint)processes.Length;
                    rc = RmGetList(session, out needed, ref count, processes.Length == 0 ? null : processes, out reasons);
                    if (rc != 234) { break; }
                    processes = new RM_PROCESS_INFO[needed];
                }
                if (rc != 0) { throw new InvalidOperationException("RmGetList: " + rc); }
                List<string> lines = new List<string>();
                lines.Add("reboot reasons " + reasons + ", " + count + " processes");
                for (int i = 0; i < count; i++) {
                    RM_PROCESS_INFO p = processes[i];
                    lines.Add(string.Format("pid {0}, ApplicationType {1}, AppStatus {2}, session {3}, restartable {4}, app '{5}'",
                        p.Process.dwProcessId, p.ApplicationType, p.AppStatus, p.TSSessionId, p.bRestartable, p.strAppName));
                }
                return lines.ToArray();
            } finally {
                RmEndSession(session);
            }
        }
    }
}
'@
    }
    return [CrossFxLegs.Rm]::List($file)
}

# The crossfx.exe processes running now: id, parent, command line.
function Get-CrossFxProcesses {
    return @(Get-CimInstance Win32_Process -Filter "Name = 'crossfx.exe'" | ForEach-Object {
            [pscustomobject]@{ Id = [int]$_.ProcessId; Parent = [int]$_.ParentProcessId; Line = [string]$_.CommandLine }
        })
}

# The installed crossfx.exe, hidden, and its guard; both ids.
function Start-InstalledCrossFx([string]$what) {
    $exe = Join-Path $installDir 'crossfx.exe'
    Assert (Test-Path -LiteralPath $exe -PathType Leaf) "${what}: no $exe"
    $main = Start-Process -FilePath $exe -ArgumentList '--hide' -PassThru
    $null = $main.Handle
    $deadline = (Get-Date).AddSeconds(30)
    $guard = @()
    while ((Get-Date) -lt $deadline) {
        $guard = @(Get-CrossFxProcesses | Where-Object { $_.Line -match "\s--guard\s+$($main.Id)(\s|$)" })
        if ($guard.Count -gt 0 -or $main.HasExited) { break }
        Start-Sleep -Milliseconds 500
    }
    Assert (-not $main.HasExited) "${what}: crossfx.exe --hide ended at once ($($main.ExitCode))"
    Assert ($guard.Count -eq 1) "${what}: crossfx.exe ($($main.Id)) started $($guard.Count) guards, not 1"
    Write-Host "  ${what}: crossfx.exe $($main.Id) runs, its guard $($guard[0].Id)"
    return @($main.Id, $guard[0].Id)
}

# Restart Manager's list for the installed crossfx.exe, into the log folder and the job's output.
function Write-RmList([string]$what) {
    $lines = Get-RmList (Join-Path $installDir 'crossfx.exe')
    [System.IO.File]::WriteAllLines((Join-Path $LogDir "$what-rmgetlist.txt"), [string[]]$lines)
    foreach ($line in $lines) {
        Write-Host "    RmGetList ($what): $line"
    }
    return $lines
}

# The two processes ended within a minute, and in the 15 s after nothing started again with
# --after-crash (the guard leaves at WM_CLOSE and the end-session messages: no restart, D30's
# exception 4). Returns the crossfx.exe processes left (a Restart Manager restart, logged).
function Assert-EndedWithoutRestart([int[]]$ids, [string]$what) {
    $deadline = (Get-Date).AddSeconds(60)
    while ((Get-Date) -lt $deadline -and @($ids | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue }).Count -gt 0) {
        Start-Sleep -Milliseconds 500
    }
    $alive = @($ids | Where-Object { Get-Process -Id $_ -ErrorAction SilentlyContinue })
    Assert ($alive.Count -eq 0) "${what}: crossfx.exe or its guard still runs ($($alive -join ', ')): it was not closed"
    Start-Sleep -Seconds 15
    $left = @(Get-CrossFxProcesses)
    $restarts = @($left | Where-Object { $_.Line -match '\s--after-crash(\s|$)' })
    Assert ($restarts.Count -eq 0) "${what}: the guard started CrossFX again after it was closed: $(@($restarts | ForEach-Object { $_.Line }) -join '; ')"
    foreach ($p in $left) {
        Write-Host "    ${what}: crossfx.exe $($p.Id) runs afterwards: $($p.Line)"
    }
    return $left
}

function Stop-CrossFxProcesses {
    foreach ($p in @(Get-CrossFxProcesses)) {
        Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
    }
}

if ($Leg -contains 'T-C13') {
    Write-Step 'T-C13: an upgrade and an uninstall while crossfx.exe and its guard run'
    Assert ($PublishedSetup -and (Test-Path -LiteralPath $PublishedSetup -PathType Leaf)) 'T-C13 needs -PublishedSetup'
    Assert ($PublishedMsi -and (Test-Path -LiteralPath $PublishedMsi -PathType Leaf)) 'T-C13 needs -PublishedMsi'
    Assert (@(Get-CrossFxProcesses).Count -eq 0) 'T-C13 needs a runner where no crossfx.exe runs'
    try {
        # The setup program: installed, then run again over itself while CrossFX runs (Setup's
        # CloseApplications, RestartApplications=no), then uninstalled while CrossFX runs
        # (the uninstaller's CloseRunningProgram).
        $name = 'T-C13-setup'
        Assert-CleanRunner $name
        $code = Invoke-Setup $PublishedSetup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$(Join-Path $LogDir "$name-install.log")`""
        Assert ($code -eq 0) "${name}: the install exited with $code"
        [void](Assert-SetupInstalled $name)
        $ids = Start-InstalledCrossFx $name
        [void](Write-RmList "$name-before-upgrade")
        $log = Join-Path $LogDir "$name-upgrade.log"
        $code = Invoke-Setup $PublishedSetup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$log`""
        $text = Get-LogText $log
        foreach ($line in @($text -split "`r?`n" | Where-Object { $_ -match 'applications|restart' })) {
            Write-Host "    upgrade log: $line"
        }
        Assert ($code -eq 0) "${name}: the upgrade over a running CrossFX exited with $code"
        Assert ($text.Contains('Need to restart Windows? No')) "${name}: the upgrade over a running CrossFX asks for a restart (its log has no 'Need to restart Windows? No')"
        [void](Assert-SetupInstalled $name)
        $left = @(Assert-EndedWithoutRestart $ids "$name upgrade")
        Assert ($left.Count -eq 0) "${name}: the setup program started CrossFX again (RestartApplications=no)"
        $ids = Start-InstalledCrossFx $name
        [void](Write-RmList "$name-before-uninstall")
        Invoke-Uninstall (Join-Path $LogDir "$name-uninstall.log")
        $left = @(Assert-EndedWithoutRestart $ids "$name uninstall")
        Assert ($left.Count -eq 0) "${name}: crossfx.exe runs after the uninstall"
        Assert-Uninstalled $name
        Write-Host "  ${name}: upgraded and uninstalled while CrossFX ran: closed, no restart asked, nothing left"

        # The .msi: installed, then every file rewritten while CrossFX runs (REINSTALL=ALL
        # REINSTALLMODE=amus, standing in for an upgrade: the published .msi has no second
        # version here; T-C4m's same-version upgrade runs without CrossFX), then uninstalled while
        # CrossFX runs. Windows Installer closes it through Restart Manager; 3010 would be the
        # restart request this leg refuses.
        $name = 'T-C13-msi'
        Assert-CleanRunner $name
        $code = Install-Msi $PublishedMsi '' (Join-Path $LogDir "$name-install.log")
        Assert ($code -eq 0) "${name}: the install exited with $code"
        [void](Assert-SetupInstalled $name 'msi')
        $ids = Start-InstalledCrossFx $name
        [void](Write-RmList "$name-before-repair")
        $code = Invoke-Msi "/i `"$PublishedMsi`" /qn /norestart REINSTALL=ALL REINSTALLMODE=amus /l*v `"$(Join-Path $LogDir "$name-repair.log")`""
        Assert ($code -eq 0) "${name}: rewriting every file over a running CrossFX exited with $code (3010: a restart asked)"
        [void](Assert-SetupInstalled $name 'msi')
        [void](Assert-EndedWithoutRestart $ids "$name repair")
        Stop-CrossFxProcesses
        $ids = Start-InstalledCrossFx $name
        [void](Write-RmList "$name-before-uninstall")
        $code = Invoke-Msi "/x `"$PublishedMsi`" /qn /norestart /l*v `"$(Join-Path $LogDir "$name-uninstall.log")`""
        Assert ($code -eq 0) "${name}: the uninstall of a running CrossFX exited with $code (3010: a restart asked)"
        $left = @(Assert-EndedWithoutRestart $ids "$name uninstall")
        Assert ($left.Count -eq 0) "${name}: crossfx.exe runs after the uninstall"
        Assert (@(Get-UninstallEntries).Count -eq 0) "${name}: the uninstall left its Apps and Features entry behind"
        Assert (-not (Test-Path -LiteralPath $installDir)) "${name}: the uninstall left $installDir behind (a file in use, for the next restart)"
        Assert-Uninstalled $name
        Write-Host "  ${name}: rewritten and uninstalled while CrossFX ran: closed, no restart asked, nothing left"
    } finally {
        Stop-CrossFxProcesses
    }
}

# ------------------------------------------- T-C14: no DLL beside the helper is ever loaded

if ($Leg -contains 'T-C14') {
    Write-Step 'T-C14: the published helper beside decoy DLLs: plan loads none of them'
    Assert ($PublishedMsi -and (Test-Path -LiteralPath $PublishedMsi -PathType Leaf)) 'T-C14 needs -PublishedMsi'
    Assert ($DecoyDll -and (Test-Path -LiteralPath $DecoyDll -PathType Leaf)) 'T-C14 needs -DecoyDll'
    $name = 'T-C14'
    . (Join-Path $PSScriptRoot 'payload-checks.ps1')
    $decoyNames = @('newdev.dll', 'cfgmgr32.dll', 'msi.dll', 'bcryptprimitives.dll')
    # A decoy that imported one of these names would fail to load as that DLL before its DllMain
    # ran, and leave no mark for the wrong reason.
    $imports = @(@(Get-ImportedDlls $DecoyDll) + @(Get-DelayLoadedDlls $DecoyDll) | ForEach-Object { $_.ToLowerInvariant() })
    Write-Host "  the decoy imports: $($imports -join ', ')"
    foreach ($decoy in $decoyNames) {
        Assert ($imports -notcontains $decoy) "${name}: the decoy itself imports $decoy"
    }

    # The published helper, as the .msi carries it: its administrative image (no install).
    $work = Join-Path $env:RUNNER_TEMP 't-c14'
    if (Test-Path -LiteralPath $work) { Remove-Item -LiteralPath $work -Recurse -Force }
    $image = Join-Path $work 'image'
    $code = Invoke-Msi "/a `"$PublishedMsi`" /qn TARGETDIR=`"$image`" /l*v `"$(Join-Path $LogDir "$name-admin-image.log")`""
    Assert ($code -eq 0) "${name}: msiexec /a exited with $code"
    $helpers = @(Get-ChildItem -LiteralPath $image -Recurse -File -Filter 'crossfx-driver-setup.exe')
    Assert ($helpers.Count -eq 1) "${name}: the administrative image holds $($helpers.Count) helpers"

    # The positive control: a decoy loaded on purpose leaves its mark.
    $controlDir = Join-Path $work 'control'
    [void](New-Item -ItemType Directory -Path $controlDir -Force)
    $control = Join-Path $controlDir 'control-decoy.dll'
    Copy-Item -LiteralPath $DecoyDll -Destination $control
    if (-not ('CrossFxLegs.Loader' -as [type])) {
        Add-Type -Namespace CrossFxLegs -Name Loader -MemberDefinition '[DllImport("kernel32.dll", CharSet = CharSet.Unicode, SetLastError = true)] public static extern IntPtr LoadLibraryW(string name);'
    }
    $module = [CrossFxLegs.Loader]::LoadLibraryW($control)
    Assert ($module -ne [IntPtr]::Zero) "${name}: the control decoy did not load ($([System.Runtime.InteropServices.Marshal]::GetLastWin32Error()))"
    Assert (Test-Path -LiteralPath "$control.loaded" -PathType Leaf) "${name}: the control decoy loaded and left no mark: the leg could not see a decoy load"

    # The helper alone, then beside the four decoys, working directory the same folder (the
    # current directory is a place a careless search would look too): the same exit codes, and no
    # mark.
    $results = @{}
    foreach ($form in @('alone', 'decoys')) {
        $dir = Join-Path $work $form
        [void](New-Item -ItemType Directory -Path $dir -Force)
        $copy = Join-Path $dir 'crossfx-driver-setup.exe'
        Copy-Item -LiteralPath $helpers[0].FullName -Destination $copy
        if ($form -eq 'decoys') {
            foreach ($decoy in $decoyNames) {
                Copy-Item -LiteralPath $DecoyDll -Destination (Join-Path $dir $decoy)
            }
        }
        foreach ($arguments in @('plan --summary', 'plan --json')) {
            $out = Join-Path $LogDir ("$name-$form-" + ($arguments -replace '[^a-z]+', '-') + '.txt')
            $process = Start-Process -FilePath $copy -ArgumentList $arguments -WorkingDirectory $dir -Wait -PassThru -NoNewWindow -RedirectStandardOutput $out -RedirectStandardError "$out.err"
            $results["$form $arguments"] = $process.ExitCode
            Write-Host ("  {0,-7} {1,-15} exit code {2}" -f $form, $arguments, $process.ExitCode)
            Assert ($process.ExitCode -ge 0 -and $process.ExitCode -lt 256) ("${name}: {0} {1} ended with 0x{2:X8} (a DLL it could not load?)" -f $form, $arguments, $process.ExitCode)
        }
        if ($form -eq 'decoys') {
            $marks = @(Get-ChildItem -LiteralPath $dir -Filter '*.loaded' -File)
            Assert ($marks.Count -eq 0) "${name}: the helper loaded decoys from its folder: $(@($marks | ForEach-Object { $_.Name }) -join ', ')"
        }
    }
    foreach ($arguments in @('plan --summary', 'plan --json')) {
        Assert ($results["alone $arguments"] -eq $results["decoys $arguments"]) "${name}: $arguments exits $($results["alone $arguments"]) alone and $($results["decoys $arguments"]) beside the decoys"
    }
    Write-Host "  ${name}: no decoy loaded (newdev, cfgmgr32, msi, bcryptprimitives); plan's exit codes unchanged"
}

# ------------------------------------------------------------------ T-C15: the guard's restart

if ($Leg -contains 'T-C15') {
    Write-Step 'T-C15: the crash guard restarts a crashed CrossFX once, and only as section 4.8 says'
    Assert ($CrashTestExe -and (Test-Path -LiteralPath $CrashTestExe -PathType Leaf)) 'T-C15 needs -CrashTestExe'
    $name = 'T-C15'
    $exe = (Resolve-Path -LiteralPath $CrashTestExe).Path
    $localDir = Join-Path $env:LOCALAPPDATA $product
    $mark = Join-Path $localDir 'guard-restart.toml'
    $guardLog = Join-Path $localDir 'guard.log'
    # 0xC0000409 (STATUS_STACK_BUFFER_OVERRUN: Rust's abort through __fastfail) as Windows
    # PowerShell reads an exit code, a signed Int32.
    $panicCode = -1073740791
    Assert (@(Get-CimInstance Win32_Process -Filter "Name = 'crossfx.exe'").Count -eq 0) "$name needs a runner where no crossfx.exe runs"
    Assert (-not (Test-Path -LiteralPath $mark)) "$name needs a runner without $mark"

    # Every crossfx.exe seen while the leg runs, by process id: its command line, its parent, its
    # image and when it started. Polled twice a second; the processes that matter live far longer.
    $seen = @{}
    function Update-Seen {
        foreach ($p in @(Get-CimInstance Win32_Process -Filter "Name = 'crossfx.exe'")) {
            if (-not $seen.ContainsKey([int]$p.ProcessId)) {
                $seen[[int]$p.ProcessId] = [pscustomobject]@{
                    Id = [int]$p.ProcessId; Parent = [int]$p.ParentProcessId; Line = [string]$p.CommandLine
                    Image = [string]$p.ExecutablePath; Started = $p.CreationDate
                }
                Write-Host ("    seen {0,6} (parent {1,6}) {2}" -f $p.ProcessId, $p.ParentProcessId, $p.CommandLine)
            } elseif (-not $seen[[int]$p.ProcessId].Line -and $p.CommandLine) {
                # Seen before its command line could be read.
                $seen[[int]$p.ProcessId].Line = [string]$p.CommandLine
                $seen[[int]$p.ProcessId].Image = [string]$p.ExecutablePath
                Write-Host ("    seen {0,6} is {1}" -f $p.ProcessId, $p.CommandLine)
            }
        }
    }
    function Test-Alive([int]$id) {
        return $null -ne (Get-Process -Id $id -ErrorAction SilentlyContinue)
    }
    function Wait-For([scriptblock]$condition, [int]$seconds, [string]$what) {
        $deadline = (Get-Date).AddSeconds($seconds)
        while ((Get-Date) -lt $deadline) {
            Update-Seen
            $value = & $condition
            if ($value) { return $value }
            Start-Sleep -Milliseconds 500
        }
        Update-Seen
        $value = & $condition
        Assert ([bool]$value) "${name}: $what (waited $seconds s)"
        return $value
    }
    # Keeps polling for $seconds whatever happens: the quiet stretches in which nothing may start.
    function Watch-For([int]$seconds) {
        $deadline = (Get-Date).AddSeconds($seconds)
        while ((Get-Date) -lt $deadline) {
            Update-Seen
            Start-Sleep -Milliseconds 500
        }
    }
    function Get-GuardOf([int]$parent) {
        return @($seen.Values | Where-Object { $_.Line -match "\s--guard\s+$parent(\s|$)" }) | Select-Object -First 1
    }
    function Get-AfterCrashStarts {
        return @($seen.Values | Where-Object { $_.Line -match '\s--after-crash(\s|$)' })
    }
    # When the instance that started at $started panicked: the panic hook writes last-panic.txt
    # just before the process dies, and the test build panics after 61 s.
    function Get-CrashTime([datetime]$started) {
        $file = Join-Path $localDir 'last-panic.txt'
        $crash = $started.AddSeconds(60)
        if (Test-Path -LiteralPath $file) {
            $written = (Get-Item -LiteralPath $file).LastWriteTime
            if ($written -gt $crash) { $crash = $written }
        }
        return $crash
    }
    function Get-GuardLogText {
        if (Test-Path -LiteralPath $guardLog) { return (Read-SharedText $guardLog) }
        return ''
    }

    try {
        # 1. The main instance, hidden, with its guard.
        $first = Start-Process -FilePath $exe -ArgumentList '--hide' -PassThru
        $null = $first.Handle
        $firstStart = Get-Date
        $firstGuard = Wait-For { Get-GuardOf $first.Id } 30 "the first instance ($($first.Id)) started no guard"
        Write-Host "  the first instance $($first.Id), its guard $($firstGuard.Id)"

        # 2. Its panic after 61 s: the exit code an exception, the run at least a minute.
        [void](Wait-For { $first.HasExited } 120 'the first instance did not end within 120 s of its start')
        $ran = ((Get-Date) - $firstStart).TotalSeconds
        $crashes = @{ $first.Id = Get-CrashTime $seen[$first.Id].Started }
        Assert ($first.ExitCode -eq $panicCode) ("${name}: the first instance ended with 0x{0:X8}, not 0xC0000409" -f $first.ExitCode)
        Assert ($ran -ge 60) "${name}: the first instance ended after $([int]$ran) s, before the minute the restart needs"
        Write-Host "  the first instance panicked after about $([int]$ran) s (0xC0000409)"

        # 3. Exactly one restart: --hide --after-crash, the same image, started by that guard,
        #    which then ends; the mark written before it.
        $restart = Wait-For { @(Get-AfterCrashStarts) | Select-Object -First 1 } 30 'the guard started no crossfx.exe --after-crash'
        Assert ($restart.Line -match '\s--hide\s+--after-crash(\s|$)') "${name}: the restart's command line is '$($restart.Line)'"
        Assert ($restart.Image -ieq $exe) "${name}: the restart is $($restart.Image), not $exe"
        Assert ($restart.Parent -eq $firstGuard.Id) "${name}: the restart's parent is $($restart.Parent), not the first guard $($firstGuard.Id): the guard did not outlive the panic"
        [void](Wait-For { -not (Test-Alive $firstGuard.Id) } 30 "the first guard $($firstGuard.Id) did not end after the restart")
        Assert (Test-Path -LiteralPath $mark -PathType Leaf) "${name}: no $mark after the restart"
        Assert ((Get-Item -LiteralPath $mark).LastWriteTime -le $restart.Started.AddSeconds(1)) "${name}: $mark was written after the restart started"
        $text = Get-GuardLogText
        Assert ($text -match 'guard: the parent ended with 0xc0000409 after \d+ s; disengage_apo (?:true|false), repair \w+, restart true') "${name}: the guard's log does not give the restart's decision"
        Assert ($text.Contains('guard: CrossFX started again after an unexpected stop')) "${name}: the guard's log does not say it started CrossFX again"
        $restarted = Get-Process -Id $restart.Id
        $null = $restarted.Handle
        $restartGuard = Wait-For { Get-GuardOf $restart.Id } 30 "the restarted instance ($($restart.Id)) started no guard"
        Write-Host "  restarted once: $($restart.Id) by the guard $($firstGuard.Id), which ended; the new guard $($restartGuard.Id)"

        # 4. A --watch call of the test build, kept open past 61 s, beside the restarted instance.
        #    --watch alone: with --status on the same line crossfx answers --status once and ends
        #    (cli.rs: a question answered once wins over a stream; CI run 47729926541).
        $watch = Start-Process -FilePath $exe -ArgumentList '--watch' -PassThru `
            -RedirectStandardOutput (Join-Path $LogDir "$name-watch.out") -RedirectStandardError (Join-Path $LogDir "$name-watch.err")
        $null = $watch.Handle
        $watchStart = Get-Date

        # 5. The restarted instance and its guard still run 61 s after its start; so does --watch.
        $restartedAt = $restart.Started
        while (((Get-Date) - $restartedAt).TotalSeconds -lt 66 -or ((Get-Date) - $watchStart).TotalSeconds -lt 66) {
            Update-Seen
            Assert (-not $restarted.HasExited) ("${name}: the restarted instance ended (0x{0:X8}): the feature armed it under --after-crash" -f $restarted.ExitCode)
            Assert (Test-Alive $restartGuard.Id) "${name}: the restarted instance's guard $($restartGuard.Id) ended"
            Assert (-not $watch.HasExited) ("${name}: the --watch call ended (0x{0:X8}): a CLI call armed the timer" -f $watch.ExitCode)
            Start-Sleep -Milliseconds 500
        }
        Stop-Process -Id $watch.Id -Force
        Write-Host '  past 61 s: the restarted instance, its guard and a --watch call all still run'

        # 6. W7's rows: N11's line in the restarted instance's log and last-panic.txt.
        if ($N11Line) {
            Assert ($N11Log -and (Test-Path -LiteralPath $N11Log -PathType Leaf)) "${name}: no log $N11Log for N11's line"
            Assert ((Read-SharedText $N11Log).Contains($N11Line)) "${name}: the restarted instance did not log N11 ('$N11Line')"
            $lastPanic = Join-Path $localDir 'last-panic.txt'
            Assert (Test-Path -LiteralPath $lastPanic -PathType Leaf) "${name}: no $lastPanic"
            Assert ((Read-SharedText $lastPanic).Contains('crash-test build: deliberate panic')) "${name}: $lastPanic does not hold the crash-test panic's message"
            Write-Host '  N11 logged; last-panic.txt holds the panic'
        } else {
            $note = "${name}: N11's line and last-panic.txt are not asserted yet: both come with W7 (the panic hook and the notice)"
            Write-Warning $note
            Write-Host "::warning title=T-C15::$note"
        }

        # 7. taskkill /F (exit 1, the user's choice): no restart.
        $starts = @(Get-AfterCrashStarts).Count
        & taskkill.exe /F /PID $restart.Id | Out-Host
        [void](Wait-For { $restarted.HasExited } 30 'the restarted instance did not end on taskkill /F')
        Assert ($restarted.ExitCode -eq 1) "${name}: taskkill /F ended the restarted instance with $($restarted.ExitCode), not 1"
        [void](Wait-For { -not (Test-Alive $restartGuard.Id) } 30 "the restarted instance's guard did not end after taskkill /F")
        Watch-For 15
        Assert (@(Get-AfterCrashStarts).Count -eq $starts) "${name}: a crossfx.exe was started again after taskkill /F"
        Assert ((Get-GuardLogText) -match 'guard: the parent ended with 0x00000001 after \d+ s; disengage_apo (?:true|false), repair \w+, restart false') "${name}: the guard's log does not give taskkill's decision"
        Write-Host '  taskkill /F: no restart'

        # 8. Another start without --after-crash, its panic within 10 minutes of the restart: none.
        $second = Start-Process -FilePath $exe -ArgumentList '--hide' -PassThru
        $null = $second.Handle
        $secondGuard = Wait-For { Get-GuardOf $second.Id } 30 "the second instance ($($second.Id)) started no guard"
        [void](Wait-For { $second.HasExited } 120 'the second instance did not end within 120 s of its start')
        $crashes[$second.Id] = Get-CrashTime $seen[$second.Id].Started
        Assert ($second.ExitCode -eq $panicCode) ("${name}: the second instance ended with 0x{0:X8}, not 0xC0000409" -f $second.ExitCode)
        [void](Wait-For { -not (Test-Alive $secondGuard.Id) } 30 "the second instance's guard did not end")
        Watch-For 20
        Assert (@(Get-AfterCrashStarts).Count -eq $starts) "${name}: a crossfx.exe was started again within 10 minutes of the restart"
        $decisions = [regex]::Matches((Get-GuardLogText), 'guard: the parent ended with 0xc0000409 after \d+ s; disengage_apo (?:true|false), repair \w+, restart (true|false)')
        Assert ($decisions.Count -eq 2) "${name}: the guard's log gives $($decisions.Count) decisions on a panic, not 2"
        Assert ($decisions[1].Groups[1].Value -eq 'false') "${name}: the second panic was to be restarted"
        # 9. Every crossfx.exe the leg saw is one it accounts for, and none of them runs on. Besides
        #    the instances, their guards and the --watch call, a crash shows one more process:
        #    when a process dies of a fail-fast exception (0xC0000409), Windows Error Reporting
        #    takes its dump from a reflection, a clone the dying process makes of itself
        #    (RtlCreateProcessReflection), so its parent is the crashed instance and its image and
        #    command line are that instance's, or cannot be read (CI run 47807768690: 3108, parent
        #    7280, no command line); Test-CrashReflection (payload-checks.ps1) knows it. The clone runs none of CrossFX's code and ends with
        #    the dump, whenever Windows Error Reporting is done with it (CI run 47718871379: 7000,
        #    parent 7852, "--hide", seen as 7852 panicked). Anything else - a second --hide
        #    instance a CrossFX started itself, a second restart - fails the leg, and so does any
        #    of the leg's own processes still running.
        $known = @($first.Id, $firstGuard.Id, $restart.Id, $restartGuard.Id, $watch.Id, $second.Id, $secondGuard.Id)
        function Test-Reflection($p) {
            if ($null -eq $p -or -not $crashes.ContainsKey($p.Parent)) { return $false }
            return (Test-CrashReflection $p $seen[$p.Parent] $crashes[$p.Parent])
        }
        $deadline = (Get-Date).AddSeconds(30)
        do {
            Update-Seen
            $running = @(Get-CimInstance Win32_Process -Filter "Name = 'crossfx.exe'" | Where-Object { -not (Test-Reflection $seen[[int]$_.ProcessId]) })
            if ($running.Count -eq 0) { break }
            Start-Sleep -Milliseconds 500
        } while ((Get-Date) -lt $deadline)
        Assert ($running.Count -eq 0) "${name}: crossfx.exe still runs 30 s on: $(@($running | ForEach-Object { "$($_.ProcessId) (parent $($_.ParentProcessId)) $($_.CommandLine)" }) -join '; ')"
        foreach ($p in @($seen.Values | Where-Object { $known -notcontains $_.Id } | Sort-Object Id)) {
            Assert (Test-Reflection $p) "${name}: crossfx.exe $($p.Id) (parent $($p.Parent), started $($p.Started.ToString('HH:mm:ss'))) is none of the leg's processes and no crash's reflection: $($p.Line)"
            Write-Host "  $($p.Id): Windows Error Reporting's reflection of the crashed instance $($p.Parent), for its dump$(if (Test-Alive $p.Id) { ' (still there; ended below)' })"
        }
        Write-Host '  a second panic within 10 minutes of the restart: no restart (two panics in all)'
    } finally {
        $left = @(Get-CimInstance Win32_Process -Filter "Name = 'crossfx.exe'")
        foreach ($p in $left) {
            Stop-Process -Id $p.ProcessId -Force -ErrorAction SilentlyContinue
        }
        foreach ($p in $left) {
            Wait-Process -Id $p.ProcessId -Timeout 10 -ErrorAction SilentlyContinue
        }
        # Copied through a shared read: a guard still ending may hold guard.log, and a failure
        # here must not hide the leg's own.
        foreach ($file in @($guardLog, $mark)) {
            if (Test-Path -LiteralPath $file) {
                try {
                    [System.IO.File]::WriteAllBytes((Join-Path $LogDir "$name-$(Split-Path -Leaf $file)"), (Read-SharedBytes $file))
                } catch {
                    Write-Warning "${name}: $file not copied into the logs: $($_.Exception.Message)"
                }
            }
        }
    }
    Write-Host "  ${name}: the guard's restart holds"
}

Write-Host ''
Write-Host "The driver legs $($Leg -join ', ') check out."
