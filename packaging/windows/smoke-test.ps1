<#
.SYNOPSIS
    Checks the packages build-windows.ps1 made. With -InstallOnThisMachine it also installs and
    uninstalls them, which is for a machine that is thrown away afterwards, such as a CI runner.

.DESCRIPTION
    The Windows half of what every Linux leg of .github/workflows/packages.yml does after its
    build: install the package, smoke-test it, and here uninstall it again, because a Windows
    uninstaller has as much to get right as the installer.

    Always, the .zip: unpacked into a temporary folder, it has to hold exactly the tree the
    installers install, and its crossfx.exe has to answer `--version` with the tree's version.

    With -InstallOnThisMachine, first both installers asked for a folder other than
    Program Files\CrossFX, which each has to refuse; then the .msi and then the setup
    program, each in turn:

      * installed silently, per machine;
      * the setup program only: its edition values under HKLM\SOFTWARE\CrossFX, written at
        install and gone after the uninstall, and no driver package without /MERGETASKS="fxvad";
      * neither installer makes a desktop shortcut or an automatic start that was not asked for;
      * the installed tree checked as the .zip's is (the setup program adds its uninstaller and
        the driver helper, and with the driver its licences), and
        the Start menu shortcut and the entry in the list of installed apps with it;
      * the other installer run over it, which has to refuse;
      * the setup program only: run again over itself, as an upgrade is, with files an earlier
        version might have shipped and this one does not planted in its folder, which the
        upgrade has to leave out of the tree, and files beside them that are none of the
        package's, which it has to keep;
      * the setup program only: run again with /MERGETASKS="desktopicon,autostart", which has to
        make the desktop shortcut and the "CrossFX" Run value the program's own switch writes; then
        without it, which has to leave both alone, and once more after the Run value is deleted,
        which must not bring it back;
      * the setup program only: run again while a preset is held open, so that the upgrade fails
        part-way and is rolled back, which has to leave the installed tree as it was;
      * the setup program only: CrossFX started (--hide) to be running when it is
        uninstalled, as it usually is, which the uninstaller has to close;
      * what CrossFX writes for itself set as it would: the HKCU Run value "Launch on system
        startup" writes, "CrossFX", and the registration and icon of its notifications, each
        with a neighbour of this script's own beside it, a Run value and a registration that
        no program uses and whose names begin like CrossFX's, so that the uninstall is seen to
        remove its own and only those;
      * uninstalled silently, after which the folder, the shortcuts, the entry, the "CrossFX"
        value, the notifications' registration and their icon have to be gone, the neighbours
        still there as they were written, and neither CrossFX nor its crash guard running.

    It writes and deletes no value, key or folder but CrossFX's own and the neighbours, which it
    writes itself and deletes again, and it reads Run values one at a time, by name, never the
    whole list.

    Nothing here shows CrossFX's window: the setup program runs /VERYSILENT, which skips its
    "Launch" box, the .msi /qn, which shows no last page at all, and the copy started to be
    uninstalled under starts in the notification area.

.PARAMETER InstallOnThisMachine
    Install and uninstall both installers, for real, under Program Files. Only on a machine that
    is thrown away afterwards: the script refuses this mode (exit 1) unless it runs in GitHub
    Actions (GITHUB_ACTIONS is 'true'), on the runner the windows job of
    .github/workflows/packages.yml discards after the job. On a machine that is kept it would
    install into and uninstall from Program Files, the Start menu, the desktop and the list of
    installed apps, write and delete values under HKCU, and start and stop CrossFX.

.PARAMETER Version
    The version in the packages' file names, as build-windows.ps1's -Version; the tree's when
    omitted.

.PARAMETER Edition
    Which packages dist\ holds, as build-windows.ps1's -Edition made them (driver design rev 3,
    section 3.9): lite (the .zip only; the windows-lite job), installers (the setup program and the
    .msi only; the windows-installers job) or all (the three, the default). The .zip is checked for
    lite and all, the installers for installers and all.

.NOTES
    Every crossfx.exe this looks at, unpacked or installed, also answers `--self-test --json`
    (driver design rev 3, section 4.10): every check ok or skip, except that on a machine without
    sound (a CI runner: no audio service running, or no playback device at all) the three checks
    that need it, windows_audio, virtual_device and audio_mode (no sound mode can run), may fail
    for exactly that reason, which is shown as a warning. Any other failure, an unreadable report or
    a hang fails the smoke test.
