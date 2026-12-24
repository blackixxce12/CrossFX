<#
.SYNOPSIS
    The payload checks of build-windows.ps1 (payload-checks.ps1: T-B2, T-B4, T-B4m, T-B5, T-B6,
    T-B7, and the refusals of what a build may be given), the administrative image checks of
    check-msi-image.ps1 (T-B3, T-B9, on made-up image folders) and the gate kit's (T-B8, T-B7),
    on made-up inputs: each passes what it must and fails what it must.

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
    , @('ApoHelper', 'cApoHelper', 'crossfx-apo-setup.exe', 'INSTALLFOLDER')
    , @('ApoDll', 'cApoDll', 'crossfx_apo.dll.new', 'INSTALLFOLDER')
    , @('FxvadLicence', 'cFxLicence', 'LICENSE', 'FxvadFolder')
    , @('FxvadInf', 'cInf', 'fxvad.inf', 'FxvadPackageFolder')
)
$goodFeatures = @(
    , @('CrossFX', 'cExe')
    , @('CrossFX', 'cLicence')
    , @('CrossFX', 'cPreset')
    , @('CrossFX', 'cHelper')
    , @('CrossFX', 'cApoHelper')
    , @('CrossFX', 'cApoDll')
    , @('CrossFX', 'cFxLicence')
    , @('CrossFX', 'cInf')
)
$goodExpected = @{
    'crossfx.exe' = 'CrossFX'; 'license' = 'CrossFX'; 'presets\factsoft\1.fac' = 'CrossFX'
    'crossfx-driver-setup.exe' = 'CrossFX'; 'crossfx-apo-setup.exe' = 'CrossFX'; 'crossfx_apo.dll.new' = 'CrossFX'
    'drivers\fxvad\license' = 'CrossFX'; 'drivers\fxvad\x64\fxvad.inf' = 'CrossFX'
}