#>
[CmdletBinding()]
param(
    [switch]$InstallOnThisMachine,
    [string]$Version,
    [ValidateSet('all', 'lite', 'installers')]
    [string]$Edition = 'all'
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

# Installing is for a runner that is thrown away after the job, and for nothing else.
if ($InstallOnThisMachine -and $env:GITHUB_ACTIONS -ne 'true') {
    [Console]::Error.WriteLine('this mode installs and uninstalls CrossFX; it runs only on a throw-away GitHub Actions runner')
    exit 1
}

$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
$product = 'CrossFX'
$publisher = 'CrossFX contributors'
$runKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Run'
# Where CrossFX registers the AppUserModelID its notifications are shown under, and the folder of
# their icon (crates/crossfx-app/src/win/toast.rs).
$appIdKey = 'HKCU:\Software\Classes\AppUserModelId'
$appUserModelId = 'io.github.blackixxce12.CrossFX'
$notificationDir = Join-Path $env:LOCALAPPDATA $product
# The neighbours: a Run value and an AppUserModelID registration of this script's own, which no
# program uses, written beside CrossFX's and left as they are by every uninstall.
$neighbourValue = 'CrossFX smoke neighbour'
$neighbourAppId = 'io.github.blackixxce12.CrossFX.SmokeNeighbour'
$neighbourData = 'left alone by the uninstall'

function Write-Step([string]$text) {
    Write-Host ''
    Write-Host "==> $text"
}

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

$treeVersion = Get-TreeVersion (Join-Path $root 'Cargo.toml')
if (-not $Version) {
    $Version = $treeVersion
}
$base = "crossfx-$Version-windows-x64"
$dist = Join-Path $root 'dist'
$zip = Join-Path $dist "$base.zip"
$msi = Join-Path $dist "$base.msi"
$setup = Join-Path $dist "$base-setup.exe"

# What every installed or unpacked tree holds, as relative path => the file in the checkout it
# has to equal, or $null where only its presence is checked (the executable, README.txt and
# NOTICE.txt, which are staged with Windows line ends and a byte-order mark).
$expected = [ordered]@{ 'crossfx.exe' = $null; 'README.txt' = $null; 'NOTICE.txt' = $null }
$expected['LICENSE'] = Join-Path $root 'LICENSE'
$expected['COPYING.rnnoise'] = Join-Path $root 'crates\crossfx-rnnoise\COPYING'
$expected['OFL.noto'] = Join-Path $root 'assets\fonts\OFL.txt'
$expected['OFL.manrope'] = Join-Path $root 'assets\fonts\OFL-Manrope.txt'
$expected['UFL.ubuntu'] = Join-Path $root 'assets\fonts\UFL-Ubuntu.txt'
$expected['MIT.hack'] = Join-Path $root 'assets\fonts\MIT-Hack.txt'
$expected['MIT.emoji-icons'] = Join-Path $root 'assets\fonts\MIT-emoji-icon-font.txt'
$expected['THIRD-PARTY-NOTICES.txt'] = Join-Path $root 'THIRD-PARTY-NOTICES.txt'
foreach ($set in @(@('Factsoft', '.fac'), @('BonusPresets', '.fac'), @('Input', '.toml'))) {
    $from = Join-Path $root "assets\presets\$($set[0])"
    foreach ($file in @(Get-ChildItem -LiteralPath $from -File | Where-Object { $_.Extension -eq $set[1] })) {
        $expected["presets\$($set[0])\$($file.Name)"] = $file.FullName
    }
}

function Assert([bool]$condition, [string]$message) {
    if (-not $condition) {
        if ($env:GITHUB_ACTIONS -eq 'true') {
            Write-Host "::error::$message"
        }
        throw $message
    }
}

# `<exe> --version`, through a pipe and under a timeout, as build-windows.ps1 asks it.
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
        # Drained as well, so that a full pipe cannot stall the program.
        $null = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(30000)) {
            $process.Kill()
            throw "$exe --version was still running after 30 s"
        }
        return $stdout.Result.Trim()
    } finally {
        $process.Dispose()
    }
}

# The tree in $dir is the expected one; $extras are the files an installer may add (the setup
# program's uninstaller).
function Assert-Tree([string]$dir, [string[]]$extras = @()) {
    Assert (Test-Path -LiteralPath $dir -PathType Container) "$dir does not exist"
    $found = @(Get-ChildItem -LiteralPath $dir -Recurse -File | ForEach-Object { $_.FullName.Substring($dir.Length + 1) })
    foreach ($relative in $expected.Keys) {
        $path = Join-Path $dir $relative
        Assert (Test-Path -LiteralPath $path -PathType Leaf) "$relative is missing from $dir"
        if ($expected[$relative]) {
            $have = (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash
            $want = (Get-FileHash -LiteralPath $expected[$relative] -Algorithm SHA256).Hash
            Assert ($have -eq $want) "$path is not $($expected[$relative])"
        }
    }
    $unexpected = @($found | Where-Object { -not $expected.Contains($_) -and $extras -notcontains $_ })
    Assert ($unexpected.Count -eq 0) "$dir has files no package should: $($unexpected -join ', ')"
    $said = Get-VersionOutput (Join-Path $dir 'crossfx.exe')
    Assert ($said -ceq "crossfx $treeVersion") "$dir\crossfx.exe --version says '$said', not 'crossfx $treeVersion'"
    Write-Host "  $($expected.Count) files as expected; crossfx.exe --version: $said"
    Assert-SelfTest (Join-Path $dir 'crossfx.exe')
}

# The checks a machine without sound fails for that reason alone, and the detail each then gives
# (crates/crossfx-app/src/selftest.rs: check_windows_audio, check_virtual_device, check_audio_mode).
# Wave 4 made virtual_device and audio_mode mode-aware (the driver's entries count as a mode), and
# they still fail on a GitHub runner, truthfully: it has no playback device at all ("among none"),
# so no sound mode can run. The tolerance therefore stays, but only for that: virtual_device only
# with no playback device at all (a machine WITH playback devices and no mode is a failure), and
# audio_mode only beside such a virtual_device (wave 5, E1 (e)).
$soundlessChecks = @{
    'windows_audio' = '^Audiosrv is '
    'virtual_device' = '^(no virtual playback device among none: |the playback devices cannot be listed: )'
    'audio_mode' = '^none \([^)]*\)(, unavailable: [a-z_]+)?: no FxSound driver works and no virtual cable is installed$'
}

# `<exe> --self-test --json` (driver design rev 3, section 4.10): one line of JSON, every check ok
# or skip, but for the three checks a machine without sound fails (above), shown as warnings. The
# self-test opens no stream, changes no device and writes nothing.
function Assert-SelfTest([string]$exe) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $exe
    $info.Arguments = '--self-test --json'
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.CreateNoWindow = $true
    $process = [System.Diagnostics.Process]::Start($info)
    try {
        $stdout = $process.StandardOutput.ReadToEndAsync()
        $stderr = $process.StandardError.ReadToEndAsync()
        if (-not $process.WaitForExit(120000)) {
            $process.Kill()
            throw "$exe --self-test --json was still running after 120 s"
        }
        $process.WaitForExit()
        $code = $process.ExitCode
        $text = $stdout.Result.Trim()
        $errors = $stderr.Result.Trim()
    } finally {
        $process.Dispose()
    }
    $line = @($text -split "`r?`n" | Where-Object { $_.TrimStart().StartsWith('{') }) | Select-Object -Last 1
    Assert ([bool]$line) "$exe --self-test --json printed no JSON (exit $code): $text $errors"
    $report = $line | ConvertFrom-Json
    Assert ($null -ne $report.checks -and @($report.checks).Count -gt 0) "$exe --self-test --json lists no checks: $line"
    $failed = @()
    $soundless = @()
    foreach ($check in @($report.checks)) {
        Write-Host ("    {0,-22} {1,-4} {2}" -f $check.name, $check.status, $check.detail)
        if ($check.status -eq 'fail') {
            $pattern = $soundlessChecks[[string]$check.name]
            if ($pattern -and [string]$check.detail -match $pattern) {
                $soundless += "$($check.name): $($check.detail)"
            } else {
                $failed += "$($check.name): $($check.detail)"
            }
        } else {
            Assert (@('ok', 'skip') -contains $check.status) "$exe --self-test: $($check.name) is '$($check.status)'"
        }
    }
    # audio_mode's "none" is the lack of sound only when virtual_device found no playback device.
    if (@($soundless | Where-Object { $_ -like 'audio_mode: *' }).Count -gt 0 -and
        @($soundless | Where-Object { $_ -like 'virtual_device: *' }).Count -eq 0) {
        $failed += @($soundless | Where-Object { $_ -like 'audio_mode: *' })
        $soundless = @($soundless | Where-Object { $_ -notlike 'audio_mode: *' })
    }
    Assert ($failed.Count -eq 0) "$exe --self-test failed: $($failed -join '; ')"
    # The exit status is 1 exactly when a check failed (selftest.rs, Report::exit_code).
    Assert ($code -eq $(if ($soundless.Count -gt 0) { 1 } else { 0 })) "$exe --self-test --json exited with $code"
    if ($soundless.Count -gt 0) {
        $note = "$exe --self-test: this machine has no sound for CrossFX ($($soundless -join '; ')); every other check passed"
        Write-Warning $note
        if ($env:GITHUB_ACTIONS -eq 'true') {
            Write-Host "::warning title=Smoke test::$note"
        }
    }
    Write-Host "  crossfx.exe --self-test --json: $(@($report.checks).Count) checks, none failed$(if ($soundless.Count -gt 0) { ' but for the sound this machine lacks' })"
}

if ($Edition -ne 'installers') {
    Write-Step "The .zip: $zip"
    Assert (Test-Path -LiteralPath $zip -PathType Leaf) "$zip does not exist; run build-windows.ps1 first"
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $unpacked = Join-Path ([System.IO.Path]::GetTempPath()) ("crossfx-smoke-" + [guid]::NewGuid().ToString('N'))
    try {
        [System.IO.Compression.ZipFile]::ExtractToDirectory($zip, $unpacked)
        $top = @(Get-ChildItem -LiteralPath $unpacked)
        Assert ($top.Count -eq 1 -and $top[0].Name -eq $base) "the .zip does not hold exactly one folder named $base"
        Assert-Tree $top[0].FullName
    } finally {
        Remove-Item -LiteralPath $unpacked -Recurse -Force -ErrorAction SilentlyContinue
    }
}

if ($Edition -eq 'lite') {
    Write-Host ''
    Write-Host 'The lite edition is the .zip alone; it checks out.'
    return
}
foreach ($installer in @($msi, $setup)) {
    Assert (Test-Path -LiteralPath $installer -PathType Leaf) "$installer does not exist; run build-windows.ps1 -Edition $Edition first"
}

if (-not $InstallOnThisMachine) {
    Write-Host ''
    Write-Host 'The installers were not tried: that takes -InstallOnThisMachine, on a throw-away machine.'
    return
}

# ------------------------------------------------------------------------------ the installers

$programFiles = [System.Environment]::GetFolderPath('ProgramFiles')
$installDir = Join-Path $programFiles $product
$shortcut = Join-Path ([System.Environment]::GetFolderPath('CommonPrograms')) "$product.lnk"
$desktopShortcut = Join-Path ([System.Environment]::GetFolderPath('CommonDesktopDirectory')) "$product.lnk"
$logs = Join-Path $root 'target\windows-package\smoke-test'
New-Item -ItemType Directory -Path $logs -Force | Out-Null

# Apps and Features entries named CrossFX, under the 64-bit and the 32-bit view.
function Get-UninstallEntries {
    $keys = @(
        'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
        'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*'
    )
    return @(Get-ItemProperty -Path $keys -ErrorAction SilentlyContinue |
        Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq $product })
}

# The data of the Run value $name, or $null: that one value, read by its name, and not the list
# of every program's values Get-ItemProperty would read.
function Get-RunValue([string]$name) {
    $key = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software\Microsoft\Windows\CurrentVersion\Run')
    if ($null -eq $key) {
        return $null
    }
    try {
        return $key.GetValue($name, $null)
    } finally {
        $key.Dispose()
    }
}