Test-Case 'T-B2 .msi: files by folder, name and feature pass' {
    $payload = ConvertTo-MsiPayload (New-Tables $goodFiles $goodFeatures)
    if ($payload.Count -ne 8) { throw "payload has $($payload.Count) files" }
    if ($payload['drivers\fxvad\x64\fxvad.inf'].Feature -ne 'CrossFX') { throw 'the INF is not in CrossFX' }
    if ($payload['crossfx-apo-setup.exe'].Feature -ne 'CrossFX') { throw 'the APO helper is not in CrossFX' }
    if ($payload['crossfx_apo.dll.new'].Feature -ne 'CrossFX') { throw 'the APO DLL is not in CrossFX' }
    if ($payload['presets\factsoft\1.fac'].Directory -ne 'dirFactsoft') { throw 'the preset is not in dirFactsoft' }
    Assert-MsiPayload 'fixture.msi' $payload $goodExpected
}
Test-Case 'T-B2 .msi: a package file in the driver-only feature fails' {
    $features = @($goodFeatures | ForEach-Object { if ($_[1] -eq 'cInf') { , @('FxvadDriver', 'cInf') } else { , $_ } })
    Assert-Throws { Assert-MsiPayload 'fixture.msi' (ConvertTo-MsiPayload (New-Tables $goodFiles $features)) $goodExpected } 'T-B2:' 'in the feature FxvadDriver, not CrossFX'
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
    $binaries = @('Wix4UtilCA_X64', 'WixUI_Bmp_Banner', 'CrossFxMsiActions')
    $actions = @('ForgetAutostart', 'ForgetLocalFiles', 'FxvadRemove', 'FxvadForgetOutcome',
        'ApoRunInit', 'ApoRegister', 'ApoRegisterRollback', 'ApoUnhook', 'ApoRestartCheck',
        'ApoCommandLine', 'ApoOffer', 'ApoAnswer', 'ApoDecide', 'ApoRemove')
    $regLocator = @()
    $upgrade = @()
    $conditions = @()
    # The APO's item, the same in every form; WixUI's own events beside the package's.
    $register = 'ApoStep = "register" AND NOT REMOVE~="ALL" AND WIX_NATIVE_MACHINE <> 43620'
    $change = 'NOT Installed OR WixUI_InstallMode = "Change"'
    $uiSequence = @(
        , @('MigrateFeatureStates', '', '1200')
        , @('ApoCommandLine', '', '1202')
    )
    $executeSequence = @(
        , @('MigrateFeatureStates', '', '1200')
        , @('ApoDecide', 'NOT REMOVE~="ALL"', '1202')
        , @('InstallValidate', '', '1400')
        , @('ApoRunInit', $register, '1499')
        , @('ApoRegisterRollback', "$register AND APORUNID", '6596')
        , @('ApoRegister', $register, '6597')
        , @('ApoRemove', 'ApoStep = "remove" AND NOT REMOVE~="ALL" AND WIX_NATIVE_MACHINE <> 43620', '6599')
    )
    $targets = @{
        'SetApoRegister' = '"[INSTALLFOLDER]crossfx-apo-setup.exe" register --from-installer --run-start=[APORUNSTART] --record-id [APORUNID][ApoSwitch]'
        'SetApoRemove' = '"[INSTALLFOLDER]crossfx-apo-setup.exe" remove --render-only --restart-audio'
    }
    $events = @(
        , @('CustomizeDlg', 'Next', 'NewDialog', 'VerifyReadyDlg', '1', '1')
        , @('CustomizeDlg', 'Next', 'DoAction', 'ApoOffer', '1', '10')
        , @('CustomizeDlg', 'Next', 'NewDialog', 'ApoDlg', '1', '11')
        , @('ApoDlg', 'Next', 'DoAction', 'ApoAnswer', '1', '1')
        , @('ApoDlg', 'Next', 'NewDialog', 'VerifyReadyDlg', '1', '2')
        , @('ApoDlg', 'Back', 'NewDialog', 'CustomizeDlg', '1', '1')
        , @('VerifyReadyDlg', 'Back', 'NewDialog', 'CustomizeDlg', $change, '1')
        , @('VerifyReadyDlg', 'Back', 'NewDialog', 'ApoDlg', $change, '12')
    )
    if ($Driver) {
        $actions += @('FxvadRunInit', 'FxvadInstall', 'FxvadInstallRollback', 'FxvadRestartCheck',
            'FxvadOutcomeEnsure', 'FxvadDeclineNote', 'FxvadDeclinedState')
        $regLocator = @(
            , @('FxvadDeclinedValue', '2', 'SOFTWARE\CrossFX', 'FxvadDeclined', '18')
        )
        $upgrade = @(
            , @('513', 'WIX_UPGRADE_DETECTED')
        )
        $conditions = @(
            , @('FxvadDriver', '0', 'NOT Installed AND (FXSOUNDINSTALLED OR MsiNTProductType <> 1 OR WIX_NATIVE_MACHINE = 43620 OR (FXVADDECLINED = "#1" AND WIX_UPGRADE_DETECTED))')
            , @('FxvadDriver', '101', 'UILevel < 5 AND NOT (NOT Installed AND (FXSOUNDINSTALLED OR MsiNTProductType <> 1 OR WIX_NATIVE_MACHINE = 43620 OR (FXVADDECLINED = "#1" AND WIX_UPGRADE_DETECTED)))')
        )
        $uiSequence += @(
            , @('FxvadDeclinedState', 'WIX_UPGRADE_DETECTED AND NOT FXVADDECLINEDHANDLED', '1201')
        )
        $executeSequence += @(
            , @('FxvadDeclinedState', 'WIX_UPGRADE_DETECTED AND NOT FXVADDECLINEDHANDLED', '1201')
            , @('FxvadDeclineNote', '(NOT REMOVE OR (NOT Installed AND NOT REMOVE~="ALL")) AND NOT (&FxvadDriver=3) AND !FxvadDriver=2 AND NOT FXSOUNDINSTALLED AND WIX_NATIVE_MACHINE <> 43620 AND MsiNTProductType = 1', '6586')
        )
        $targets += @{
            'FxvadDeclinedState' = 'FxvadDeclinedState'
            'FxvadDeclineNote' = 'FxvadDeclineNote'
            'SetFxvadRemove' = '"[System64Folder]cmd.exe" /d /s /v:on /c "for %h in ("[INSTALLFOLDER]crossfx-driver-setup.exe") do @(%h remove --dry-run & set e=!errorlevel!& if !e!==0 (%h remove) else if !e!==3 (%h remove) else if !e!==4 (%h forget) else if !e!==15 (%h forget))"'
            'SetFxvadForgetOutcome' = '"[System64Folder]cmd.exe" /d /s /c "for %v in (FxvadOutcome FxvadOutcomeTime FxvadDeclined) do @[System64Folder]reg.exe delete HKLM\SOFTWARE\CrossFX /v %v /f /reg:64"'
        }
    }
    if ($Ci) {
        $actions += @('CiFailAfterFxvadInstall', 'CiHideFxvadHelper')
    }
    return @{
        Payload = ConvertTo-MsiPayload (New-Tables $files $features)
        Features = @('CrossFX', 'ApoEffect') + $(if ($Driver) { @('FxvadDriver') } else { @() })
        FeatureRows = @(
            , @('CrossFX', '1', '1')
            , @('ApoEffect', '0', '101')
        )
        Events = $events
        ControlConditions = @(
            , @('ApoDlg', 'Install', 'Enable', 'ApoOffered')
            , @('ApoDlg', 'Install', 'Disable', 'NOT ApoOffered')
        )
        SecureProperties = @('APOCHOICE', 'FXVADRECORD')
        Binaries = $binaries
        Actions = $actions
        Bundled = @($(if ($Driver) { '#1' } else { '#0' }))
        Targets = $targets
        RegLocator = $regLocator
        Upgrade = $upgrade
        Conditions = $conditions
        InstallUISequence = $uiSequence
        InstallExecuteSequence = $executeSequence
    }
}
$noDriverExpected = @{}
foreach ($k in $goodExpected.Keys) { if ($goodExpected[$k] -eq 'CrossFX' -and -not $k.StartsWith('drivers\fxvad\x64\')) { $noDriverExpected[$k] = 'CrossFX' } }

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
Test-Case 'T-B4m: every form carries the custom-action DLL' {
    $facts = New-Facts
    $facts.Binaries = @($facts.Binaries | Where-Object { $_ -ne 'CrossFxMsiActions' })
    Assert-Throws { Assert-MsiForm 'nodriver.msi' $facts $noDriverExpected } 'T-B4m:' 'lacks crossfx_msi_actions.dll'
}
Test-Case 'T-B4m: FxvadBundled other than the form''s fails' {
    $facts = New-Facts -Driver
    $facts.Bundled = @('#0')
    Assert-Throws { Assert-MsiForm 'driver.msi' $facts $goodExpected -WithDriver } 'T-B4m:' 'FxvadBundled'
}
Test-Case 'T-B2: the driver feature in a .msi without the driver fails' {
    $facts = New-Facts
    $facts.Features = @('CrossFX', 'ApoEffect', 'FxvadDriver')
    Assert-Throws { Assert-MsiForm 'nodriver.msi' $facts $noDriverExpected } 'T-B2:' 'features'
}
Test-Case 'T-B7: every x64 form carries the APO files and actions, and no old action name is accepted' {
    foreach ($missing in @('ApoRunInit', 'ApoRegister', 'ApoRegisterRollback', 'ApoUnhook', 'ApoRestartCheck')) {
        $facts = New-Facts -Driver
        $facts.Actions = @($facts.Actions | Where-Object { $_ -ne $missing })
        Assert-Throws { Assert-MsiForm 'driver.msi' $facts $goodExpected -WithDriver } 'T-B7:' $missing
    }
    foreach ($old in @('ApoInstall', 'CrossFxApo', 'FxvadApoStep', 'APOREGISTER')) {
        $facts = New-Facts -Driver
        $facts.Actions = @($facts.Actions) + $old
        Assert-Throws { Assert-MsiForm 'driver.msi' $facts $goodExpected -WithDriver } 'T-B7:' $old
    }
    $expected = $goodExpected.Clone()
    $expected.Remove('crossfx_apo.dll.new')
    Assert-Throws { Assert-MsiForm 'driver.msi' (New-Facts -Driver) $expected -WithDriver } 'T-B7:' 'crossfx_apo.dll.new'
    $expected = $goodExpected.Clone()
    $expected.Remove('crossfx-apo-setup.exe')
    Assert-Throws { Assert-MsiForm 'driver.msi' (New-Facts -Driver) $expected -WithDriver } 'T-B7:' 'crossfx-apo-setup.exe'
}
Test-Case 'T-B7: no false alarm on words that only hold the letters' {
    $facts = New-Facts -Driver
    $facts.Actions = @($facts.Actions) + @('WixCloseApplications', 'Vapour', 'SetApostrophe2')
    Assert-MsiForm 'driver.msi' $facts $goodExpected -WithDriver
}

# ---- T-APO: the APO's item in the .msi ----

Test-Case 'T-APO: the item passes in both forms' {
    Assert-MsiApoItem 'driver.msi' (New-Facts -Driver)
    Assert-MsiApoItem 'nodriver.msi' (New-Facts)
}
Test-Case 'T-APO: a missing action, a shown or conditional feature or an unhanded choice fails' {
    foreach ($missing in @('ApoCommandLine', 'ApoOffer', 'ApoAnswer', 'ApoDecide', 'ApoRemove')) {
        $facts = New-Facts
        $facts.Actions = @($facts.Actions | Where-Object { $_ -ne $missing })
        Assert-Throws { Assert-MsiForm 'nodriver.msi' $facts $noDriverExpected } 'T-APO:' $missing
    }
    foreach ($row in @(@('ApoEffect', '4', '101'), @('ApoEffect', '0', '1'))) {
        $facts = New-Facts
        $facts.FeatureRows = @(, $row)
        Assert-Throws { Assert-MsiApoItem 'nodriver.msi' $facts } 'T-APO:' 'not hidden at level 101'
    }
    $facts = New-Facts
    $facts.Conditions = @(, @('ApoEffect', '0', 'WINDOWSBUILD < 22000'))
    Assert-Throws { Assert-MsiApoItem 'nodriver.msi' $facts } 'T-APO:' 'condition of the package''s own'
    $facts = New-Facts
    $facts.SecureProperties = @('FXVADRECORD')
    Assert-Throws { Assert-MsiApoItem 'nodriver.msi' $facts } 'T-APO:' 'APOCHOICE'
}
Test-Case 'T-APO: a choice taken too late, or steps that do not follow it, fail' {
    foreach ($place in @('1100', '1450')) {
        $facts = New-Facts
        $facts.InstallExecuteSequence = @($facts.InstallExecuteSequence | ForEach-Object { if ($_[0] -eq 'ApoDecide') { , @($_[0], $_[1], $place) } else { , $_ } })
        Assert-Throws { Assert-MsiApoItem 'nodriver.msi' $facts } 'T-APO:' 'ApoDecide is not between'
    }
    $facts = New-Facts
    $facts.InstallExecuteSequence = @($facts.InstallExecuteSequence | ForEach-Object { if ($_[0] -eq 'ApoRegister') { , @($_[0], 'NOT REMOVE AND WIX_NATIVE_MACHINE <> 43620', $_[2]) } else { , $_ } })
    Assert-Throws { Assert-MsiApoItem 'nodriver.msi' $facts } 'T-APO:' 'runs ApoRegister on'
    foreach ($line in @('SetApoRegister', 'SetApoRemove')) {
        $facts = New-Facts
        $facts.Targets = $facts.Targets.Clone()
        $facts.Targets[$line] = '"[INSTALLFOLDER]crossfx-apo-setup.exe" register --from-installer --record-id [APORUNID]'
        Assert-Throws { Assert-MsiApoItem 'nodriver.msi' $facts } 'T-APO:' $line
    }
}
Test-Case 'T-APO: a page that is passed by, asks nothing or is not greyed fails' {
    $facts = New-Facts
    $facts.Events = @($facts.Events | Where-Object { $_[3] -ne 'ApoDlg' -or $_[0] -ne 'CustomizeDlg' })
    Assert-Throws { Assert-MsiApoItem 'nodriver.msi' $facts } 'T-APO:' 'CustomizeDlg Next leads to ''VerifyReadyDlg'''
    foreach ($action in @('ApoOffer', 'ApoAnswer')) {
        $facts = New-Facts
        $facts.Events = @($facts.Events | ForEach-Object { if ($_[3] -eq $action) { , @($_[0], $_[1], $_[2], $_[3], $_[4], '99') } else { , $_ } })
        Assert-Throws { Assert-MsiApoItem 'nodriver.msi' $facts } 'T-APO:' "does not run $action before"
    }
    $facts = New-Facts
    $facts.ControlConditions = @(, @('ApoDlg', 'Install', 'Enable', 'ApoOffered'))
    Assert-Throws { Assert-MsiApoItem 'nodriver.msi' $facts } 'T-APO:' 'no Disable condition'
}

# ---- T-DRV: the driver-decline marker, feature migration and exit 15 in the .msi ----

Test-Case 'T-DRV: the driver form passes the decline marker, state action and uninstaller lines' {
    Assert-MsiDriverDecline 'driver.msi' (New-Facts -Driver)
}
Test-Case 'T-DRV: an Upgrade row without feature migration fails' {
    $facts = New-Facts -Driver
    $facts.Upgrade = @(, @('1', 'WIX_UPGRADE_DETECTED'))
    Assert-Throws { Assert-MsiDriverDecline 'driver.msi' $facts } 'T-DRV:' 'migrate features'
}
Test-Case 'T-DRV: a non-raw or non-64-bit FxvadDeclined search fails' {
    $facts = New-Facts -Driver
    $facts.RegLocator = @(, @('FxvadDeclinedValue', '2', 'SOFTWARE\CrossFX', 'FxvadDeclined', '4'))
    Assert-Throws { Assert-MsiDriverDecline 'driver.msi' $facts } 'T-DRV:' 'not raw 64-bit'
}
Test-Case 'T-DRV: the old integer FXVADDECLINED condition fails' {
    $facts = New-Facts -Driver
    $facts.Conditions = @(
        , @('FxvadDriver', '0', 'NOT Installed AND (FXVADDECLINED = 1 AND WIX_UPGRADE_DETECTED)')
        , @('FxvadDriver', '101', 'UILevel < 5 AND NOT (NOT Installed AND (FXVADDECLINED = 1 AND WIX_UPGRADE_DETECTED))')
    )
    Assert-Throws { Assert-MsiDriverDecline 'driver.msi' $facts } 'T-DRV:' 'does not test FXVADDECLINED'
}
Test-Case 'T-DRV: missing decline custom actions fail' {
    foreach ($missing in @('FxvadDeclineNote', 'FxvadDeclinedState')) {
        $facts = New-Facts -Driver
        $facts.Actions = @($facts.Actions | Where-Object { $_ -ne $missing })
        Assert-Throws { Assert-MsiDriverDecline 'driver.msi' $facts } 'T-DRV:' "no $missing custom action"
    }
    $facts = New-Facts -Driver
    $facts.Targets = $facts.Targets.Clone()
    $facts.Targets['FxvadDeclinedState'] = 'SomeOtherEntry'
    Assert-Throws { Assert-MsiDriverDecline 'driver.msi' $facts } 'T-DRV:' 'not the FxvadDeclinedState DLL entry'
}
Test-Case 'T-DRV: FxvadDeclinedState must follow MigrateFeatureStates in both sequences' {
    $facts = New-Facts -Driver
    $facts.InstallUISequence = @(
        , @('MigrateFeatureStates', '', '1200')
        , @('FxvadDeclinedState', 'WIX_UPGRADE_DETECTED AND NOT FXVADDECLINEDHANDLED', '1199')
    )
    Assert-Throws { Assert-MsiDriverDecline 'driver.msi' $facts } 'T-DRV:' 'does not follow MigrateFeatureStates'
    $facts = New-Facts -Driver
    $facts.InstallExecuteSequence = @(
        , @('MigrateFeatureStates', '', '1200')
        , @('FxvadDeclinedState', 'WIX_UPGRADE_DETECTED AND NOT FXVADDECLINEDHANDLED', '1201')
    )
    Assert-Throws { Assert-MsiDriverDecline 'driver.msi' $facts } 'T-DRV:' 'FxvadDeclineNote rows'
}
Test-Case 'T-DRV: the old errorlevel ladder and a forget without FxvadDeclined fail' {
    $facts = New-Facts -Driver
    $facts.Targets = $facts.Targets.Clone()
    $facts.Targets['SetFxvadRemove'] = 'cmd.exe /d /s /c "for %h in (h) do @(%h remove --dry-run & if not errorlevel 5 if errorlevel 4 (%h forget))"'
    Assert-Throws { Assert-MsiDriverDecline 'driver.msi' $facts } 'T-DRV:' '/v:on'
    $facts = New-Facts -Driver
    $facts.Targets = $facts.Targets.Clone()
    $facts.Targets['SetFxvadForgetOutcome'] = 'cmd.exe /d /s /c "for %v in (FxvadOutcome FxvadOutcomeTime) do @reg.exe delete HKLM\SOFTWARE\CrossFX /v %v /f /reg:64"'
    Assert-Throws { Assert-MsiDriverDecline 'driver.msi' $facts } 'T-DRV:' 'FxvadDeclined'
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

Test-Case 'T-B7: APO file names fail where they are not allowed, other names pass' {
    foreach ($bad in @('crossfx_apo.dll', 'x\crossfx-apo-setup.exe', 'crossfx_apo.dll.new', 'crossfx_apo.dll.old')) {
        Assert-Throws { Assert-NoApoFiles 'stage' @($bad) } 'T-B7:'
    }
    Assert-NoApoFiles 'installers' @('presets\BonusPresets\Apollo.fac', 'crossfx.exe', 'LICENSE', 'happy.toml')
    Assert-NoForeignFiles 'stage' @('presets\BonusPresets\Apollo.fac', 'crossfx.exe', 'LICENSE', 'happy.toml')
    Assert-Throws { Assert-NoForeignFiles 'stage' @('fxdevcon64.exe') } 'T-B2:'
    Assert-Throws { Assert-NoForeignFiles 'stage' @('drivers/DfxInstall.exe') } 'T-B2:'
}

# ---- T-B2: the setup program's manifest ----

$innoDir = Join-Path $WorkDir 'inno'
[void](New-Item -ItemType Directory -Path $innoDir)
$innoFiles = @('crossfx.exe', 'LICENSE', 'crossfx-driver-setup.exe', 'crossfx-apo-setup.exe', 'crossfx_apo.dll') | ForEach-Object {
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
Test-Case 'T-B7: the portable .zip never carries an APO file' {
    foreach ($bad in @("$zipBase/crossfx_apo.dll", "$zipBase/crossfx_apo.dll.new", "$zipBase/crossfx_apo.dll.old", "$zipBase/crossfx-apo-setup.exe")) {
        $zip = New-Zip "apo-$([Math]::Abs($bad.GetHashCode())).zip" ($zipGood + $bad)
        Assert-Throws { Assert-LiteZip $zip $zipBase $zipStage } 'T-B7:'
    }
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
        if ($helperDelay.Count -ne 5 -or $helperDelay -notcontains 'newdev.dll' -or $helperDelay -notcontains 'wtsapi32.dll' -or $helperDelay -notcontains 'propsys.dll') { throw "read: $($helperDelay -join ', ')" }
    }
    Test-Case 'T-B6: the helper''s link flags: DependentLoadFlags 0x800, newdev.dll delay-loaded and not static' {
        if ((Get-DependentLoadFlags $HelperExe) -ne 0x800) { throw ("DependentLoadFlags 0x{0:x}" -f (Get-DependentLoadFlags $HelperExe)) }
        $delayed = @(Get-DelayLoadedDlls $HelperExe | ForEach-Object { $_.ToLowerInvariant() })
        $static = @(Get-ImportedDlls $HelperExe | ForEach-Object { $_.ToLowerInvariant() })
        foreach ($dll in @('newdev.dll', 'cfgmgr32.dll', 'msi.dll', 'wtsapi32.dll', 'propsys.dll')) {
            if ($delayed -notcontains $dll) { throw "$dll is not delay-loaded: $($delayed -join ', ')" }
            if ($static -contains $dll) { throw "$dll is a static import" }
        }
        if ($static -notcontains 'kernel32.dll') { throw "no kernel32.dll among $($static -join ', ')" }
    }
    # This helper is `cargo test`'s, whose C runtime is a DLL; everything else it imports, the
    # shipped one does. So a call of a DLL that is no KnownDLL fails here, before the installers.
    Test-Case 'T-B6: nothing but the C runtime is imported statically beyond the allowed DLLs' {
        $runtime = @(Get-RuntimeImports $HelperExe | ForEach-Object { $_.ToLowerInvariant() })
        $static = @(Get-ImportedDlls $HelperExe | ForEach-Object { $_.ToLowerInvariant() })
        $stray = @(Get-StrayImports $static | Where-Object { $runtime -notcontains $_ })
        if ($stray.Count -gt 0) { throw "$($stray -join ', ') of $($static -join ', ')" }
        if (@(Get-StrayImports @('kernel32.dll', 'propsys.dll')) -join ',' -ne 'propsys.dll') { throw 'propsys.dll is let through' }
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
    Assert-Throws { Get-ManifestBundle $m } '' 'top-level bundle'
    # The cases packaging/test-check-release-assets.sh holds manifest-bundle.sh to as well (pa3):
    # a comment after the value, no spaces, two lines, a value other than true or false.
    foreach ($case in @(@("bundle = true  # gate passed 2026-12-08", $true), @("  bundle=false", $false), @("bundle = true#x", $true))) {
        [System.IO.File]::WriteAllText($m, "schema = 1`n$($case[0])`n[source]`ntag = 1`n")
        if ((Get-ManifestBundle $m) -ne $case[1]) { throw "$($case[0]) read wrong" }
    }
    foreach ($bad in @("bundle = true`nbundle = false", "bundle = yes", "bundle = 'true'", "bundle = true x")) {
        [System.IO.File]::WriteAllText($m, "schema = 1`n$bad`n[source]`n")
        Assert-Throws { Get-ManifestBundle $m } '' 'bundle'
    }
    # The repository's manifest is readable (its value is the release gate's business, T-U1).
    [void](Get-ManifestBundle (Join-Path $here 'fxvad\manifest.toml'))
}


# ---- T-B3, T-B9: the .msi's administrative image ----

# The Directory table WiX writes for crossfx.wxs (read from a build): ProgramFiles64Folder's
# source name is PFiles64, so CrossFX's folder is PFiles64\CrossFX in an image.
$wixDirectories = @(
    , @('TARGETDIR', '', 'SourceDir')
    , @('ProgramFiles64Folder', 'TARGETDIR', 'PFiles64')
    , @('INSTALLFOLDER', 'ProgramFiles64Folder', 'CrossFX')
    , @('dirPresets', 'INSTALLFOLDER', 'presets')
    , @('dirFactsoft', 'dirPresets', 'Factsoft')
    , @('FxvadParentFolder', 'INSTALLFOLDER', 'drivers')
    , @('FxvadFolder', 'FxvadParentFolder', 'fxvad')
    , @('FxvadPackageFolder', 'FxvadFolder', 'x64')
    , @('LocalAppDataFolder', 'TARGETDIR', 'LocalApp')
    , @('NotificationIconFolder', 'LocalAppDataFolder', 'CrossFX')
    , @('ProgramMenuFolder', 'TARGETDIR', 'PMenu')
)

Test-Case 'T-B3: CrossFX''s folder in an image is the source names up to TARGETDIR' {
    $f = Get-MsiImageFolder $wixDirectories
    if ($f -ne 'PFiles64\CrossFX') { throw "got '$f'" }
    # "." adds no folder, a source half wins over the target half, the long name over the short.
    $rows = @(@('TARGETDIR', '', 'SourceDir'), @('P', 'TARGETDIR', '.'), @('INSTALLFOLDER', 'P', 'crossfx|CrossFX:cfx|CrossSrc'))
    $f = Get-MsiImageFolder $rows
    if ($f -ne 'CrossSrc') { throw "got '$f'" }
    $f = Get-MsiImageFolder $directories
    if ($f -ne 'CrossFX') { throw "got '$f'" }
}
Test-Case 'T-B3: a Directory table the image layout cannot be read from fails' {
    $rows = $wixDirectories + @(, @('dirOdd', 'INSTALLFOLDER', 'odd:elsewhere'))
    Assert-Throws { Get-MsiImageFolder $rows } 'T-B3:' 'source name of its own'
    Assert-Throws { Get-MsiImageFolder @($wixDirectories | Where-Object { $_[0] -ne 'ProgramFiles64Folder' }) } 'T-B3:' 'has no ProgramFiles64Folder'
    $loop = @(@('A', 'B', 'a'), @('B', 'A', 'b'))
    Assert-Throws { Get-MsiImageFolder $loop 'A' } 'T-B3:' 'loops'
}

# A made-up stage, helper and driver tree, and an image of them as msiexec /a lays one out.
$imgWork = Join-Path $WorkDir 'image'
$imgStage = Join-Path $imgWork 'stage'
$imgDriver = Join-Path $imgWork 'stage-driver'
$imgHelper = Join-Path $imgWork 'crossfx-driver-setup.exe'
$imgApoDll = Join-Path $imgWork 'crossfx_apo.dll'
$imgApoHelper = Join-Path $imgWork 'crossfx-apo-setup.exe'
$imgNotice = Join-Path $imgWork 'NOTICE.txt'
foreach ($p in @("$imgStage\presets\Factsoft", "$imgDriver\drivers\fxvad\x64")) { [void](New-Item -ItemType Directory -Path $p -Force) }
$imgFiles = @{
    "$imgStage\crossfx.exe" = 'made-up exe'; "$imgStage\LICENSE" = 'made-up licence'; "$imgStage\presets\Factsoft\1.fac" = 'made-up preset'
    "$imgDriver\drivers\fxvad\LICENSE" = 'made-up driver licence'; "$imgDriver\drivers\fxvad\license.rtf" = 'made-up rtf'
    "$imgDriver\drivers\fxvad\NOTICE.txt" = 'made-up notice'; "$imgDriver\drivers\fxvad\x64\fxvad.inf" = "made-up`r`ninf"
    "$imgDriver\drivers\fxvad\x64\fxvad.sys" = 'made-up sys'; "$imgDriver\drivers\fxvad\x64\fxvadntamd64.cat" = 'made-up cat'
    $imgHelper = 'made-up helper'; $imgApoDll = 'made-up apo dll'; $imgApoHelper = 'made-up apo helper'; $imgNotice = 'made-up notice'
}
foreach ($k in $imgFiles.Keys) { [System.IO.File]::WriteAllText($k, $imgFiles[$k]) }
function Get-ImageExpectation([switch]$Package, [switch]$NoDriver) {
    $e = @{}
    foreach ($entry in (Get-FolderFiles $imgStage).GetEnumerator()) { $e[$entry.Key] = $entry.Value.Path }
    $e['crossfx-driver-setup.exe'] = $imgHelper
    $e['crossfx_apo.dll.new'] = $imgApoDll
    $e['crossfx-apo-setup.exe'] = $imgApoHelper
    if (-not $NoDriver) {
        foreach ($entry in (Get-FolderFiles $imgDriver).GetEnumerator()) {
            if ($Package -or -not $entry.Key.StartsWith('drivers\fxvad\x64\')) { $e[$entry.Key] = $entry.Value.Path }
        }
    }
    return $e
}
# The image of $expected: <dir>\PFiles64\CrossFX\... and the administrative .msi at the top.
function New-Image([string]$name, [hashtable]$expected) {
    $dir = Join-Path $imgWork $name
    if (Test-Path -LiteralPath $dir) { Remove-Item -LiteralPath $dir -Recurse -Force }
    foreach ($key in $expected.Keys) {
        $to = Join-Path $dir "PFiles64\CrossFX\$key"
        [void](New-Item -ItemType Directory -Path (Split-Path -Parent $to) -Force)
        Copy-Item -LiteralPath $expected[$key] -Destination $to
    }
    [System.IO.File]::WriteAllText((Join-Path $dir 'crossfx-0.0.0-windows-x64.msi'), 'made-up admin package')
    return $dir
}
# The tables of a .msi that installs $expected's files (all in CrossFX since 1.2.1; the package
# files are the main feature's whether or not the driver itself is chosen).
function New-ImageTables([hashtable]$expected) {
    $dirFor = @{ '' = 'INSTALLFOLDER'; 'presets\factsoft' = 'dirFactsoft'; 'drivers\fxvad' = 'FxvadFolder'; 'drivers\fxvad\x64' = 'FxvadPackageFolder' }
    $files = @()
    $features = @()
    $i = 0
    foreach ($key in $expected.Keys) {
        $folder = if ($key.Contains('\')) { $key.Substring(0, $key.LastIndexOf('\')) } else { '' }
        $files += , @("f$i", "c$i", ($key -split '\\')[-1], $dirFor[$folder])
        $features += , @('CrossFX', "c$i")
        $i++
    }
    return @{
        Directory = $wixDirectories
        Component = @($files | ForEach-Object { , @($_[1], $_[3]) })
        FeatureComponents = $features
        File = @($files | ForEach-Object { , @($_[0], $_[1], $_[2]) })
    }
}
$script:placedCalls = New-Object System.Collections.ArrayList
$recordPlaced = { param($folder, $what) [void]$script:placedCalls.Add("$what|$folder") }
$msiLeaf = 'crossfx-0.0.0-windows-x64.msi'

Test-Case 'T-B3, T-B9: an image of the stage passes, and the placed check runs on CrossFX''s folder in it' {
    $e = Get-ImageExpectation -Package
    $img = New-Image 'good' $e
    $script:placedCalls.Clear()
    Invoke-MsiImageCheck $img $msiLeaf (New-ImageTables $e) $e -Driver 'all' -noticeSource $imgNotice -CheckPlaced $recordPlaced
    if ($script:placedCalls.Count -ne 1 -or $script:placedCalls[0] -ne "all|$(Join-Path $img 'PFiles64\CrossFX')") { throw "placed check: $($script:placedCalls -join '; ')" }
}
Test-Case 'T-B3, T-B9: the licences alone, and no driver file at all, are checked as such' {
    $e = Get-ImageExpectation
    $script:placedCalls.Clear()
    Invoke-MsiImageCheck (New-Image 'licences' $e) $msiLeaf (New-ImageTables $e) $e -Driver 'licences' -noticeSource $imgNotice -CheckPlaced $recordPlaced
    if ($script:placedCalls.Count -ne 1 -or -not $script:placedCalls[0].StartsWith('licences|')) { throw "placed check: $($script:placedCalls -join '; ')" }
    $e = Get-ImageExpectation -NoDriver
    $script:placedCalls.Clear()
    Invoke-MsiImageCheck (New-Image 'nodriver' $e) $msiLeaf (New-ImageTables $e) $e -Driver 'none' -noticeSource $imgNotice -CheckPlaced $recordPlaced
    if ($script:placedCalls.Count -ne 0) { throw 'the placed check ran without driver files' }
}
Test-Case 'T-B3: a changed, missing or extra file in the image fails' {
    $e = Get-ImageExpectation -Package
    $img = New-Image 'changed' $e
    [System.IO.File]::WriteAllText((Join-Path $img 'PFiles64\CrossFX\drivers\fxvad\x64\fxvad.inf'), "made-up`ninf")
    Assert-Throws { Invoke-MsiImageCheck $img $msiLeaf (New-ImageTables $e) $e -Driver 'all' -noticeSource $imgNotice -CheckPlaced $recordPlaced } 'T-B3:' 'drivers\fxvad\x64\fxvad.inf is not the staged file'
    $img = New-Image 'missing' $e
    Remove-Item -LiteralPath (Join-Path $img 'PFiles64\CrossFX\presets\Factsoft\1.fac')
    Assert-Throws { Invoke-MsiImageCheck $img $msiLeaf (New-ImageTables $e) $e -Driver 'all' -noticeSource $imgNotice -CheckPlaced $recordPlaced } 'T-B3:' 'missing presets\factsoft\1.fac'
    $img = New-Image 'extra' $e
    [System.IO.File]::WriteAllText((Join-Path $img 'PFiles64\CrossFX\drivers\fxvad\x64\fxdevcon.exe'), 'made-up')
    Assert-Throws { Invoke-MsiImageCheck $img $msiLeaf (New-ImageTables $e) $e -Driver 'all' -noticeSource $imgNotice -CheckPlaced $recordPlaced } 'T-B3:' 'unexpected drivers\fxvad\x64\fxdevcon.exe'
    $img = New-Image 'outside' $e
    [void](New-Item -ItemType Directory -Path (Join-Path $img 'LocalApp\CrossFX'))
    [System.IO.File]::WriteAllText((Join-Path $img 'LocalApp\CrossFX\x.png'), 'made-up')
    Assert-Throws { Invoke-MsiImageCheck $img $msiLeaf (New-ImageTables $e) $e -Driver 'all' -noticeSource $imgNotice -CheckPlaced $recordPlaced } 'T-B3:' 'localapp\crossfx\x.png outside'
}
Test-Case 'T-B3: the File table must be the expected files, and the form the one asked for' {
    $e = Get-ImageExpectation -Package
    $img = New-Image 'tables' $e
    $fewer = Get-ImageExpectation
    Assert-Throws { Invoke-MsiImageCheck $img $msiLeaf (New-ImageTables $fewer) $e -Driver 'all' -noticeSource $imgNotice -CheckPlaced $recordPlaced } 'T-B3:' 'File table'
    Assert-Throws { Invoke-MsiImageCheck $img $msiLeaf (New-ImageTables $e) $e -Driver 'licences' -noticeSource $imgNotice -CheckPlaced $recordPlaced } 'T-B3:' "as 'all'"
}
Test-Case 'T-B3: NOTICE.txt other than the repository''s fails; T-B9: the placed check''s failure fails' {
    $e = Get-ImageExpectation -Package
    $img = New-Image 'notice' $e
    $other = Join-Path $imgWork 'other-notice.txt'
    [System.IO.File]::WriteAllText($other, 'another notice')
    Assert-Throws { Invoke-MsiImageCheck $img $msiLeaf (New-ImageTables $e) $e -Driver 'all' -noticeSource $other -CheckPlaced $recordPlaced } 'T-B3:' 'NOTICE.txt'
    $refuse = { param($folder, $what) throw 'T-B9: fetch-fxvad.ps1 -CheckDir rejects the made-up catalog' }
    Assert-Throws { Invoke-MsiImageCheck $img $msiLeaf (New-ImageTables $e) $e -Driver 'all' -noticeSource $imgNotice -CheckPlaced $refuse } 'T-B9:'
}
Test-Case 'T-B7: the image must carry the APO files in its expected set, and no unexpected APO copy' {
    $e = Get-ImageExpectation -Package
    $without = $e.Clone()
    $without.Remove('crossfx_apo.dll.new')
    Assert-Throws { Invoke-MsiImageCheck (New-Image 'apo-missing-expected' $e) $msiLeaf (New-ImageTables $e) $without -Driver 'all' -noticeSource $imgNotice -CheckPlaced $recordPlaced } 'T-B7:' 'crossfx_apo.dll.new'
    $img = New-Image 'apo-extra' $e
    [System.IO.File]::WriteAllText((Join-Path $img 'PFiles64\CrossFX\crossfx_apo.dll.old'), 'made-up')
    Assert-Throws { Invoke-MsiImageCheck $img $msiLeaf (New-ImageTables $e) $e -Driver 'all' -noticeSource $imgNotice -CheckPlaced $recordPlaced } 'T-B3:' 'unexpected crossfx_apo.dll.old'
}
Test-Case 'T-B3: an image named by its 8.3 path checks the same' {
    $e = Get-ImageExpectation -Package
    $img = New-Image 'short' $e
    $short = (New-Object -ComObject Scripting.FileSystemObject).GetFolder($img).ShortPath
    $script:placedCalls.Clear()
    Invoke-MsiImageCheck $short $msiLeaf (New-ImageTables $e) $e -Driver 'all' -noticeSource $imgNotice -CheckPlaced $recordPlaced
    $files = Get-FolderFiles $short
    if (-not $files.ContainsKey('pfiles64\crossfx\drivers\fxvad\x64\fxvad.inf') -or $files['pfiles64\crossfx\drivers\fxvad\x64\fxvad.inf'].Name -cne 'PFiles64\CrossFX\drivers\fxvad\x64\fxvad.inf') { throw "relative names: $(@($files.Keys) -join ', ')" }
}
Test-Case 'T-B3: msiexec /a runs on a GitHub-hosted runner only; CI takes no fixture and no licence-less .msi' {
    if (-not (Get-MsiImageRefusal -Driver 'all')) { throw 'a local image is made' }
    if (-not (Get-MsiImageRefusal -InCi -RunnerEnvironment 'self-hosted' -Driver 'all')) { throw 'a self-hosted runner makes an image' }
    if (Get-MsiImageRefusal -InCi -RunnerEnvironment 'github-hosted' -Driver 'all') { throw 'a hosted runner is refused' }
    if (Get-MsiImageRefusal -InCi -RunnerEnvironment 'github-hosted' -Driver 'licences') { throw 'a .msi with the licences is refused' }
    if (-not (Get-MsiImageRefusal -InCi -RunnerEnvironment 'github-hosted' -Driver 'none')) { throw 'a .msi without the licences passes in CI' }
    if (-not (Get-MsiImageRefusal -InCi -RunnerEnvironment 'github-hosted' -Fixture -Driver 'all')) { throw 'a fixture passes in CI' }
    if (-not (Get-MsiImageRefusal -FromImage -InCi -RunnerEnvironment 'github-hosted' -Driver 'all')) { throw '-FromImage passes in CI' }
    if (Get-MsiImageRefusal -FromImage -Driver 'none') { throw 'a local check of a made image is refused' }
}
Test-Case 'T-B3: check-msi-image.ps1 stops before anything outside CI unless -FromImage' {
    $script = Join-Path $here 'check-msi-image.ps1'
    $ErrorActionPreference = 'Continue'
    $saved = $env:GITHUB_ACTIONS
    try {
        $env:GITHUB_ACTIONS = $null
        $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $script -Msi 'none.msi' -ImageDir (Join-Path $imgWork 'never') -StageDir $imgStage -HelperFile $imgHelper -ApoDllFile $imgApoDll -ApoHelperFile $imgApoHelper 2>&1 | Out-String
        if ($LASTEXITCODE -eq 0 -or $out -notmatch 'GitHub-hosted runner only') { throw "not refused: $out" }
        if (Test-Path -LiteralPath (Join-Path $imgWork 'never')) { throw 'the refused run made the image folder' }
        $env:GITHUB_ACTIONS = 'true'
        $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $script -Msi 'none.msi' -ImageDir $imgWork -FromImage -StageDir $imgStage -HelperFile $imgHelper -ApoDllFile $imgApoDll -ApoHelperFile $imgApoHelper -DriverStageDir $imgDriver 2>&1 | Out-String
        if ($LASTEXITCODE -eq 0 -or $out -notmatch 'CI makes the administrative image itself') { throw "not refused in CI: $out" }
    } finally {
        $env:GITHUB_ACTIONS = $saved
    }
}

# ---- the build's new switches ----

Test-Case 'refusals: -UpgradeStamp is the gate''s second build, never a release''s' {
    $base = @{ Edition = 'installers'; Driver = $true; FxvadDir = 'x'; UpgradeStamp = $true }
    $try = {
        param($extra, [bool]$refused)
        $a = $base.Clone(); foreach ($k in $extra.Keys) { $a[$k] = $extra[$k] }
        $r = Get-BuildRefusal @a
        if ([bool]$r -ne $refused) { throw "$(if ($refused) { 'not refused' } else { "refused ($r)" }): $($extra | Out-String)" }
    }
    & $try @{} $false
    & $try @{ InCi = $true; EventName = 'workflow_dispatch'; RefType = 'branch' } $false
    & $try @{ ReleaseBuild = $true } $true
    & $try @{ InCi = $true; EventName = 'push'; RefType = 'tag'; Bundle = $true } $true
    & $try @{ InCi = $true; EventName = 'push'; RefType = 'branch' } $true
    & $try @{ Driver = $false } $true
    & $try @{ Edition = 'all' } $true
    & $try @{ CiVariants = $true } $true
    & $try @{ Version = '1.1.0-rc.1' } $true
    if (-not (Get-BuildRefusal -Edition 'lite' -UpgradeStamp)) { throw 'the lite edition takes -UpgradeStamp' }
}
Test-Case 'refusals: -AdminImage runs on a GitHub-hosted runner only, with fetch-fxvad.ps1''s output' {
    if (-not (Get-BuildRefusal -Edition 'installers' -FxvadDir 'x' -AdminImage 'i')) { throw 'a local build makes an image' }
    if (-not (Get-BuildRefusal -Edition 'installers' -FxvadDir 'x' -AdminImage 'i' -InCi -RunnerEnvironment 'self-hosted' -EventName 'push')) { throw 'a self-hosted runner makes an image' }
    if (-not (Get-BuildRefusal -Edition 'installers' -AdminImage 'i' -InCi -RunnerEnvironment 'github-hosted' -EventName 'push')) { throw 'an image without the licences' }
    if (-not (Get-BuildRefusal -Edition 'lite' -AdminImage 'i' -InCi -RunnerEnvironment 'github-hosted')) { throw 'the lite edition takes -AdminImage' }
    $r = Get-BuildRefusal -Edition 'installers' -FxvadDir 'x' -AdminImage 'i' -InCi -RunnerEnvironment 'github-hosted' -EventName 'push' -RefType 'branch'
    if ($r) { throw "refused on a hosted runner: $r" }
}
Test-Case 'T-B4: the second build''s setup program says what it is' {
    if ($UpgradeTestSetupDescription -cne 'CrossFX Setup (gate upgrade test, never published)') { throw $UpgradeTestSetupDescription }
    $iss = [System.IO.File]::ReadAllText((Join-Path $here 'crossfx.iss'))
    if (-not $iss.Contains("VersionInfoDescription={#AppName} Setup (gate upgrade test, never published)")) { throw 'crossfx.iss does not say it' }
}

# ---- T-B8 and the kit ----

$kitWork = Join-Path $WorkDir 'kit'
function New-Kit([string]$name) {
    $dir = Join-Path $kitWork $name
    [void](New-Item -ItemType Directory -Path $dir -Force)
    foreach ($n in @('crossfx-0.0.0-windows-x64-setup.exe', 'crossfx-0.0.0-windows-x64.msi', 'checklist-ru.md', '01-protect-kit.cmd')) {
        [System.IO.File]::WriteAllText((Join-Path $dir $n), "made-up $n")
    }
    return $dir
}
Test-Case 'T-B8: kit-sha256.txt lists every kit file once, read back' {
    $kit = New-Kit 'good'
    $sha = Write-KitHashList $kit
    $text = [System.IO.File]::ReadAllText((Join-Path $kit 'kit-sha256.txt'))
    $lines = $text.TrimEnd("`n").Split("`n")
    if ($lines.Count -ne 4 -or $text.Contains("`r") -or -not $lines[0].EndsWith('  01-protect-kit.cmd')) { throw "list: $text" }
    if ((Assert-KitHashList $kit) -ne $sha) { throw 'the list''s SHA-256 differs between writing and reading' }
}
Test-Case 'T-B8: a changed, unlisted, missing or doubled file fails' {
    $kit = New-Kit 'changed'; [void](Write-KitHashList $kit)
    [System.IO.File]::AppendAllText((Join-Path $kit 'checklist-ru.md'), 'x')
    Assert-Throws { Assert-KitHashList $kit } 'T-B8:' 'SHA-256 differs'
    $kit = New-Kit 'unlisted'; [void](Write-KitHashList $kit)
    [System.IO.File]::WriteAllText((Join-Path $kit 'extra.cmd'), 'made-up')
    Assert-Throws { Assert-KitHashList $kit } 'T-B8:' 'does not list'
    $kit = New-Kit 'gone'; [void](Write-KitHashList $kit)
    Remove-Item -LiteralPath (Join-Path $kit '01-protect-kit.cmd')
    Assert-Throws { Assert-KitHashList $kit } 'T-B8:' 'does not hold'
    $kit = New-Kit 'twice'; [void](Write-KitHashList $kit)
    $list = Join-Path $kit 'kit-sha256.txt'
    $first = [System.IO.File]::ReadAllText($list).Split("`n")[0]
    [System.IO.File]::AppendAllText($list, "$first`n")
    Assert-Throws { Assert-KitHashList $kit } 'T-B8:' 'twice'
}
Test-Case 'T-B8: a list not in sha256sum''s LF form fails' {
    $kit = New-Kit 'form'; [void](Write-KitHashList $kit)
    $list = Join-Path $kit 'kit-sha256.txt'
    $text = [System.IO.File]::ReadAllText($list)
    [System.IO.File]::WriteAllText($list, $text.Replace("`n", "`r`n"))
    Assert-Throws { Assert-KitHashList $kit } 'T-B8:' 'CR'
    [System.IO.File]::WriteAllText($list, $text, (New-Object System.Text.UTF8Encoding $true))
    Assert-Throws { Assert-KitHashList $kit } 'T-B8:' 'byte-order mark'
    [System.IO.File]::WriteAllText($list, $text.ToUpperInvariant())
    Assert-Throws { Assert-KitHashList $kit } 'T-B8:' 'form'
    [System.IO.File]::WriteAllText($list, $text + "$('0' * 64)  ../outside.cmd`n")
    Assert-Throws { Assert-KitHashList $kit } 'T-B8:' 'outside the kit'
    [System.IO.File]::WriteAllText($list, $text + "$('0' * 64)  kit-sha256.txt`n")
    Assert-Throws { Assert-KitHashList $kit } 'T-B8:' 'itself'
    Remove-Item -LiteralPath $list
    Assert-Throws { Assert-KitHashList $kit } 'T-B8:' 'no kit-sha256.txt'
}
Test-Case 'T-B7: the kit''s names' {
    $kit = New-Kit 'names'
    foreach ($n in @('crossfx-0.0.0-crashtest-windows-x64-setup.exe', 'crossfx-0.0.1-upgradetest-windows-x64-setup.exe', 'crossfx-0.0.1-upgradetest-windows-x64.msi', 'fxsound-driver-v14.1.0.0-source.zip')) {
        [System.IO.File]::WriteAllText((Join-Path $kit $n), 'made-up')
    }
    Assert-KitNames $kit
    foreach ($bad in @('crossfx_apo.dll', 'crossfx-apo-setup.exe', 'DfxSetupDrv.exe', 'crossfx-0.0.0-crashtest-windows-x64.msi', 'crashtest-notes.txt', 'upgradetest.cmd')) {
        $p = Join-Path $kit $bad
        [System.IO.File]::WriteAllText($p, 'made-up')
        try {
            Assert-Throws { Assert-KitNames $kit } '' ''
        } finally {
            Remove-Item -LiteralPath $p
        }
    }
    [void](New-Item -ItemType Directory -Path (Join-Path $kit 'sub'))
    Assert-Throws { Assert-KitNames $kit } '' 'flat'
}
Test-Case 'the kit: refusals, sidecar sums, the source archive''s name, the step files' {
    if (-not (Get-KitRefusal -ReleaseBuild -OutDir (Join-Path $kitWork 'r') -Root $root)) { throw 'a release build assembles a kit' }
    if (-not (Get-KitRefusal -InCi -OutDir (Join-Path $kitWork 'r') -Root $root)) { throw 'CI assembles a kit without the crash-test setup' }
    if (-not (Get-KitRefusal -InCi -CrashTestSetup 'c' -OutDir (Join-Path $root 'target\kit') -Root $root)) { throw 'CI puts the kit in the repository' }
    if (-not (Get-KitRefusal -OutDir (Join-Path $kitWork 'good') -Root $root)) { throw 'a non-empty -OutDir is taken' }
    if (Get-KitRefusal -OutDir (Join-Path $kitWork 'new') -Root $root) { throw 'a local kit is refused' }
    $f = Join-Path $kitWork 'crossfx-0.0.0-windows-x64.msi'
    [System.IO.File]::WriteAllText($f, 'made-up')
    [System.IO.File]::WriteAllText("$f.sha256", "$(Get-FileSha256 $f)  crossfx-0.0.0-windows-x64.msi`n")
    Assert-SidecarSha256 $f
    [System.IO.File]::WriteAllText("$f.sha256", "$('0' * 64)  crossfx-0.0.0-windows-x64.msi`n")
    Assert-Throws { Assert-SidecarSha256 $f } '' 'not the file'
    if ((Get-ManifestSourceArchive (Join-Path $here 'fxvad\manifest.toml')) -cne 'fxsound-driver-v14.1.0.0-source.zip') { throw 'the repository manifest''s archive' }
    $steps = Join-Path $kitWork 'steps'
    [void](New-Item -ItemType Directory -Path $steps)
    foreach ($n in @('FOLDER.txt', 'checklist-ru.md', '01-protect-kit.cmd')) { [System.IO.File]::WriteAllText((Join-Path $steps $n), 'made-up') }
    $got = @(Get-KitStepFiles $steps | ForEach-Object { Split-Path -Leaf $_ })
    if (($got -join ',') -ne '01-protect-kit.cmd,checklist-ru.md') { throw "step files: $($got -join ',')" }
    foreach ($bad in @('tool.exe', 'driver.inf', 'x.zip', 'crashtest.txt')) {
        $p = Join-Path $steps $bad
        [System.IO.File]::WriteAllText($p, 'made-up')
        try { Assert-Throws { Get-KitStepFiles $steps } '' $bad } finally { Remove-Item -LiteralPath $p }
    }
    # A .ps1 or .cmd that is not ASCII (W9: PowerShell 5.1 and cmd.exe read them in code pages).
    foreach ($bad in @('step.ps1', 'step.cmd')) {
        $p = Join-Path $steps $bad
        [System.IO.File]::WriteAllText($p, "rem $([char]0x0448)", (New-Object System.Text.UTF8Encoding $false))
        try { Assert-Throws { Get-KitStepFiles $steps } '' 'not ASCII' } finally { Remove-Item -LiteralPath $p }
    }
    # The repository's own folder: W9's step files, all of them allowed (test-gate-kit.ps1 holds
    # their form).
    $own = @(Get-KitStepFiles (Join-Path $here 'gate-kit') | ForEach-Object { Split-Path -Leaf $_ })
    foreach ($name in @('01-protect-kit.cmd', '00-precheck.cmd', 'B6-delete-leftover.cmd', '99-remove-kit.cmd', 'kit-step.ps1', 'kit-common.ps1')) {
        if ($own -notcontains $name) { throw "the kit's own folder has no $name" }
    }
}
function New-UpgradeFacts([string]$version, [string]$numeric, [switch]$Second) {
    return @{
        Version = $version
        Description = $(if ($Second) { $UpgradeTestSetupDescription } else { 'CrossFX Setup' })
        FileVersion = "$numeric.0"
        ProductVersion = $numeric
        Features = @('CrossFX', 'FxvadDriver')
        MsiFiles = @('crossfx.exe', 'drivers\fxvad\x64\fxvad.sys')
        InnoFiles = @("crossfx.exe|$('a' * 64)", "fxvad.sys|$('b' * 64)")
    }
}
Test-Case 'T-M10''s second build: the same files, a higher version, both with the driver' {
    $gate = New-UpgradeFacts '1.1.0' '1.1.0'
    Assert-UpgradeFacts $gate (New-UpgradeFacts '1.1.1-upgradetest' '1.1.1' -Second)
    $bad = New-UpgradeFacts '1.1.1-upgradetest' '1.1.1' -Second
    $bad.InnoFiles = @("crossfx.exe|$('c' * 64)", "fxvad.sys|$('b' * 64)")
    Assert-Throws { Assert-UpgradeFacts $gate $bad } '' 'same commit'
    $bad = New-UpgradeFacts '1.1.1-upgradetest' '1.1.0' -Second
    Assert-Throws { Assert-UpgradeFacts $gate $bad } '' 'not above'
    $bad = New-UpgradeFacts '1.1.1-upgradetest' '1.1.1'
    Assert-Throws { Assert-UpgradeFacts $gate $bad } 'T-B4:' 'second build'
    $bad = New-UpgradeFacts '1.1.1' '1.1.1' -Second
    Assert-Throws { Assert-UpgradeFacts $gate $bad } '' 'upgradetest'
    $bad = New-UpgradeFacts '1.1.1-upgradetest' '1.1.1' -Second
    $bad.Features = @('CrossFX')
    Assert-Throws { Assert-UpgradeFacts $gate $bad } '' 'no driver'
    $bad = New-UpgradeFacts '1.1.1-upgradetest' '1.1.1' -Second
    $bad.MsiFiles = @('crossfx.exe')
    Assert-Throws { Assert-UpgradeFacts $gate $bad } '' 'install the gate'
}

# ---- T-B10 and the crash-test build (section 4.8; the owner's DR-6 (b)) ----

$crashWork = Join-Path $WorkDir 'crash'
[void](New-Item -ItemType Directory -Path $crashWork)
# Made-up files with the marker's bytes in them (payload-checks.ps1's $CrashTestMarker).
$markerAscii = [System.Text.Encoding]::ASCII.GetBytes($CrashTestMarker)
$markerUtf16 = [System.Text.Encoding]::Unicode.GetBytes($CrashTestMarker)
function New-Bytes([byte[]]$inner) {
    return [byte[]](@([byte]0x4D, [byte]0x5A, [byte]0x00, [byte]0xFF) + @($inner) + @([byte]0x00, [byte]0x01))
}
Test-Case 'T-B10: the marker is found as ASCII and as UTF-16LE, and nothing else is' {
    if ($CrashTestMarker -cne ('CROSSFX_' + 'CRASH_TEST_BUILD')) { throw "the marker is $CrashTestMarker" }
    if (-not (Test-CrashTestMarker (New-Bytes $markerAscii))) { throw 'ASCII missed' }
    if (-not (Test-CrashTestMarker (New-Bytes $markerUtf16))) { throw 'UTF-16LE missed' }
    foreach ($near in @('CROSSFX_CRASH_TEST_BUIL', 'crossfx_crash_test_build', 'CROSSFX CRASH TEST BUILD', 'crash-test build, not for release')) {
        if (Test-CrashTestMarker (New-Bytes ([System.Text.Encoding]::ASCII.GetBytes($near)))) { throw "false hit on $near" }
    }
    if (Test-CrashTestMarker ([byte[]]@())) { throw 'an empty file hits' }
    # High bytes stay bytes (Latin-1), so a marker after them is still found.
    $high = [byte[]](@(0..255 | ForEach-Object { [byte]$_ }) + @($markerAscii))
    if (-not (Test-CrashTestMarker $high)) { throw 'missed after high bytes' }
}
Test-Case 'T-B10: a folder, a file and a .zip with the marker fail; clean ones pass' {
    $clean = Join-Path $crashWork 'clean'
    [void](New-Item -ItemType Directory -Path (Join-Path $clean 'presets\Factsoft') -Force)
    [System.IO.File]::WriteAllBytes((Join-Path $clean 'crossfx.exe'), (New-Bytes ([System.Text.Encoding]::ASCII.GetBytes('crossfx 0.0.0'))))
    [System.IO.File]::WriteAllText((Join-Path $clean 'presets\Factsoft\1.fac'), 'made-up')
    $helperFile = Join-Path $crashWork 'helper.exe'
    [System.IO.File]::WriteAllBytes($helperFile, (New-Bytes @()))
    Assert-NoCrashTestMarker 'made-up' @($clean, $helperFile)
    $dirty = Join-Path $crashWork 'dirty'
    Copy-Item -LiteralPath $clean -Destination $dirty -Recurse
    [System.IO.File]::WriteAllBytes((Join-Path $dirty 'presets\Factsoft\1.fac'), (New-Bytes $markerUtf16))
    Assert-Throws { Assert-NoCrashTestMarker 'made-up' @($dirty) } 'T-B10:' '1.fac'
    [System.IO.File]::WriteAllBytes($helperFile, (New-Bytes $markerAscii))
    Assert-Throws { Assert-NoCrashTestMarker 'made-up' @($clean, $helperFile) } 'T-B10:' 'helper.exe'
    Assert-Throws { Assert-NoCrashTestMarker 'made-up' @((Join-Path $crashWork 'none')) } 'T-B10:' 'does not exist'
    # The same folders by their 8.3 paths (CI's runners: C:\Users\RUNNER~1\...).
    $fso = New-Object -ComObject Scripting.FileSystemObject
    Assert-Throws { Assert-NoCrashTestMarker 'made-up' @($fso.GetFolder($dirty).ShortPath) } 'T-B10:' '1.fac'
    Assert-NoCrashTestMarker 'made-up' @($fso.GetFolder($clean).ShortPath)
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $cleanZip = Join-Path $crashWork 'clean.zip'
    [System.IO.Compression.ZipFile]::CreateFromDirectory($clean, $cleanZip)
    Assert-NoCrashTestMarkerInZip $cleanZip
    $dirtyZip = Join-Path $crashWork 'dirty.zip'
    [System.IO.Compression.ZipFile]::CreateFromDirectory($dirty, $dirtyZip)
    Assert-Throws { Assert-NoCrashTestMarkerInZip $dirtyZip } 'T-B10:' '1.fac'
}
Test-Case 'T-B10: the crash-test build''s crossfx.exe must carry the marker, and nothing else of it' {
    $stageDir = Join-Path $crashWork 'crash-stage'
    [void](New-Item -ItemType Directory -Path $stageDir)
    $exe = Join-Path $stageDir 'crossfx.exe'
    $readme = Join-Path $stageDir 'README.txt'
    [System.IO.File]::WriteAllText($readme, 'made-up')
    [System.IO.File]::WriteAllBytes($exe, (New-Bytes $markerAscii))
    Assert-CrashTestBinary $exe @($readme)
    [System.IO.File]::WriteAllBytes($exe, (New-Bytes @()))
    Assert-Throws { Assert-CrashTestBinary $exe @($readme) } 'T-B10:' 'holds no'
    [System.IO.File]::WriteAllBytes($exe, (New-Bytes $markerAscii))
    [System.IO.File]::WriteAllBytes($readme, (New-Bytes $markerUtf16))
    Assert-Throws { Assert-CrashTestBinary $exe @($readme) } 'T-B10:' 'only crossfx.exe'
}
Test-Case 'refusals: -CrashTest is the gate''s kit''s, never a release''s' {
    $base = @{ Edition = 'installers'; Driver = $true; FxvadDir = 'x'; CrashTest = $true }
    $try = {
        param($extra, [bool]$refused, [string]$part = '')
        $a = $base.Clone(); foreach ($k in $extra.Keys) { $a[$k] = $extra[$k] }
        $r = Get-BuildRefusal @a
        if ([bool]$r -ne $refused) { throw "$(if ($refused) { 'not refused' } else { "refused ($r)" }): $($extra | Out-String)" }
        if ($part -and $r.IndexOf($part, [System.StringComparison]::Ordinal) -lt 0) { throw "expected '$part' in: $r" }
    }
    & $try @{} $false
    & $try @{ InCi = $true; EventName = 'workflow_dispatch'; RefType = 'branch' } $false
    & $try @{ ReleaseBuild = $true } $true 'CROSSFX_RELEASE_BUILD=1'
    # The release refusal comes first, whatever else is wrong.
    & $try @{ ReleaseBuild = $true; Edition = 'lite'; Driver = $false; FxvadDir = '' } $true 'CROSSFX_RELEASE_BUILD=1'
    & $try @{ ReleaseBuild = $true; InCi = $true; EventName = 'push'; RefType = 'tag'; Bundle = $true } $true 'CROSSFX_RELEASE_BUILD=1'
    & $try @{ InCi = $true; EventName = 'push'; RefType = 'tag'; Bundle = $true } $true 'workflow_dispatch'
    & $try @{ InCi = $true; EventName = 'push'; RefType = 'branch' } $true
    & $try @{ InCi = $true; EventName = 'pull_request'; RefType = 'branch' } $true
    & $try @{ Driver = $false } $true
    & $try @{ Edition = 'all' } $true
    & $try @{ Edition = 'lite' } $true
    & $try @{ Binary = 'target\release\crossfx.exe' } $true
    & $try @{ Version = '1.1.0-rc.1' } $true
    & $try @{ CiVariants = $true } $true
    & $try @{ AdminImage = 'i' } $true
    & $try @{ UpgradeStamp = $true } $true
}
Test-Case 'refusals: build-windows.ps1 -CrashTest stops before building under CROSSFX_RELEASE_BUILD=1' {
    $build = Join-Path $here 'build-windows.ps1'
    $ErrorActionPreference = 'Continue'
    $saved = $env:CROSSFX_RELEASE_BUILD
    try {
        $env:CROSSFX_RELEASE_BUILD = '1'
        $out = & powershell -NoProfile -ExecutionPolicy Bypass -File $build -Edition installers -Driver -FxvadDir $WorkDir -CrashTest 2>&1 | Out-String
        if ($LASTEXITCODE -eq 0) { throw 'build-windows.ps1 -CrashTest did not fail in a release build' }
        if ($out -notmatch 'CROSSFX_RELEASE_BUILD=1') { throw "not the release refusal: $out" }
        if ($out -match '==> cargo build|Staging') { throw "build-windows.ps1 -CrashTest started building: $out" }
    } finally {
        $env:CROSSFX_RELEASE_BUILD = $saved
    }
}
Test-Case 'T-B4: the crash-test setup program says what it is, within Inno''s 60 characters' {
    if ($CrashTestSetupDescription -cne 'CrossFX Setup (crash-test build, never published)') { throw $CrashTestSetupDescription }
    if ($CrashTestSetupDescription.Length -gt 60) { throw "$($CrashTestSetupDescription.Length) characters" }
    $iss = [System.IO.File]::ReadAllText((Join-Path $here 'crossfx.iss')).Replace("`r`n", "`n")
    if (-not $iss.Contains("#elif defined(CrashTestBuild)`nVersionInfoDescription={#AppName} Setup (crash-test build, never published)")) { throw 'crossfx.iss does not say it' }
}
function New-SetupFacts([string]$version, [string]$exeSha, [switch]$Crash) {
    return @{
        Version = $version
        Description = $(if ($Crash) { $CrashTestSetupDescription } else { 'CrossFX Setup' })
        InnoFiles = @("crossfx-driver-setup.exe|$('d' * 64)", "crossfx.exe|$exeSha", "fxvad.sys|$('b' * 64)", "readme.txt|$('e' * 64)")
    }
}
Test-Case 'T-M8a''s crash-test build: the gate''s commit, its own crossfx.exe, the driver' {
    $gate = New-SetupFacts '1.1.0' ('a' * 64)
    Assert-CrashTestFacts $gate (New-SetupFacts '1.1.0-crashtest' ('c' * 64) -Crash)
    Assert-Throws { Assert-CrashTestFacts $gate (New-SetupFacts '1.1.1-crashtest' ('c' * 64) -Crash) } '' 'one commit'
    Assert-Throws { Assert-CrashTestFacts $gate (New-SetupFacts '1.1.0' ('c' * 64) -Crash) } '' 'one commit'
    Assert-Throws { Assert-CrashTestFacts $gate (New-SetupFacts '1.1.0-crashtest' ('c' * 64)) } 'T-B4:' 'crash-test'
    Assert-Throws { Assert-CrashTestFacts $gate (New-SetupFacts '1.1.0-crashtest' ('a' * 64) -Crash) } '' 'gate''s crossfx.exe'
    $bad = New-SetupFacts '1.1.0-crashtest' ('c' * 64) -Crash
    $bad.InnoFiles = @($bad.InnoFiles | ForEach-Object { $_ -replace '^readme\.txt\|e+$', "readme.txt|$('f' * 64)" })
    Assert-Throws { Assert-CrashTestFacts $gate $bad } '' 'same commit'
    $bad = New-SetupFacts '1.1.0-crashtest' ('c' * 64) -Crash
    $bad.InnoFiles = @($bad.InnoFiles | Where-Object { -not $_.StartsWith('fxvad.sys|') })
    Assert-Throws { Assert-CrashTestFacts $gate $bad } '' 'no driver'
}
# ---- the commit a build and a kit are of (fix round 1 of wave 3b, pa1/pb3) ----

# A made-up repository of two commits, checked out at the first, with GITHUB_SHA naming the second:
# a workflow_dispatch run given a ref (the T-M8a repeat's kit, R4-2) builds the checked-out commit,
# and GITHUB_SHA is only where the run was started from.
function Invoke-FixtureGit([string]$dir, [string[]]$arguments) {
    $previous = $ErrorActionPreference
    $ErrorActionPreference = 'Continue'
    try {
        $out = (& git -C $dir -c user.name=fixture -c user.email=fixture@example.invalid -c commit.gpgsign=false -c core.autocrlf=false @arguments 2>&1 | Out-String).Trim()
        if ($LASTEXITCODE -ne 0) { throw "git $($arguments -join ' '): $out" }
        return $out
    } finally {
        $ErrorActionPreference = $previous
    }
}
Test-Case 'the build''s commit: the checked-out tree''s, and GITHUB_SHA apart' {
    $repo = Join-Path $WorkDir 'commit-fixture'
    [void](New-Item -ItemType Directory -Path $repo)
    [void](Invoke-FixtureGit $repo @('init', '-q'))
    [System.IO.File]::WriteAllText((Join-Path $repo 'a.txt'), 'one')
    [void](Invoke-FixtureGit $repo @('add', 'a.txt'))
    [void](Invoke-FixtureGit $repo @('commit', '-q', '-m', 'one'))
    $first = Invoke-FixtureGit $repo @('rev-parse', 'HEAD')
    [System.IO.File]::WriteAllText((Join-Path $repo 'a.txt'), 'two')
    [void](Invoke-FixtureGit $repo @('commit', '-q', '-a', '-m', 'two'))
    $second = Invoke-FixtureGit $repo @('rev-parse', 'HEAD')
    [void](Invoke-FixtureGit $repo @('checkout', '-q', '--detach', $first))
    $saved = $env:GITHUB_SHA
    try {
        $env:GITHUB_SHA = $second
        $got = Get-BuildCommit $repo
        if ($got.Commit -ne $first) { throw "the commit is $($got.Commit), not the checked-out $first" }
        if ($got.DispatchedAt -ne $second) { throw "dispatched-at is $($got.DispatchedAt), not GITHUB_SHA $second" }
        if ($first -eq $second) { throw 'the fixture''s two commits are one' }
        $env:GITHUB_SHA = ''
        $got = Get-BuildCommit $repo
        if ($got.Commit -ne $first -or $got.DispatchedAt) { throw "outside Actions: $($got.Commit) / '$($got.DispatchedAt)'" }
        # The repository itself names a commit too.
        if ((Get-BuildCommit $root).Commit -notmatch '^[0-9a-f]{40}$') { throw 'the repository''s own commit' }
    } finally {
        $env:GITHUB_SHA = $saved
    }
    $plain = Join-Path $WorkDir 'commit-fixture-not-git'
    [void](New-Item -ItemType Directory -Path $plain)
    $env:GIT_CEILING_DIRECTORIES = $WorkDir
    try {
        # In CI a tree whose commit git cannot name stops the build (the record would be worth
        # nothing); elsewhere - a release's "Source code (zip)", a git archive tarball - the commit
        # is the word 'unknown' with a warning and the build goes on (v1-1).
        Assert-Throws { Get-BuildCommit $plain -InCi } 'git cannot name the checked-out commit'
        $saved2 = $env:GITHUB_SHA
        try {
            $env:GITHUB_SHA = ''
            $all = @(Get-BuildCommit $plain 3>&1)
        } finally {
            $env:GITHUB_SHA = $saved2
        }
        $warnings = @($all | Where-Object { $_ -is [System.Management.Automation.WarningRecord] })
        $result = @($all | Where-Object { $_ -isnot [System.Management.Automation.WarningRecord] })
        if ($result.Count -ne 1 -or $result[0].Commit -cne 'unknown' -or $result[0].DispatchedAt) { throw "outside CI and outside git the commit is '$($result[0].Commit)'" }
        if ($warnings.Count -ne 1 -or $warnings[0].Message -notmatch "says 'unknown'") { throw 'no warning for the unnamed commit' }
        if ($UnknownCommit -cne 'unknown') { throw 'the word for an unnamed commit' }
    } finally {
        Remove-Item Env:\GIT_CEILING_DIRECTORIES
    }
}
Test-Case 'the build record and the kit take the commit from Get-BuildCommit, never GITHUB_SHA alone' {
    $build = [System.IO.File]::ReadAllText((Join-Path $here 'build-windows.ps1'))
    $kit = [System.IO.File]::ReadAllText((Join-Path $here 'gate-kit.ps1'))
    foreach ($text in @($build, $kit)) {
        if ($text -notmatch 'Get-BuildCommit \$root -InCi:\$inCi') { throw 'no Get-BuildCommit call that takes the CI rule (-InCi:$inCi)' }
        if ($text -match '\$env:GITHUB_SHA') { throw 'GITHUB_SHA read directly' }
    }
    if (-not $build.Contains('"sha=$($builtCommit.Commit)"') -or -not $build.Contains('"dispatched-at=$($builtCommit.DispatchedAt)"')) { throw 'the build record''s sha= and dispatched-at= lines' }
    # The run's own ref is the dispatched one, beside dispatched-at=: a bare ref= beside sha= would
    # describe another commit than sha= does (v1-4).
    if (-not $build.Contains('"dispatched-ref=$($env:GITHUB_REF)"') -or $build.Contains('"ref=$')) { throw 'the build record''s dispatched-ref= line (never a bare ref=)' }
    if (-not $kit.Contains('"commit:  $commit"') -or -not $kit.Contains('$commit = $built.Commit')) { throw 'kit-info.txt''s commit line' }
}

# ---- the helper's CI-only build (T-B4; T-C0, T-C5, T-C6; rev 2 section 6.3) ----

Test-Case 'T-B4: the packaged helper''s refusal of each CI-only flag, by name' {
    if (@($CiFlagLines).Count -ne 2) { throw 'two lines' }
    foreach ($line in $CiFlagLines) {
        if (-not $line.Arguments.StartsWith("install $($line.Flag)") -or -not $line.Arguments.EndsWith(' --dry-run')) { throw "the line '$($line.Arguments)'" }
        $usage = "`nusage: crossfx-driver-setup plan [--json]"
        if (Get-CiFlagProblem 10 "crossfx-driver-setup: install does not take $($line.Flag)$usage" $line.Flag) { throw 'the refusal by name is not taken' }
        # A CI-only build refuses the --dry-run instead: the flag was taken, the check fails.
        if (-not (Get-CiFlagProblem 10 "crossfx-driver-setup: install does not take --dry-run$usage" $line.Flag)) { throw 'a CI-only build passes' }
        if (-not (Get-CiFlagProblem 0 '' $line.Flag)) { throw 'exit 0 passes' }
        if (-not (Get-CiFlagProblem 20 "install does not take $($line.Flag)" $line.Flag)) { throw 'another exit code passes' }
    }
}
Test-Case 'T-B4: the CI-only marker is found in ASCII and UTF-16, and nowhere else' {
    $d = Join-Path $WorkDir 'ci-marker'
    [void](New-Item -ItemType Directory -Path (Join-Path $d 'tree\sub') -Force)
    [System.IO.File]::WriteAllBytes((Join-Path $d 'tree\clean.bin'), [byte[]](0, 1, 2) + [System.Text.Encoding]::ASCII.GetBytes('CROSSFX_CI_ONLY'))
    [System.IO.File]::WriteAllBytes((Join-Path $d 'tree\sub\also.bin'), [System.Text.Encoding]::ASCII.GetBytes('crossfx_ci_only_helper'))
    Assert-NoCiOnlyMarker 'a clean tree' @((Join-Path $d 'tree'))
    $ascii = Join-Path $d 'ascii.bin'
    [System.IO.File]::WriteAllBytes($ascii, [byte[]](9, 9) + [System.Text.Encoding]::ASCII.GetBytes("x $CiOnlyMarker y"))
    $utf16 = Join-Path $d 'utf16.bin'
    [System.IO.File]::WriteAllBytes($utf16, [System.Text.Encoding]::Unicode.GetBytes("($CiOnlyMarker)"))
    foreach ($file in @($ascii, $utf16)) {
        if (-not (Test-CiOnlyMarker ([System.IO.File]::ReadAllBytes($file)))) { throw "$file is not seen" }
        Assert-Throws { Assert-NoCiOnlyMarker 'a file' @((Join-Path $d 'tree'), $file) } 'T-B4:' (Split-Path -Leaf $file)
    }
    Assert-Throws { Assert-NoCiOnlyMarker 'a missing file' @((Join-Path $d 'absent.bin')) } 'T-B4:' 'does not exist'
}
Test-Case 'the CI-only helper for the legs names the version, the marker and both features' {
    $good = "CrossFX 1.1.0 (CI-only build, never shipped: $CiOnlyMarker ci-faults ci-server-accept)"
    if (Get-CiHelperProblem $good '1.1.0') { throw 'the CI-only helper is refused' }
    foreach ($bad in @(
            'CrossFX 1.1.0',
            "CrossFX 1.0.0 (CI-only build, never shipped: $CiOnlyMarker ci-faults ci-server-accept)",
            "CrossFX 1.1.0 (CI-only build, never shipped: $CiOnlyMarker ci-faults)",
            "CrossFX 1.1.0 (CI-only build, never shipped: $CiOnlyMarker ci-server-accept)",
            "CrossFX 1.1.0 (CI-only build, never shipped: $CiOnlyMarker ci-foreign-devnode)"
        )) {
        if (-not (Get-CiHelperProblem $bad '1.1.0')) { throw "taken: $bad" }
    }
}
Test-Case 'T-C0: the probe''s line picks the branch' {
    $id = 'ROOT\MEDIA\0000'
    $cases = @(
        @{ Lines = @('row 11: Install { stage: true }', 'E1: the package was not staged: SetupCopyOEMInfW failed (Windows error 0xe0000247)', 'exit 20 (failed and rolled back)'); Code = 20; Branch = 'none'; Point = 'staging (E1)' },
        @{ Lines = @('E1: oem40.inf staged', 'E4: the driver could not be installed: DiInstallDevice failed (Windows error 0xe0000242)'); Code = 20; Branch = 'none'; Point = 'the driver install (E4)' },
        @{ Lines = @("E2: $id created", "E5: $id did not start (problem code 52)"); Code = 20; Branch = 'A'; Point = 'problem code 52' },
        @{ Lines = @("E5: $id did not start (problem code 39)", "device $id removed"); Code = 21; Branch = 'A'; Point = 'problem code 39' },
        @{ Lines = @("E5: $id did not start (problem code 10)"); Code = 20; Branch = 'none'; Point = 'problem code 10, not 52 or 39' },
        @{ Lines = @("E6: $id installed"); Code = 0; Branch = 'A'; Point = 'installed and started' },
        @{ Lines = @('E5: Windows asks for a restart; the device starts after it'); Code = 30; Branch = 'none'; Point = 'a restart' }
    )
    $refused = @('stage', 'install', 'none', 'none', 'none', 'none', 'none')
    for ($i = 0; $i -lt $cases.Count; $i++) {
        $case = $cases[$i]
        $result = Get-ProbeBranch $case.Lines $case.Code
        if ($result.Branch -cne $case.Branch -or -not $result.Point.Contains($case.Point)) { throw "$($case.Lines -join ' | '): $($result.Branch), $($result.Point)" }
        if ($result.Refused -cne $refused[$i]) { throw "$($case.Lines -join ' | '): refused at '$($result.Refused)', not '$($refused[$i])'" }
    }
    if (-not (Get-ProbeBranch @("E6: $id installed") 0).Committed) { throw 'exit 0 is a committed install the leg removes' }
    if ((Get-ProbeBranch @("E5: $id did not start (problem code 52)") 20).Problem -ne 52) { throw 'the problem code' }
    Assert-Throws { Get-ProbeBranch @('the package file x64\fxvad.sys is absent') 12 } 'T-C0:' 'exit code 12'
    Assert-Throws { Get-ProbeBranch @('not elevated') 10 } 'T-C0:' 'exit code 10'
    Assert-Throws { Get-ProbeBranch @('something else') 20 } 'T-C0:' 'without a line'
}
Test-Case 'T-C5: only the stage fault may leave one unused package, which the leg deletes' {
    if ((@($CiFaultPoints) -join ',') -cne 'stage,create,register,tag,install') { throw 'the points' }
    if ($CiFaultExit -ne 250) { throw 'the fault''s exit code' }
    if ($null -ne (Get-StageFaultLeftover 'tag' @() @())) { throw 'nothing left is nothing' }
    if ((Get-StageFaultLeftover 'stage' @('oem41.inf') @()) -cne 'oem41.inf') { throw 'the stage leftover' }
    if ($null -ne (Get-StageFaultLeftover 'stage' @() @())) { throw 'nothing left after stage' }
    Assert-Throws { Get-StageFaultLeftover 'tag' @('oem41.inf') @() } 'T-C5 after the fault at tag:' 'package is left'
    Assert-Throws { Get-StageFaultLeftover 'stage' @('oem41.inf', 'oem42.inf') @() } 'T-C5 after the fault at stage:' '2 fxvad.inf packages'
    Assert-Throws { Get-StageFaultLeftover 'stage' @('fxvad.inf') @() } 'T-C5 after the fault at stage:' 'not a published'
    Assert-Throws { Get-StageFaultLeftover 'stage' @('oem41.inf') @('ROOT\MEDIA\0001') } 'T-C5 after the fault at stage:' 'a devnode is left'
}
Test-Case 'T-C5 in branch none: faults fire only before T-C0''s refusal point' {
    $fires = { param($refused) (@($CiFaultPoints | Where-Object { Test-FaultFires $refused $_ })) -join ',' }
    if ((& $fires 'none') -cne 'stage,create,register,tag,install') { throw "refused nowhere: $(& $fires 'none')" }
    if ((& $fires 'stage') -cne '') { throw "refused at staging (E1): $(& $fires 'stage')" }
    if ((& $fires 'install') -cne 'stage,create,register,tag') { throw "refused at the install (E4): $(& $fires 'install')" }
    Assert-Throws { Test-FaultFires 'none' 'e9' } 'T-C5:' 'not a crash point'
    Assert-Throws { Test-FaultFires 'load' 'stage' } 'T-C5:' 'refusal point'
}
Test-Case 'refusals: -CiHelper only into the CI-only installers, never in a release build' {
    if (-not (Get-BuildRefusal -Edition 'installers' -FxvadDir 'x' -CiHelper 'h.exe')) { throw 'without -CiVariants' }
    if (-not (Get-BuildRefusal -Edition 'installers' -CiVariants -FxvadDir 'x' -CiHelper 'h.exe' -ReleaseBuild)) { throw 'in a release build' }
    $r = Get-BuildRefusal -Edition 'installers' -CiVariants -FxvadDir 'x' -CiHelper 'h.exe'
    if ($r) { throw "refused: $r" }
    $r = Get-BuildRefusal -Edition 'installers' -CiVariants -FxvadDir 'x' -CiHelper 'h.exe' -InCi -RefType 'branch' -EventName 'push'
    if ($r) { throw "refused in CI: $r" }
}

# ---- files another process holds open (CI run 47718871379, T-C15: tc15-shared-read) ----

# Starts a Windows PowerShell that opens $path for appending as CrossFX's crash guard opens
# guard.log (Rust's OpenOptions: write access, sharing read, write and delete), writes $text, and
# holds the file until $path.stop exists (60 s at most). Returns the process once the line is
# written.
function Start-FileHolder([string]$path, [string]$text) {
    $script = Join-Path $WorkDir 'hold-file.ps1'
    [System.IO.File]::WriteAllText($script, @'
param([string]$Path, [string]$Text)
$stream = [System.IO.File]::Open($Path, [System.IO.FileMode]::Append, [System.IO.FileAccess]::Write, [System.IO.FileShare]'ReadWrite, Delete')
$bytes = (New-Object System.Text.UTF8Encoding $false).GetBytes($Text)
$stream.Write($bytes, 0, $bytes.Length)
$stream.Flush()
[System.IO.File]::WriteAllText("$Path.ready", 'ready')
$deadline = (Get-Date).AddSeconds(60)
while (-not (Test-Path -LiteralPath "$Path.stop") -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 50 }
$stream.Dispose()
'@)
    $powershell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    $holder = Start-Process -FilePath $powershell -ArgumentList @('-NoLogo', '-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', "`"$script`"", '-Path', "`"$path`"", '-Text', "`"$text`"") -WindowStyle Hidden -PassThru
    $deadline = (Get-Date).AddSeconds(30)
    while (-not (Test-Path -LiteralPath "$path.ready") -and -not $holder.HasExited -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 50 }
    if (-not (Test-Path -LiteralPath "$path.ready")) {
        Stop-FileHolder $holder $path
        throw "the holder of $path did not start"
    }
    return $holder
}

function Stop-FileHolder($holder, [string]$path) {
    [System.IO.File]::WriteAllText("$path.stop", 'stop')
    if (-not $holder.WaitForExit(15000)) { Stop-Process -Id $holder.Id -Force -ErrorAction SilentlyContinue }
}

Test-Case 'driver-legs.ps1''s reads take a file another process holds open for appending, as the crash guard holds guard.log' {
    $path = Join-Path $WorkDir 'held-guard.log'
    $line = 'crossfx 4242 --after-crash: notice N11: CrossFX was restarted after an unexpected stop.'
    $holder = Start-FileHolder $path $line
    try {
        # What T-C15 did before (CI run 47718871379): refused.
        $refused = $null
        try { [void][System.IO.File]::ReadAllText($path) } catch { $refused = $_.Exception }
        if ($null -eq $refused) { throw 'ReadAllText read a file another process holds open for writing; this case proves nothing here' }
        if ($refused.InnerException -isnot [System.IO.IOException] -and $refused -isnot [System.IO.IOException]) { throw "ReadAllText failed otherwise: $($refused.Message)" }
        if ((Read-SharedText $path) -cne $line) { throw "Read-SharedText read '$(Read-SharedText $path)'" }
        if ((New-Object System.Text.UTF8Encoding $false).GetString((Read-SharedBytes $path)) -cne $line) { throw 'Read-SharedBytes read other bytes' }
        # Held by the reader too, the file can still be renamed, as a guard rotates guard.log.
        $reader = Open-SharedRead $path
        try {
            [System.IO.File]::Move($path, "$path.old")
        } finally {
            $reader.Dispose()
        }
        if ((Read-SharedText "$path.old") -cne $line) { throw 'the renamed file reads otherwise' }
    } finally {
        Stop-FileHolder $holder $path
    }
    # Text decodes as ReadAllText decodes it: UTF-16 with its byte order mark (msiexec's verbose
    # log), UTF-8 with and without one.
    $utf16 = Join-Path $WorkDir 'msiexec-like.log'
    [System.IO.File]::WriteAllText($utf16, "=== Verbose logging started`r`nProperty(S): FXVAD = 1`r`n", [System.Text.Encoding]::Unicode)
    $utf8 = Join-Path $WorkDir 'utf8-bom.txt'
    [System.IO.File]::WriteAllText($utf8, "guard: one line`n", (New-Object System.Text.UTF8Encoding $true))
    $plain = Join-Path $WorkDir 'utf8-plain.txt'
    [System.IO.File]::WriteAllBytes($plain, [byte[]](0x61, 0xC3, 0xA9, 0x0A))
    foreach ($file in @($utf16, $utf8, $plain)) {
        if ((Read-SharedText $file) -cne [System.IO.File]::ReadAllText($file)) { throw "$(Split-Path -Leaf $file) decodes otherwise" }
    }
}

Test-Case 'T-C15 tells Windows Error Reporting''s copy of a crashed instance from an extra start' {
    # The ids, times and lines of CI run 47807768690.
    $start = [datetime]'2026-12-07T12:27:35'
    $crash = $start.AddSeconds(61)
    $exe = 'D:\crash-test\crossfx.exe'
    $crashed = [pscustomobject]@{ Id = 7280; Parent = 2728; Line = "`"$exe`" --hide "; Image = $exe; Started = $start }
    $cases = @(
        @{ What = 'an unreadable copy'; Parent = 7280; Line = ''; Image = ''; At = $crash; Want = $true }
        @{ What = 'a readable copy'; Parent = 7280; Line = $crashed.Line; Image = $exe; At = $crash.AddSeconds(1); Want = $true }
        @{ What = 'a copy without its line'; Parent = 7280; Line = ''; Image = $exe; At = $crash; Want = $true }
        @{ What = 'the guard'; Parent = 7280; Line = "`"$exe`" --guard 7280"; Image = $exe; At = $start.AddSeconds(1); Want = $false }
        @{ What = 'an unreadable child before the crash'; Parent = 7280; Line = ''; Image = ''; At = $crash.AddSeconds(-5); Want = $false }
        @{ What = 'a second instance before the crash'; Parent = 7280; Line = $crashed.Line; Image = $exe; At = $crash.AddSeconds(-5); Want = $false }
        @{ What = 'a restart by the instance'; Parent = 7280; Line = "`"$exe`" --hide --after-crash"; Image = $exe; At = $crash; Want = $false }
        @{ What = 'another program''s image'; Parent = 7280; Line = ''; Image = 'C:\other\crossfx.exe'; At = $crash; Want = $false }
        @{ What = 'a restart by the guard'; Parent = 8344; Line = "`"$exe`" --hide --after-crash"; Image = $exe; At = $crash; Want = $false }
        @{ What = 'the guard''s child, unreadable'; Parent = 8344; Line = ''; Image = ''; At = $crash; Want = $false }
    )
    foreach ($case in $cases) {
        $process = [pscustomobject]@{ Id = 3108; Parent = $case.Parent; Line = $case.Line; Image = $case.Image; Started = $case.At }
        $got = Test-CrashReflection $process $crashed $crash
        if ($got -ne $case.Want) { throw "$($case.What): $got" }
    }
}

Test-Case 'smoke-test.ps1 puts the files only a short name makes presets where the upgrade looks for presets' {
    # Anywhere else the upgrade's clean-up never meets them, and the leg that keeps them shows
    # nothing: one of the two once lay beside crossfx.exe, its path written without backslashes.
    $tokens = $null
    $errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $here 'smoke-test.ps1'), [ref]$tokens, [ref]$errors)
    if ($errors.Count -ne 0) { throw "smoke-test.ps1 does not parse: $($errors[0].Message)" }
    $folder = 'presets\Factsoft\'
    if ([System.IO.File]::ReadAllText((Join-Path $here 'crossfx.iss')).IndexOf("'$folder', '*.fac'", [System.StringComparison]::Ordinal) -lt 0) { throw "crossfx.iss clears no *.fac in $folder" }
    $names = @{ byShortName = 'Flat.fac_orig'; lookAlike = "Flat.fac$([char]0xFF0E)fac" }
    foreach ($variable in $names.Keys) {
        $set = @($ast.FindAll({ param($node) $node -is [System.Management.Automation.Language.AssignmentStatementAst] -and $node.Left.Extent.Text -ceq "`$$variable" }, $true))
        if ($set.Count -ne 1) { throw "`$$variable is set $($set.Count) times" }
        $path = & ([scriptblock]::Create($set[0].Right.Extent.Text))
        if ($path -cne ($folder + $names[$variable])) { throw "`$$variable is '$path'" }
    }
}

Test-Case 'driver-legs.ps1 reads files only through the shared reads' {
    $tokens = $null
    $errors = $null
    $ast = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $here 'driver-legs.ps1'), [ref]$tokens, [ref]$errors)
    if ($errors.Count -gt 0) { throw "driver-legs.ps1: $($errors[0].Message) (line $($errors[0].Extent.StartLineNumber))" }
    $calls = @($ast.FindAll({
                param($node)
                $node -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -and $node.Static -and
                $node.Expression.TypeName.FullName -match '^(System\.)?IO\.File$' -and
                $node.Member.Value -match '^(ReadAllText|ReadAllLines|ReadAllBytes|ReadLines|OpenRead|OpenText)$'
            }, $true) | ForEach-Object { "line $($_.Extent.StartLineNumber): $($_.Extent.Text)" })
    if ($calls.Count -gt 0) { throw "driver-legs.ps1 reads a file sharing it for reading only: $($calls -join '; ')" }
}

# ---- the APO release gate record (R4-D45; SEC-13/TECH-20) ----

$gatePath = Join-Path $here 'apo\release-gate.toml'
$gateText = [System.IO.File]::ReadAllText($gatePath)
function Write-GateFixture([string]$name, [string]$text) {
    $path = Join-Path $WorkDir "gate-$name.toml"
    [System.IO.File]::WriteAllText($path, $text)
    return $path
}
Test-Case 'APO gate: the repository record has the 1.2.0 schema and admits a release, while a pending fixture is refused' {
    $g = Read-ApoReleaseGate $gatePath
    if (-not ($g.DefaultOn -is [bool]) -or $g.Checks.Count -ne 12) { throw "schema: $($g.Checks.Count) rows" }
    if (Get-ApoReleaseGateProblem $g) { throw 'non-release schema check refused the committed record' }
    if ($problem = Get-ApoReleaseGateProblem $g -Release) { throw "committed record refused: $problem" }
    $releaseRefusal = Get-ApoGateRefusal $gatePath $root -ReleaseBuild
    if ($releaseRefusal -and (Get-ApoBuildConstants $root).APO_DEFAULT_ON) { throw "release gate refused: $releaseRefusal" }
    $pendingText = $gateText -replace 'result = "passed"', 'result = "pending"'
    $pendingPath = Write-GateFixture 'committed-pending' $pendingText
    $pending = Read-ApoReleaseGate $pendingPath
    if (-not (Get-ApoReleaseGateProblem $pending -Release)) { throw 'a pending record admits a release' }
    if (Get-ApoGateRefusal $pendingPath $root) { throw 'a local build is refused with a pending record' }
    $refusal = Get-ApoGateRefusal $pendingPath $root -ReleaseBuild
    if (-not $refusal -or $refusal -notmatch "P1'" -or $refusal -notmatch 'L11') { throw "release refusal: $refusal" }
}
Test-Case 'APO gate: a passed record admits a release, and P10, L11 and default_on are held to the rule' {
    $passed = $gateText.Replace('result = "pending"', 'result = "passed"').Replace('attempts = 0', 'attempts = 1').Replace('credited = 0', 'credited = 1')
    $path = Write-GateFixture 'passed' $passed
    $g = Read-ApoReleaseGate $path
    if (Get-ApoReleaseGateProblem $g -Release) { throw "passed record refused: $(Get-ApoReleaseGateProblem $g -Release)" }
    if ((Get-ApoGateRefusal $path $root -ReleaseBuild) -and (Get-ApoBuildConstants $root).APO_DEFAULT_ON) { throw "passed record refused by the constants check" }
    # P10 counted failure and no credited attempt.
    $fail = Read-ApoReleaseGate (Write-GateFixture 'p10fail' $passed.Replace('failures = 0', 'failures = 1'))
    $p = Get-ApoReleaseGateProblem $fail -Release
    if (-not $p -or $p -notmatch 'counted 1 failure') { throw "P10 failure: $p" }
    $nocredit = Read-ApoReleaseGate (Write-GateFixture 'p10nocredit' $passed.Replace('credited = 1', 'credited = 0'))
    $p = Get-ApoReleaseGateProblem $nocredit -Release
    if (-not $p -or $p -notmatch 'no credited attempt') { throw "P10 credit: $p" }
    # L11 pending / failed with the wrong default_on.
    $l11pending = Read-ApoReleaseGate (Write-GateFixture 'l11pending' ($passed -replace 'id = "L11"\r?\nresult = "passed"', "id = `"L11`"`nresult = `"pending`""))
    $p = Get-ApoReleaseGateProblem $l11pending -Release
    if (-not $p -or $p -notmatch 'L11 is pending') { throw "L11 pending: $p" }
    $l11failed = Read-ApoReleaseGate (Write-GateFixture 'l11failed' ($passed -replace 'id = "L11"\r?\nresult = "passed"', "id = `"L11`"`nresult = `"failed`""))
    $p = Get-ApoReleaseGateProblem $l11failed -Release
    if (-not $p -or $p -notmatch 'L11 failed but default_on is true') { throw "L11 failed: $p" }
    $l11failedOff = Read-ApoReleaseGate (Write-GateFixture 'l11failedoff' (($passed -replace 'id = "L11"\r?\nresult = "passed"', "id = `"L11`"`nresult = `"failed`"") -replace 'default_on = true', 'default_on = false'))
    if (Get-ApoReleaseGateProblem $l11failedOff -Release) { throw 'L11 failed with default_on false must admit the explicit-choice release' }
    # A shipped row pending.
    $p11 = Read-ApoReleaseGate (Write-GateFixture 'p11pending' ($passed -replace 'id = "P11''"\r?\nresult = "passed"', "id = `"P11'`"`nresult = `"pending`""))
    $p = Get-ApoReleaseGateProblem $p11 -Release
    if (-not $p -or $p -notmatch "P11' is pending") { throw "P11 pending: $p" }
    # Capture APO rows: MIC_APO != none refuses a pending M row; constants and fields are strict.
    $m4 = Read-ApoReleaseGate (Write-GateFixture 'm4pending' ($passed -replace 'id = "M4"\r?\nresult = "passed"', "id = `"M4`"`nresult = `"pending`""))
    $p = Get-ApoReleaseGateProblem $m4 -Release
    if (-not $p -or $p -notmatch 'M4 is pending') { throw "M4 pending: $p" }
    if (-not ($passed.Contains('mic_apo = "default"') -and $passed.Contains('ref_role = "unknown"') -and $passed.Contains('browser_raw = "true"'))) { throw 'capture top-level fields missing' }
}
Test-Case 'APO gate: the parser is strict about keys, ids, evidence paths and P10 counters' {
    Assert-Throws { Read-ApoReleaseGate (Write-GateFixture 'bad-key' ($gateText.Replace('schema = 1', "schema = 1`nunknown = 1"))) } '' 'unknown top-level key'
    Assert-Throws { Read-ApoReleaseGate (Write-GateFixture 'bad-result' ($gateText.Replace('result = "passed"', 'result = "maybe"'))) } '' 'result'
    Assert-Throws { Read-ApoReleaseGate (Write-GateFixture 'bad-evidence' ($gateText.Replace("crossfx-research\v1.2\e1b\P1-load-and-process", 'elsewhere\P1'))) } '' 'evidence'
    Assert-Throws { Read-ApoReleaseGate (Write-GateFixture 'bad-max' ($gateText.Replace('max_attempts = 3', 'max_attempts = 4'))) } '' 'max_attempts'
    # SEC-A11: exact root, no traversal/escape/empty segments, P10' max_attempts required.
    Assert-Throws { Read-ApoReleaseGate (Write-GateFixture 'prefixed-root' ($gateText.Replace("evidence_root = 'crossfx-research\v1.2\e1b'", "evidence_root = 'crossfx-research\v1.2\e1b_other'"))) } '' 'evidence_root'
    foreach ($badPath in @(
        "crossfx-research\v1.2\e1b\..\..\elsewhere",
        "crossfx-research\v1.2\e1b\\P1-load-and-process",
        "crossfx-research\v1.2\e1b\P1-load-and-process\",
        "crossfx-research\v1.2\e1b/P1-load-and-process",
        "crossfx-research\v1.2\e1b\C:\P1-load-and-process"
    )) {
        Assert-Throws { Read-ApoReleaseGate (Write-GateFixture 'bad-path' ($gateText.Replace("crossfx-research\v1.2\e1b\P1-load-and-process", $badPath))) } '' 'evidence'
    }
    $passedText = $gateText.Replace('result = "pending"', 'result = "passed"').Replace('attempts = 0', 'attempts = 1').Replace('credited = 0', 'credited = 1')
    $missingMax = $passedText -replace '(?m)^max_attempts = 3\r?\n', ''
    Assert-Throws { Read-ApoReleaseGate (Write-GateFixture 'missing-max' $missingMax) } '' 'max_attempts'
    Assert-Throws { Read-ApoReleaseGate (Write-GateFixture 'missing-row' ($gateText -replace '(?ms)\[\[check\]\]\r?\nid = "P4''".*?(?=\[\[check\]\])', '')) } '' 'rows'
    Assert-Throws { Read-ApoReleaseGate (Write-GateFixture 'duplicate-row' ($gateText.Replace("[[check]]`nid = `"P5'`"", "[[check]]`nid = `"P1'`""))) } '' 'twice'
    $badDefaults = Write-GateFixture 'bad-default' ($gateText.Replace('default_on = true', 'default_on = yes'))
    Assert-Throws { Read-ApoReleaseGate $badDefaults } '' 'unsupported value'
    foreach ($bad in @($gateText.Replace('mic_apo = "default"', 'mic_apo = "undecided"'), $gateText.Replace('ref_role = "unknown"', 'ref_role = "other"'), $gateText.Replace('browser_raw = "true"', 'browser_raw = "maybe"'))) {
        Assert-Throws { Read-ApoReleaseGate (Write-GateFixture 'bad-capture' $bad) } '' ''
    }
}
Test-Case 'APO gate: the build constants and the helper version read from the sources' {
    $c = Get-ApoBuildConstants $root
    if ($c.APO_SHIPPED -isnot [bool] -or $c.APO_DEFAULT_ON -isnot [bool]) { throw 'constants are not booleans' }
    if ((Get-ApoSetupDelayLoaded $root) -join ',' -ne 'cfgmgr32.dll,wtsapi32.dll') { throw 'APO helper delay-loaded list' }
    if (Get-ApoHelperVersionProblem 'crossfx-apo-setup 1.2.0' '1.2.0') { throw 'the APO helper version is refused' }
    foreach ($bad in @('CrossFX 1.2.0', 'crossfx-apo-setup 1.1.5', 'crossfx-apo-setup')) {
        if (-not (Get-ApoHelperVersionProblem $bad '1.2.0')) { throw "$bad accepted" }
    }
}

Write-Output ''
Write-Output "$($script:passed) passed, $($script:failures.Count) failed"
if ($script:failures.Count -gt 0) { exit 1 }
exit 0