function Invoke-Installer([string]$file, [string]$arguments, [switch]$Refused) {
    $process = Start-Process -FilePath $file -ArgumentList $arguments -Wait -PassThru
    if ($Refused) {
        Assert ($process.ExitCode -ne 0) "$(Split-Path -Leaf $file) $arguments went ahead"
    } else {
        Assert ($process.ExitCode -eq 0) "$(Split-Path -Leaf $file) $arguments exited with $($process.ExitCode)"
    }
}

# What every installed package has to look like, and what every uninstall has to leave behind.
function Assert-Installed([string]$what, [string[]]$extras, [string]$displayVersion) {
    Assert-Tree $installDir $extras
    # 1.2.0's edition installers carry the APO helper and crossfx_apo.dll (staged as .new and
    # renamed into place by the helper; a previous copy may sit as .old). The .zip carries neither.
    Assert (Test-Path -LiteralPath (Join-Path $installDir 'crossfx-apo-setup.exe') -PathType Leaf) "$what installed no crossfx-apo-setup.exe"
    Assert ((Test-Path -LiteralPath (Join-Path $installDir 'crossfx_apo.dll') -PathType Leaf) -or
        (Test-Path -LiteralPath (Join-Path $installDir 'crossfx_apo.dll.new') -PathType Leaf)) "$what installed neither crossfx_apo.dll nor crossfx_apo.dll.new"
    Assert (Test-Path -LiteralPath $shortcut -PathType Leaf) "$what made no Start menu shortcut at $shortcut"
    $target = (New-Object -ComObject WScript.Shell).CreateShortcut($shortcut).TargetPath
    Assert ($target -eq (Join-Path $installDir 'crossfx.exe')) "the shortcut points at $target"
    $entries = @(Get-UninstallEntries)
    Assert ($entries.Count -eq 1) "$what left $($entries.Count) entries named $product in Apps and Features"
    Assert ($entries[0].Publisher -eq $publisher) "$what's entry is published by $($entries[0].Publisher)"
    Assert ($entries[0].DisplayVersion -eq $displayVersion) "$what's entry is version $($entries[0].DisplayVersion), not $displayVersion"
    Write-Host "  shortcut, and an entry for $product $displayVersion by $publisher"
}

# The setup program's two boxes that are not ticked by default (crossfx.iss, desktopicon and
# autostart): the desktop shortcut, and the Run value exactly as CrossFX's own switch writes it.
function Assert-Extras([string]$what, [bool]$desktop, [bool]$autostart) {
    Assert ((Test-Path -LiteralPath $desktopShortcut) -eq $desktop) "${what}: the desktop shortcut $desktopShortcut $(if ($desktop) { 'is missing' } else { 'is there' })"
    if ($desktop) {
        $target = (New-Object -ComObject WScript.Shell).CreateShortcut($desktopShortcut).TargetPath
        Assert ($target -eq (Join-Path $installDir 'crossfx.exe')) "the desktop shortcut points at $target"
    }
    $have = Get-RunValue $product
    if ($autostart) {
        Assert ($have -ceq "`"$installDir\crossfx.exe`" --hide") "${what}: the '$product' Run value is '$have'"
    } else {
        Assert ($null -eq $have) "${what}: the '$product' Run value is there: $have"
    }
    Write-Host "  desktop shortcut: $desktop, automatic start: $autostart"
}

# What CrossFX writes for itself, which the installers do not install and an uninstall has to
# remove all the same: the Run value of "Launch on system startup", and the registration of the
# AppUserModelID its notifications are shown under with their icon. Each with a neighbour of this
# script's own whose name begins like it, which has to be left as it is.
# What CrossFX writes into %LOCALAPPDATA%\CrossFX (Settings::local_dir()), by what a real uninstall
# does with it (wave 5; crossfx.iss's usPostUninstall, crossfx.wxs's StartMenuShortcut and
# ForgetLocalFiles): the files CrossFX keeps for itself go - the notifications' icon, the crash
# guard's restart mark and logs, the last panic's files, the last update check; the files that
# record the user's own choices stay - the browser script's key, the defaults CrossFX holds, the
# first defaults' done-mark and the levels it left (on the FxSound device, 18.3, and, since 1.1.2,
# on the real devices the user levelled: the one record by which a device a run left raised is
# lowered at the next start) - and with them the folder, which goes only when nothing is left in
# it. An upgrade keeps them all.
$localRemoved = @('notification.png', 'guard-restart.toml', 'guard.log', 'guard.old.log', 'last-panic.txt', 'last-panic-guard.txt', 'update-check.toml')
$localKept = @('browser.toml', 'claimed-defaults.toml', 'fxvad-defaults-done.toml', 'fxsound-level.toml')
# CrossFX's scratch files (<name>.toml.tmp, and .<name>.<pid>.<n>.tmp from crossfx_core::atomic), left
# when CrossFX is killed between a write and its rename: its own, whatever file they were for, so
# a real uninstall removes them (*.tmp) and an upgrade keeps them as it keeps everything.
$localScratch = @('guard-restart.toml.tmp', '.fxsound-level.toml.4242.0.tmp', 'claimed-defaults.toml.tmp', 'fxvad-defaults-done.toml.tmp', '.browser.toml.4242.0.tmp')
$localRemoved += $localScratch
$localMarker = "written by the smoke test`n"

# Every file of both lists in the local folder, CrossFX not running (-Kept adds the kept ones).
function Write-LocalFiles([string[]]$names) {
    New-Item -ItemType Directory -Path $notificationDir -Force | Out-Null
    foreach ($name in $names) {
        $path = Join-Path $notificationDir $name
        if ($name -eq 'notification.png') {
            [System.IO.File]::WriteAllBytes($path, [byte[]](0x89, 0x50, 0x4E, 0x47))
        } else {
            [System.IO.File]::WriteAllText($path, $localMarker)
        }
    }
}

# The local folder's files, relative, sorted; none when there is no folder.
function Get-LocalFiles {
    if (-not (Test-Path -LiteralPath $notificationDir)) {
        return @()
    }
    $prefix = $notificationDir.TrimEnd('\') + '\'
    return @(Get-ChildItem -LiteralPath $notificationDir -Recurse -Force | ForEach-Object { $_.FullName.Substring($prefix.Length) } | Sort-Object)
}

function Set-UserData([switch]$Kept, [switch]$NoLocalFiles) {
    New-ItemProperty -LiteralPath $runKey -Name $product -Value "`"$installDir\crossfx.exe`" --hide" -PropertyType String -Force | Out-Null
    New-ItemProperty -LiteralPath $runKey -Name $neighbourValue -Value $neighbourData -PropertyType String -Force | Out-Null
    foreach ($id in @($appUserModelId, $neighbourAppId)) {
        $key = Join-Path $appIdKey $id
        New-Item -Path $key -Force | Out-Null
        New-ItemProperty -LiteralPath $key -Name 'DisplayName' -Value $id -PropertyType String -Force | Out-Null
    }
    New-ItemProperty -LiteralPath (Join-Path $appIdKey $appUserModelId) -Name 'IconUri' -Value (Join-Path $notificationDir 'notification.png') -PropertyType String -Force | Out-Null
    # The files the uninstall removes always; the user's files only with -Kept, as a running
    # CrossFX may write or rewrite them itself (a seeded record of defaults would be read). With
    # -NoLocalFiles none: the leg with CrossFX running seeds them before it starts (below).
    if (-not $NoLocalFiles) {
        Write-LocalFiles ($localRemoved + $(if ($Kept) { $localKept } else { @() }))
    }
}

# The processes that run this installation's crossfx.exe: CrossFX and its crash guard
# (crossfx.exe --guard <pid>, which every CrossFX instance starts; driver design section 4.8).
function Get-CrossFxProcesses {
    $exe = Join-Path $installDir 'crossfx.exe'
    return @(Get-CimInstance -ClassName Win32_Process -Filter "Name = 'crossfx.exe'" | Where-Object {
        $_.ExecutablePath -and [string]::Equals($_.ExecutablePath, $exe, [System.StringComparison]::OrdinalIgnoreCase)
    })
}

# The local folder after a real uninstall: none of the files CrossFX keeps for itself; nothing the
# policy does not name; with -Kept every user's file still there as written; the folder gone when
# nothing is left in it. Then the user's files are taken away for the next leg.
function Assert-LocalFilesAfterUninstall([string]$what, [switch]$Kept) {
    $left = @(Get-LocalFiles)
    $removedLeft = @($left | Where-Object { $localRemoved -contains $_ })
    Assert ($removedLeft.Count -eq 0) "$what left CrossFX's own files in ${notificationDir}: $($removedLeft -join ', ') (all it left: $($left -join ', '))"
    $unknown = @($left | Where-Object { $localKept -notcontains $_ })
    Assert ($unknown.Count -eq 0) "$what left files in $notificationDir that no uninstall policy names: $($unknown -join ', ') (all it left: $($left -join ', '))"
    if ($Kept) {
        foreach ($name in $localKept) {
            $path = Join-Path $notificationDir $name
            Assert ((Test-Path -LiteralPath $path) -and [System.IO.File]::ReadAllText($path) -ceq $localMarker) "$what removed or changed $name in $notificationDir, the user's own (all it left: $($left -join ', '))"
        }
    }
    Assert (-not ((Test-Path -LiteralPath $notificationDir) -and $left.Count -eq 0)) "$what left $notificationDir behind, empty"
    Write-Host "  $notificationDir after the uninstall: $(if ($left.Count -gt 0) { "the user's $($left -join ', ') kept" } else { 'gone' })"
    if (Test-Path -LiteralPath $notificationDir) {
        Remove-Item -LiteralPath $notificationDir -Recurse -Force
    }
}

function Assert-Uninstalled([string]$what, [switch]$Kept) {
    Assert (-not (Test-Path -LiteralPath $installDir)) "$what left $installDir behind"
    Assert (-not (Test-Path -LiteralPath $shortcut)) "$what left $shortcut behind"
    Assert (-not (Test-Path -LiteralPath $desktopShortcut)) "$what left $desktopShortcut behind"
    Assert (@(Get-UninstallEntries).Count -eq 0) "$what left its Apps and Features entry behind"
    Assert ($null -eq (Get-RunValue $product)) "$what left the '$product' Run value behind"
    Assert ((Get-RunValue $neighbourValue) -eq $neighbourData) "$what changed the '$neighbourValue' Run value, which is not its own"
    Remove-ItemProperty -LiteralPath $runKey -Name $neighbourValue
    Assert (-not (Test-Path -LiteralPath (Join-Path $appIdKey $appUserModelId))) "$what left the registration of $appUserModelId behind"
    $neighbourKey = Join-Path $appIdKey $neighbourAppId
    $neighbour = Get-ItemProperty -LiteralPath $neighbourKey -ErrorAction SilentlyContinue
    Assert ($neighbour -and $neighbour.PSObject.Properties['DisplayName'] -and $neighbour.DisplayName -eq $neighbourAppId) "$what changed the registration of $neighbourAppId, which is not its own"
    Remove-Item -LiteralPath $neighbourKey -Recurse
    Assert-LocalFilesAfterUninstall $what -Kept:$Kept
    Write-Host '  folder, shortcuts, entry, Run value and notifications'' registration gone; the neighbours kept'
}

# The edition values each installer records under HKLM\SOFTWARE\CrossFX (driver design rev 3,
# section 3.1, D18): Edition ('setup' or 'msi') and FxvadBundled (1 or 0), whose value it returns.
# Read through the 64-bit view, as the installers write them.
$crossFxKey = 'SOFTWARE\CrossFX'
$driverLicences = @('drivers\fxvad\LICENSE', 'drivers\fxvad\license.rtf', 'drivers\fxvad\NOTICE.txt')
function Get-CrossFxValue([string]$name) {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $base.OpenSubKey($crossFxKey)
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

function Assert-EditionValues([string]$what, [string]$edition) {
    $have = Get-CrossFxValue 'Edition'
    Assert ($have -eq $edition) "$what recorded Edition = '$have', not '$edition'"
    $bundled = Get-CrossFxValue 'FxvadBundled'
    Assert ($bundled -eq 0 -or $bundled -eq 1) "$what recorded FxvadBundled = '$bundled', not 0 or 1"
    Write-Host "  Edition = $have, FxvadBundled = $bundled"
    return $bundled
}

# Removed at uninstall, with the helper's outcome values; the record (Fxvad) is the helper's, and
# none exists here, where no driver was installed.
function Assert-NoEditionValues([string]$what) {
    foreach ($name in @('Edition', 'FxvadBundled', 'FxvadOutcome', 'FxvadOutcomeTime')) {
        Assert ($null -eq (Get-CrossFxValue $name)) "$what left HKLM\$crossFxKey $name behind"
    }
    Write-Host '  the edition values are gone'
}

# The uninstaller hands over to a copy of itself in %TEMP% and exits at once, so its exit says
# nothing about the uninstall; its entry in Apps and Features going away does.
function Wait-ForSetupUninstall {
    $deadline = (Get-Date).AddMinutes(3)
    while ((@(Get-UninstallEntries).Count -gt 0 -or (Test-Path -LiteralPath $installDir)) -and (Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 1
    }
}

Assert (-not (Test-Path -LiteralPath $installDir)) "$installDir exists already; this test needs a machine without $product"
Assert (-not (Test-Path -LiteralPath $notificationDir)) "$notificationDir exists already; this test needs a machine without $product"
Assert ($null -eq (Get-RunValue $neighbourValue) -and -not (Test-Path -LiteralPath (Join-Path $appIdKey $neighbourAppId))) "the neighbours '$neighbourValue' and $neighbourAppId exist already; they are this test's own"
$numeric = ($treeVersion -replace '[-+].*$', '')

# Each installer puts CrossFX into Program Files\CrossFX and nowhere else: every account
# runs it from there, and a folder elsewhere, as one straight on the system drive is, may be one
# other accounts can change. A folder asked for on the command line is refused, by the .msi's
# launch condition (exit 1603) and by the setup program's PrepareToInstall (exit 7).
Write-Step 'A folder other than Program Files'
$elsewhere = Join-Path $env:SystemDrive "\$product Elsewhere"
Assert (-not (Test-Path -LiteralPath $elsewhere)) "$elsewhere exists already"
Invoke-Installer 'msiexec.exe' "/i `"$msi`" INSTALLFOLDER=`"$elsewhere`" /qn /norestart /l*v `"$logs\msi-elsewhere.log`"" -Refused
Invoke-Installer $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /DIR=`"$elsewhere`" /LOG=`"$logs\setup-elsewhere.log`"" -Refused
Assert (-not (Test-Path -LiteralPath $elsewhere)) "an installer made $elsewhere"
Assert (-not (Test-Path -LiteralPath $installDir)) "an installer refused $elsewhere and installed into $installDir all the same"
Assert (@(Get-UninstallEntries).Count -eq 0) "an installer refused $elsewhere and left an entry in Apps and Features"
Write-Host "  both refuse $elsewhere"

Write-Step "The .msi: $msi"
# The driver helper, in every form of the .msi too (driver design rev 3, C3); the driver's
# licences and notice in a build that carries the driver, chosen or not (F2). /qn without ADDLOCAL
# leaves the driver out (section 3.5 item 2): no package files (T-C2 checks the system too).
Invoke-Installer 'msiexec.exe' "/i `"$msi`" /qn /norestart /l*v `"$logs\msi-install.log`""
$msiFiles = @('crossfx-driver-setup.exe', 'crossfx-apo-setup.exe', 'crossfx_apo.dll', 'crossfx_apo.dll.new', 'crossfx_apo.dll.old')
$msiBundled = Assert-EditionValues 'the .msi' 'msi'
if ($msiBundled -eq 1) {
    $msiFiles += $driverLicences
}
Assert-Installed 'the .msi' $msiFiles $numeric
Assert-Extras 'the .msi' $false $false
Assert (-not (Test-Path -LiteralPath (Join-Path $installDir 'drivers\fxvad\x64'))) 'a silent .msi install without ADDLOCAL installed the driver package'
# Each installer refuses to go over the other's installation (two entries, one folder).
Invoke-Installer $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$logs\setup-over-msi.log`"" -Refused
Assert (@(Get-UninstallEntries).Count -eq 1) 'the setup program installed over the .msi'
Write-Host '  the setup program refuses to install over it'
Set-UserData -Kept
Invoke-Installer 'msiexec.exe' "/x `"$msi`" /qn /norestart /l*v `"$logs\msi-uninstall.log`""
Assert-Uninstalled 'the .msi' -Kept
Assert-NoEditionValues 'the .msi'

Write-Step "The setup program: $setup"
# The uninstaller, and the driver helper every setup program installs, with the driver or without
# it (driver design rev 3, D2); a setup that carries the driver also installs its licences and its
# notice whether or not the driver is chosen (F2). A silent install without /MERGETASKS="fxvad"
# installs no driver (T-C3 checks that on the CI-only build).
$setupFiles = @('unins000.exe', 'unins000.dat', 'unins000.msg', 'crossfx-driver-setup.exe', 'crossfx-apo-setup.exe', 'crossfx_apo.dll', 'crossfx_apo.dll.new', 'crossfx_apo.dll.old')
Invoke-Installer $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$logs\setup-install.log`""
$bundled = Assert-EditionValues 'the setup program' 'setup'
if ($bundled -eq 1) {
    $setupFiles += $driverLicences
}
Assert-Installed 'the setup program' $setupFiles $treeVersion
Assert-Extras 'a silent install' $false $false
Assert (-not (Test-Path -LiteralPath (Join-Path $installDir 'drivers\fxvad\x64'))) 'a silent install without /MERGETASKS="fxvad" installed the driver package'
Invoke-Installer 'msiexec.exe' "/i `"$msi`" /qn /norestart /l*v `"$logs\msi-over-setup.log`"" -Refused
Assert (@(Get-UninstallEntries).Count -eq 1) 'the .msi installed over the setup program'
Write-Host '  the .msi refuses to install over it'

# An upgrade: the setup program installs over the version before it rather than uninstalling it,
# and the stores list every preset in the folders, so the presets and notices that version shipped
# and this one does not have to go, as the .msi's upgrade removes them with the old product.
#
# Those and nothing else: a file of another kind in the same folders stays, even one Windows finds
# when asked for a kind. The setup program asks it for *.fac, which Windows matches against the
# short 8.3 name it gives a long name as well, as it does on the system drive by default, and so
# finds a copy of a preset kept by hand as Flat.fac_orig by its short name, FLAT~1.FAC; and for
# COPYING.* and OFL.*, which by the rules of DOS find a COPYING and an OFL without an extension.
# Flat.fac<U+FF0E>fac is found by its short name too: its last dot only looks like one, so its
# extension is no .fac, and the ANSI code page must not make it one.
# A .fac or a .toml that is only the extension is no preset: the stores go by Rust's
# Path::extension, which gives it none. And a name that ends in a space or a dot, which only a \\?\
# path can make, is one Windows' path rules change: told to delete 'COPYING.rnnoise ' or
# 'OFL.noto.', Windows deletes the notice beside it, which Assert-Tree then finds gone. These files
# are written, looked for and, once checked, taken away again by their exact names, through \\?\,
# for the legs below, which want the package's tree and nothing more.
$dropped = @('presets\Factsoft\Dropped.fac', 'presets\BonusPresets\Dropped.fac', 'presets\Input\Dropped.toml', 'OFL.dropped', 'COPYING.dropped', 'UFL.dropped', 'MIT.dropped')
foreach ($relative in $dropped) {
    [System.IO.File]::WriteAllText((Join-Path $installDir $relative), "shipped by an earlier version`n")
}
$byShortName = 'presets\Factsoft\Flat.fac_orig'
$lookAlike = 'presets\Factsoft\Flat.fac' + [char]0xFF0E + 'fac'
$kept = @($byShortName, $lookAlike, 'COPYING', 'OFL', 'presets\Factsoft\.fac', 'presets\Input\.toml', 'COPYING.rnnoise ', 'OFL.noto.')
foreach ($relative in $kept) {
    [System.IO.File]::WriteAllText('\\?\' + (Join-Path $installDir $relative), "not a file of $product's`n")
}
# The short name is the one thing here that depends on the machine: where Windows makes none,
# *.fac does not find these two, and the leg shows less.
foreach ($relative in @($byShortName, $lookAlike)) {
    $short = (New-Object -ComObject Scripting.FileSystemObject).GetFile((Join-Path $installDir $relative)).ShortName
    if ($short -notlike '*.fac') {
        $note = "$relative has no short name *.fac finds on this machine (it is '$short'), so the upgrade is not seen to keep such a file"
        Write-Warning $note
        if ($env:GITHUB_ACTIONS -eq 'true') {
            Write-Host "::warning title=Smoke test::$note"
        }
    }
}
# The local folder's files, CrossFX's own and the user's: an upgrade keeps every one (wave 5).
Write-LocalFiles ($localRemoved + $localKept)
Invoke-Installer $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$logs\setup-upgrade.log`""
$localAfter = @(Get-LocalFiles)
$localWant = @($localRemoved + $localKept | Sort-Object)
Assert (@(Compare-Object $localWant $localAfter).Count -eq 0) "the upgrade changed $notificationDir`: $($localAfter -join ', '), not $($localWant -join ', ')"
Remove-Item -LiteralPath $notificationDir -Recurse -Force
Write-Host "  an upgrade keeps the $($localWant.Count) files of $notificationDir"
Assert-Installed 'the upgrade' ($setupFiles + $kept) $treeVersion
foreach ($relative in $kept) {
    $exact = '\\?\' + (Join-Path $installDir $relative)
    Assert ([System.IO.File]::Exists($exact)) "the upgrade removed '$relative', which is not a file of $product's"
    [System.IO.File]::Delete($exact)
}
Write-Host "  an upgrade leaves out the $($dropped.Count) files this version does not ship and keeps the $($kept.Count) beside them that are none of its own"

# The setup program's own choices: the desktop shortcut and the automatic start only when asked,
# and an upgrade that does not ask changes neither: it removes nothing, and an automatic start
# switched off since stays off. None of it asks for the driver.
Invoke-Installer $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /MERGETASKS=`"desktopicon,autostart`" /LOG=`"$logs\setup-choices.log`""
Assert-Extras 'an install with /MERGETASKS="desktopicon,autostart"' $true $true
Assert (@(Get-Process -Name 'crossfx' -ErrorAction SilentlyContinue).Count -eq 0) 'the automatic start''s box left CrossFX running'
Invoke-Installer $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$logs\setup-choices-kept.log`""
Assert-Extras 'the upgrade after it' $true $true
Remove-ItemProperty -LiteralPath $runKey -Name $product
Invoke-Installer $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$logs\setup-choices-off.log`""
Assert-Extras 'the upgrade after the automatic start was switched off' $true $false
Assert-Installed 'the upgrade with the choices kept' $setupFiles $treeVersion
Assert (-not (Test-Path -LiteralPath (Join-Path $installDir 'drivers\fxvad\x64'))) 'the other choices installed the driver package'

# An upgrade that fails part-way, here on a preset another program holds open, which Setup cannot
# replace: silent, it gives up (exit 5, Abort at the Retry box) and rolls back, deleting every file
# it copied that was not there before it started. The files the version before shipped and this one
# does not are removed only after a successful installation, so nothing the installed version has
# may go with the rollback: cleared before the copy, the presets copied again would have counted
# as new. Not a .fac or .toml the Restart Manager is asked about (only *.exe, *.dll, *.chm are), so
# Setup does not try to close this script to free it.
$held = @($expected.Keys | Where-Object { $_ -like 'presets\Input\*' })[0]
$holder = [System.IO.File]::Open((Join-Path $installDir $held), [System.IO.FileMode]::Open,
    [System.IO.FileAccess]::Read, [System.IO.FileShare]::None)
try {
    Invoke-Installer $setup "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /LOG=`"$logs\setup-failed-upgrade.log`"" -Refused
} finally {
    $holder.Dispose()
}
Assert-Installed 'an upgrade that failed' $setupFiles $treeVersion
Write-Host "  an upgrade that fails on $held is rolled back with nothing of the installation lost"

# Uninstalled while CrossFX runs, as it usually is: it sits in the notification area once
# started. The uninstaller has to close it and its crash guard, or crossfx.exe and its folder
# stay behind, or the guard's files in the local folder.
#
# The files the uninstall removes are written before CrossFX starts: a running CrossFX holds some
# of them (its crash guard keeps guard.log open for appending for as long as it runs, and .NET's
# WriteAllText, which shares a file it writes for reading only, cannot open a file another
# process writes). Whatever CrossFX took away at its start is written again afterwards, so that
# the uninstall finds every one of them.
Write-LocalFiles $localRemoved
$running = Start-Process -FilePath (Join-Path $installDir 'crossfx.exe') -ArgumentList '--hide' -PassThru
# Held from the start: Windows PowerShell's Process otherwise has no exit code to give once the
# process has ended.
$null = $running.Handle
Start-Sleep -Seconds 5
if ($running.HasExited) {
    $note = "crossfx.exe --hide ended by itself (exit $($running.ExitCode)) on this machine, so closing a running CrossFX is not tried"
    Write-Warning $note
    if ($env:GITHUB_ACTIONS -eq 'true') {
        Write-Host "::warning title=Smoke test::$note"
    }
} else {
    Write-Host "  CrossFX is running (process $($running.Id))"
    $guards = @(Get-CrossFxProcesses | Where-Object { $_.CommandLine -like '*--guard*' })
    Assert ($guards.Count -ge 1) "CrossFX (process $($running.Id)) runs without its crash guard"
    Write-Host "  its crash guard is running (process $(@($guards | ForEach-Object { $_.ProcessId }) -join ', '))"
}
Set-UserData -NoLocalFiles
$taken = @($localRemoved | Where-Object { -not (Test-Path -LiteralPath (Join-Path $notificationDir $_)) })
if ($taken.Count -gt 0) {
    Write-LocalFiles $taken
    Write-Host "  written again after CrossFX started: $($taken -join ', ')"
}
Invoke-Installer (Join-Path $installDir 'unins000.exe') "/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /LOG=`"$logs\setup-uninstall.log`""
Wait-ForSetupUninstall
Assert ($running.WaitForExit(30000)) "the uninstaller left CrossFX (process $($running.Id)) running"
# Nothing of CrossFX runs on: not its crash guard, and no CrossFX the guard started again (an
# uninstall is no crash, item 18.4).
$deadline = (Get-Date).AddSeconds(30)
while (@(Get-CrossFxProcesses).Count -gt 0 -and (Get-Date) -lt $deadline) {
    Start-Sleep -Milliseconds 250
}
$left = @(Get-CrossFxProcesses)
Assert ($left.Count -eq 0) "the uninstaller left CrossFX running: $(@($left | ForEach-Object { "process $($_.ProcessId), $($_.CommandLine)" }) -join '; ')"
Assert-Uninstalled 'the setup program'
Assert-NoEditionValues 'the setup program'

Write-Host ''
Write-Host $(if ($Edition -eq 'all') { 'The .zip, the .msi and the setup program all check out.' } else { 'The .msi and the setup program both check out.' })
