<#
    The driver gate's kit (driver design rev 3, section 8, as the owner's decisions of 2026-12-01
    reduce it; package W9): the values and functions every step of kit-step.ps1 shares.

    The short driver check, run by Claude on the owner's PC (AGENTS.md sections 2.4, 2.10): T-M4
    (A1, A2: the original FxSound installed), Phase B (the original uninstalled by AGENTS.md
    section 2.4, B6 the package it leaves), T-M1 and T-M6 (C1, C3 with the setup program; C4 with
    the .msi), Phase D (the original restored, the same version, with its data).

    Two kinds of function live here:
      - pure ones (names, hash lists, the pre-check's verdict, B6's four checks, the defaults'
        comparisons, the record's rows, the test tone's bytes), which the repository's
        test-gate-kit.ps1 runs on made-up inputs;
      - reads of the system (read-only: the registry, Windows Installer, PnP, the driver store,
        the default endpoints) and the few changing actions the steps take, used only by
        kit-step.ps1 on the owner's PC.
    Dot-sourcing this file changes nothing and compiles nothing.

    Windows PowerShell 5.1. ASCII only.
#>

Set-StrictMode -Version Latest

# ------------------------------------------------------------------------------- fixed values

# The steps, in the sitting's order (the .cmd beside this file of each name runs it).
$KitSteps = [ordered]@{
    '01-protect-kit'          = 'Set-up step 01: the kit copied into its protected folder'
    '00-precheck'             = 'A0: the pre-check, read-only'
    'A1-setup-install'        = 'A1, T-M4: the setup program with the original FxSound installed'
    'A1-stands-aside'         = 'A1, T-M4: CrossFX runs beside the original FxSound and stands aside'
    'A1-setup-uninstall'      = 'A1, T-M4: the setup program''s uninstall'
    'A2-msi-interactive'      = 'A2, T-M4: the .msi, interactive, with the original FxSound installed'
    'A2-msi-uninstall'        = 'A2, T-M4: the .msi''s uninstall (after each A2 install)'
    'A2-msi-silent'           = 'A2, T-M4: the .msi, a fresh /qn ADDLOCAL=ALL install'
    'B3-backup-fxsound'       = 'Phase B steps 2 and 3: the original FxSound''s version, product code and data'
    'B4-uninstall-fxsound'    = 'Phase B steps 4 and 5: the original FxSound uninstalled; its leftovers'
    'B6-delete-leftover'      = 'Phase B step 6: the leftover package, after its four checks'
    'C1-setup-install'        = 'C1, T-M1: the setup program with the driver'
    'C1-start-crossfx'        = 'C1, T-M1: CrossFX''s start in the driver mode'
    'tone'                    = 'The test tone on the default playback device'
    'C3-setup-uninstall'      = 'C3, T-M6: the setup program''s uninstall'
    'C4-msi-interactive'      = 'C4, T-M1: the .msi, interactive, with the driver feature'
    'C4-msi-silent-addlocal'  = 'C4, T-M1: the .msi, /qn ADDLOCAL=ALL'
    'C4-msi-silent-plain'     = 'C4, T-M1: the .msi, /qn without ADDLOCAL'
    'C4-first-start'          = 'C4, T-M1: CrossFX''s first start after a .msi install, its one-shot'
    'C4-msi-uninstall'        = 'C4, T-M6: the .msi''s uninstall'
    'D1-reinstall-fxsound'    = 'Phase D step 1: the original FxSound reinstalled, the same version'
    'D2-restore-fxsound-data' = 'Phase D steps 2 to 6: the original FxSound''s data back'
    'D7-start-fxsound'        = 'Phase D step 7: the original FxSound started as the Start menu does'
    'D8-check'                = 'Phase D steps 8 and 9: read back'
    '90-record-rows'          = 'The record''s rows T-M4, T-M1 and T-M6, composed from the outputs'
    '99-remove-kit'           = 'The end: the protected folder removed'
}

$KitHashListName = 'kit-sha256.txt'
$KitInfoName = 'kit-info.txt'
$KitProtectedRoot = Join-Path $env:ProgramData 'CrossFX-Checks\fxvad'
$KitChecksRoot = Join-Path $env:ProgramData 'CrossFX-Checks'
# The E1b kit's protected folder (the APO design's section 11.1): its presence stops the pre-check.
$E1bKitRoot = Join-Path $env:ProgramData 'CrossFX-E1b'
# The marker Claude writes into the protected folder once its copy of the backup matches the
# hashes (99-remove-kit refuses without it): one line per backup folder, sha256sum's form, the
# SHA-256 of that folder's backup-sha256.txt.
$KitBackupCopiedMarker = 'backup-copied.txt'
$KitFxsoundInstallerDir = 'fxsound-installer'

# CrossFX's own places (the installers', the helper's record).
$CrossFxProduct = 'CrossFX'
$CrossFxDir = Join-Path ([System.Environment]::GetFolderPath('ProgramFiles')) 'CrossFX'
$CrossFxKey = 'SOFTWARE\CrossFX'
$CrossFxRecordKey = 'SOFTWARE\CrossFX\Fxvad'
$CrossFxLocalDir = Join-Path ([System.Environment]::GetFolderPath('LocalApplicationData')) 'CrossFX'

# The driver (crossfx_core::fxvad; packaging\windows\fxvad\manifest.toml, which the repository's
# test-gate-kit.ps1 ties these to): the hardware id, the INF's name, and B6's facts of the package
# the original FxSound leaves behind, the placed CRLF INF's SHA-256 among them (D27).
$FxvadHardwareId = 'ROOT\FXVAD'
$FxvadInfName = 'fxvad.inf'
$FxvadProvider = 'FxSound'
$FxvadVersion = '14.1.0.0'
$FxvadDate = '2021-03-17'
$FxvadPlacedInfSha256 = 'ba175cfddd91b87bdda3f1df2a70249e1742e846b843381eb0438b70f91a110a'
# The substrings of an endpoint's name that name the driver (crossfx_core::fxvad::DRIVER_NAMES).
$FxvadEndpointNames = @('fxsound audio enhancer', 'dfx audio enhancer')

# The original FxSound (AGENTS.md section 2.4): its Windows Installer upgrade code, the product
# code and the installer of each version that may be installed (from GitHub fxsound2/fxsound-app),
# its program and its Run value. Asked of Windows Installer only, never of its folders or keys.
$FxsoundUpgradeCode = '{1CA2081B-0D5A-41DF-86E8-2788204CE340}'
$FxsoundReleases = [ordered]@{
    '1.2.16.0' = @{ ProductCode = '{5E5C926D-4257-4A4E-9324-30E5A5720C43}'; Size = 77988432; Sha256 = '3e4c6aead03e1dd9f093de4ff9842b8d7ed9487f8b033a87c3ab83e5f65ca710'; Release = 'latest' }
    '1.2.17.0' = @{ ProductCode = '{7DBC465F-A506-4CDC-A9E1-63C41E4AD4F2}'; Size = 79257880; Sha256 = 'cac67c030fd1d9bbaff5cbe19e7d3d874275cf6913e1adcc7f52521697397464'; Release = 'v1.2.17.0' }
    '1.2.18.0' = @{ ProductCode = '{EC23DEC8-F336-47F7-8B65-24F9F530744E}'; Size = 78348496; Sha256 = '37590c9e54401070660887bb1cdca3fafed156eb7d1d7da54039f24b740bc99f'; Release = 'beta' }
}
$FxsoundInstallerName = 'fxsound_setup.exe'
$FxsoundExe = 'C:\Program Files\FxSound LLC\FxSound\FxSound.exe'
$FxsoundProcessName = 'FxSound'
$FxsoundRunValueName = 'FxSound'
$RunKey = 'Software\Microsoft\Windows\CurrentVersion\Run'

# The E1b spike's CLSIDs (crossfx-research\apo-engine\spike\e1b\e1b-common.ps1): none may be left
# in any endpoint's FxProperties (the pre-check; no 1.1.0 build has a CLSID of its own, D25).
$E1bClsids = @('{6F9A2C14-8E37-4B5D-9A21-C7E05F3B1D88}', '{D45300D6-ABA1-4B3E-9CF8-CDBE4619F336}', '{8CB8E1CA-B7E1-4A4B-9583-D84E844D0DED}')

# The three default roles, in ERole's order (eConsole, eMultimedia, eCommunications).
$KitRoles = @('console', 'multimedia', 'communications')

# Integrity levels (the label's RID).
$IntegrityHigh = 0x3000

# The steps that read or write the user's own %APPDATA%, %LOCALAPPDATA% or HKCU, or start the
# program that does: B3 backs the original FxSound's data up, D2 and D8 put it back and read it
# back, C1-start-crossfx and C4-first-start start CrossFX, A1-setup-uninstall and
# C3-setup-uninstall run the setup program's uninstaller, which deletes CrossFX's own files in
# %LOCALAPPDATA% and its HKCU values. The Claude app is an MSIX package: its shells and every
# program they start see a private copy of those places, which shadows the real ones (AGENTS.md
# section 6), so such a step would read the wrong profile, or write into the private copy and then
# check what it wrote through the same view. A registry delete there only hides the real value
# from the shell's own view (measured 2026-12-16: an HKCU key made outside the package was gone
# for the shell and still there outside; a file delete does reach the real file). The app's own
# processes carry the package identity; the shells and programs below them do not (their
# GetCurrentPackageFullName says "no package", checked 2026-12-16), but still get the private
# copy. So each of these steps refuses when a process above it, or it itself, has a package
# identity, or when it cannot tell where it was started (Assert-KitProtected).
$KitProfileSteps = @('B3-backup-fxsound', 'D2-restore-fxsound-data', 'D8-check', 'C1-start-crossfx', 'C4-first-start', 'A1-setup-uninstall', 'C3-setup-uninstall')

# Where a chain of parent processes may end when nothing in it is inside an app package: the
# processes Windows itself starts outside every package. explorer.exe is the shell a double-click
# goes through (its parent, userinit.exe, has ended); services.exe, wininit.exe and winlogon.exe are
# the top of the system's own tree, which WMI's WmiPrvSE.exe, the Task Scheduler and the second
# explorer.exe that explorer.exe "<file>" hands a file to hang under (measured 2026-12-16).
$KitOutsideRoots = @('explorer.exe', 'services.exe', 'wininit.exe', 'winlogon.exe')

# ------------------------------------------------------------------------------- pure helpers

# A property of a PSCustomObject or a hashtable, or $default when it is not there (StrictMode
# refuses a missing property).
function Get-KitValue($object, [string]$name, $default = $null) {
    if ($null -eq $object) {
        return $default
    }
    if ($object -is [System.Collections.IDictionary]) {
        if ($object.Contains($name)) {
            return $object[$name]
        }
        return $default
    }
    $property = $object.PSObject.Properties[$name]
    if ($null -eq $property) {
        return $default
    }
    return $property.Value
}

# The items of a list value, none for $null and without empty items (a JSON null or a missing
# fact is an empty list, never a list of one empty item). Callers wrap it in @().
function Get-KitList($value) {
    if ($null -eq $value) {
        return
    }
    foreach ($item in @($value)) {
        if ($null -ne $item -and "$item" -ne '') {
            $item
        }
    }
}

# Only ASCII on the console: anything else becomes '?'.
function ConvertTo-KitAscii([string]$text) {
    if ($null -eq $text) {
        return ''
    }
    $builder = New-Object System.Text.StringBuilder
    foreach ($c in $text.ToCharArray()) {
        if ([int]$c -lt 32 -or [int]$c -gt 126) {
            [void]$builder.Append('?')
        } else {
            [void]$builder.Append($c)
        }
    }
    return $builder.ToString()
}

function Get-KitSha256([string]$path) {
    $stream = Open-KitSharedRead $path
    try {
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try {
            return (($sha.ComputeHash($stream) | ForEach-Object { $_.ToString('x2') }) -join '')
        } finally {
            $sha.Dispose()
        }
    } finally {
        $stream.Dispose()
    }
}

# Reads of a file whose writer may still run: a CrossFX the kit started with its output redirected
# holds its log (C4-first-start), CrossFX's crash guard keeps guard.log open for appending, and
# msiexec or a setup program may still hold its log. .NET's File.ReadAllText and ReadAllBytes
# open a file sharing it for reading only, which Windows refuses while another handle has it open
# for writing ("being used by another process"; CI run 47718871379, T-C15). These share it for
# reading, writing and deleting, and decode text as ReadAllText does: UTF-8 unless a byte order
# mark says otherwise (msiexec's verbose logs are UTF-16). kit-step.ps1 reads every file through
# them; test-gate-kit.ps1 holds a file open for appending in another process and reads it so.
function Open-KitSharedRead([string]$path) {
    return [System.IO.File]::Open($path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]'ReadWrite, Delete')
}

function Read-KitSharedText([string]$path) {
    $stream = Open-KitSharedRead $path
    try {
        $reader = New-Object System.IO.StreamReader -ArgumentList $stream, (New-Object System.Text.UTF8Encoding $false), $true
        try {
            return $reader.ReadToEnd()
        } finally {
            $reader.Dispose()
        }
    } finally {
        $stream.Dispose()
    }
}

function Read-KitSharedBytes([string]$path) {
    $stream = Open-KitSharedRead $path
    try {
        $buffer = New-Object System.IO.MemoryStream
        $stream.CopyTo($buffer)
        return , $buffer.ToArray()
    } finally {
        $stream.Dispose()
    }
}

function Get-KitTextSha256([string]$text) {
    $sha = [System.Security.Cryptography.SHA256]::Create()
    try {
        $bytes = (New-Object System.Text.UTF8Encoding $false).GetBytes($text)
        return (($sha.ComputeHash($bytes) | ForEach-Object { $_.ToString('x2') }) -join '')
    } finally {
        $sha.Dispose()
    }
}

# Baku time is UTC+4 all year (no daylight saving since 2016): the record's dates.
function Get-BakuDate([DateTime]$utc) {
    return $utc.ToUniversalTime().AddHours(4).ToString('yyyy-MM-dd', [System.Globalization.CultureInfo]::InvariantCulture)
}

# kit-sha256.txt's text (gate-kit.ps1 writes it: "<sha256>  <name>" per line, LF, sorted, no
# folder): an ordered map of name to SHA-256; anything else in it is refused.
function ConvertFrom-KitHashList([string]$text) {
    if ([string]::IsNullOrEmpty($text) -or -not $text.EndsWith("`n") -or $text.Contains("`r")) {
        throw "$KitHashListName is empty, has CR bytes or does not end with a line end"
    }
    if ($text[0] -eq [char]0xFEFF) {
        throw "$KitHashListName starts with a byte-order mark"
    }
    $map = [ordered]@{}
    foreach ($line in $text.Substring(0, $text.Length - 1).Split("`n")) {
        if ($line -cnotmatch '^([0-9a-f]{64})  ([A-Za-z0-9][A-Za-z0-9._+-]*)$') {
            throw "$KitHashListName has a line not in sha256sum's form for a file of one level: '$line'"
        }
        $name = $Matches[2]
        if ($name -ieq $KitHashListName) {
            throw "$KitHashListName names itself"
        }
        foreach ($key in $map.Keys) {
            if ($key -ieq $name) {
                throw "$KitHashListName names $name twice"
            }
        }
        $map[$name] = $Matches[1]
    }
    return $map
}

# The gate's setup program and .msi among the kit's names: one of each, of one version, never the
# second build's (upgradetest) or the crash-test one's.
function Get-KitInstallerNames([string[]]$names) {
    $setups = @($names | Where-Object { $_ -cmatch '^crossfx-(.+)-windows-x64-setup\.exe$' -and $_ -notmatch '(?i)upgradetest|crashtest' })
    $msis = @($names | Where-Object { $_ -cmatch '^crossfx-(.+)-windows-x64\.msi$' -and $_ -notmatch '(?i)upgradetest|crashtest' })
    if ($setups.Count -ne 1 -or $msis.Count -ne 1) {
        throw "the kit names $($setups.Count) gate setup programs and $($msis.Count) gate .msi files, not one of each"
    }
    $version = $setups[0] -creplace '^crossfx-(.+)-windows-x64-setup\.exe$', '$1'
    if ($msis[0] -cne "crossfx-$version-windows-x64.msi") {
        throw "$($setups[0]) and $($msis[0]) are not one version's"
    }
    return @{ Version = $version; Setup = $setups[0]; Msi = $msis[0] }
}

# The record's crossfx_build from kit-info.txt (gate-kit.ps1): "CI run <id>, <version>" of the
# run that built the kit and the gate's build's version. A local kit is never the owner's.
function Get-KitCiBuild([string]$kitInfo) {
    $run = [regex]::Match($kitInfo, '(?m)^run:\s+https://github\.com/[^/\s]+/[^/\s]+/actions/runs/([0-9]+) ')
    if (-not $run.Success) {
        throw "$KitInfoName names no GitHub Actions run: this kit was not built by CI and is never used on the owner's PC"
    }
    $build = [regex]::Match($kitInfo, "(?m)^the gate's build \(([A-Za-z0-9.+-]+)\):")
    if (-not $build.Success) {
        throw "$KitInfoName does not name the gate's build's version"
    }
    return "CI run $($run.Groups[1].Value), $($build.Groups[1].Value)"
}

# The record's machine line from the pre-check's facts: Windows' edition and build, no person
# (AGENTS.md section 2.9). EditionID, not the localized product name.
function Get-KitMachineLine($facts) {
    $build = [int](Get-KitValue $facts 'build' 0)
    $ubr = Get-KitValue $facts 'ubr' $null
    $edition = [string](Get-KitValue $facts 'edition_id' '')
    $windows = if ($build -ge 22000) { 'Windows 11' } else { 'Windows 10' }
    $editionName = switch ($edition) {
        'Core' { 'Home' }
        'CoreSingleLanguage' { 'Home Single Language' }
        'Professional' { 'Pro' }
        'Enterprise' { 'Enterprise' }
        'Education' { 'Education' }
        default { $edition }
    }
    $arch = [string](Get-KitValue $facts 'arch' 'x64')
    $buildText = if ($null -ne $ubr -and "$ubr" -ne '') { "$build.$ubr" } else { "$build" }
    return "owner's PC: $windows $editionName $arch, build $buildText"
}

# The pre-check's verdict (A0): why it stops, or nothing. $facts is what Read-PrecheckFacts read.
function Get-PrecheckStops($facts) {
    $stops = New-Object System.Collections.Generic.List[string]
    $self = Get-KitValue $facts 'integrity_self' -1
    if ([int]$self -lt $IntegrityHigh) {
        $stops.Add("this step runs below High integrity (RID 0x$(([int]$self).ToString('x'))): run it elevated, in the PC's normal state (no Admin Approval Mode)")
    }
    $explorer = @(Get-KitList (Get-KitValue $facts 'integrity_explorer' $null))
    if ($explorer.Count -eq 0) {
        $stops.Add('no explorer.exe of this session was found, so its integrity level is unknown')
    } elseif (@($explorer | Where-Object { [int]$_ -lt $IntegrityHigh }).Count -gt 0) {
        $stops.Add("explorer.exe runs below High integrity: Admin Approval Mode is on (FilterAdministratorToken = $(Get-KitValue $facts 'filter_administrator_token' 'unknown')); the owner turns it off with a restart before the sitting")
    }
    if (Get-KitValue $facts 'e1b_kit_present' $false) {
        $stops.Add("the E1b kit's folder $E1bKitRoot exists; the owner removes the E1b kit before the sitting")
    }
    $clsids = @(Get-KitList (Get-KitValue $facts 'fxproperties_hits' $null))
    if ($clsids.Count -gt 0) {
        $stops.Add("an E1b or CrossFX CLSID is listed in an endpoint's FxProperties: $($clsids -join '; ')")
    }
    if (Get-KitValue $facts 'fxproperties_unreadable' $false) {
        $stops.Add('an endpoint''s FxProperties could not be read, so the CLSID check is not complete')
    }
    $version = [string](Get-KitValue $facts 'fxsound_version' '')
    $code = [string](Get-KitValue $facts 'fxsound_product_code' '')
    if (-not $version) {
        $stops.Add('the original FxSound is not registered with Windows Installer (its upgrade code): Phase A needs it installed')
    } elseif (-not $FxsoundReleases.Contains($version)) {
        $stops.Add("the original FxSound is version $version, which AGENTS.md section 2.4 pins no installer for: Phase D could not restore it")
    } elseif ($code -ine $FxsoundReleases[$version].ProductCode) {
        $stops.Add("the original FxSound $version is registered as $code, not $($FxsoundReleases[$version].ProductCode) (AGENTS.md section 2.4)")
    }
    if (@(Get-KitList (Get-KitValue $facts 'fxsound_products' $null)).Count -gt 1) {
        $stops.Add('more than one product of the original FxSound''s upgrade code is registered')
    }
    if (Get-KitValue $facts 'crossfx_installed' $false) {
        $stops.Add('CrossFX is installed already; Phase A starts without it')
    }
    # Smart App Control in enforcement (VerifiedAndReputablePolicyState 1) blocks the unsigned
    # installers with no "run anyway"; only the owner may turn it off (a security setting).
    if ("$(Get-KitValue $facts 'smart_app_control' '')" -eq '1') {
        $stops.Add('Smart App Control is on (enforcement): it would block the unsigned installers with no way to run them anyway; only the owner may turn it off, so the sitting stops before Phase A')
    }
    return [string[]]$stops.ToArray()
}

# A native program's exit code and its output lines (stdout and stderr together), $arguments
# passed one by one. Windows PowerShell 5.1 turns any stderr line of a native command redirected
# with 2>&1 into a terminating error under ErrorActionPreference Stop, even when the program
# exits 0 (reg.exe import writes its success message there, reg.exe export a missing key's, and
# taskkill a process already gone): here the error stream stays text, and the exit code decides.
function Invoke-KitNative([string]$file, [string[]]$arguments = @()) {
    $ErrorActionPreference = 'Continue'
    $lines = @(& $file @arguments 2>&1 | ForEach-Object { "$_" })
    $code = $LASTEXITCODE
    return @{ Code = $code; Lines = [string[]]$lines; Text = ($lines -join "`r`n") }
}

# A driver store package as the steps compare it: the published name, the original file's name,
# the provider, the version and the date (yyyy-MM-dd).
function New-KitPackage([string]$published, [string]$original, [string]$provider, [string]$version, [string]$date) {
    return [ordered]@{
        published = $published
        original  = (Split-Path -Leaf $original)
        provider  = $provider
        version   = $version
        date      = $date
    }
}

# A date as DISM or pnputil gives it, as yyyy-MM-dd; '' when it does not read as one.
function ConvertTo-KitIsoDate($value) {
    if ($null -eq $value) {
        return ''
    }
    if ($value -is [DateTime]) {
        return $value.ToString('yyyy-MM-dd', [System.Globalization.CultureInfo]::InvariantCulture)
    }
    $text = "$value".Trim()
    if ($text -match '^\d{4}-\d{2}-\d{2}') {
        return $text.Substring(0, 10)
    }
    $parsed = [DateTime]::MinValue
    foreach ($culture in @([System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.CultureInfo]::CurrentCulture)) {
        if ([DateTime]::TryParse($text, $culture, [System.Globalization.DateTimeStyles]::None, [ref]$parsed)) {
            return $parsed.ToString('yyyy-MM-dd', [System.Globalization.CultureInfo]::InvariantCulture)
        }
    }
    return ''
}

# B6 (DR-3 (a)): what to do with the package the original FxSound left behind. $packages are the
# driver store's packages now (New-KitPackage); $infSha256 maps a published name to the SHA-256 of
# %windir%\INF\<published name> ('' when unreadable); $devnodes are the present ROOT\FXVAD devnodes.
# Returns Action = 'none' (no fxvad.inf package is left), 'delete' (the one left passes all four
# checks), or 'keep' (anything else; Reasons say why), with the package's published name.
function Get-LeftoverVerdict($packages, [hashtable]$infSha256, $devnodes) {
    $ours = @($packages | Where-Object { $_ -and ([string](Get-KitValue $_ 'original' '')) -ieq $FxvadInfName })
    $result = [ordered]@{ action = 'none'; published = ''; checks = @(); reasons = @() }
    if ($ours.Count -eq 0) {
        return $result
    }
    $result.action = 'keep'
    if ($ours.Count -gt 1) {
        $result.published = (@($ours | ForEach-Object { Get-KitValue $_ 'published' '' }) -join ', ')
        $result.reasons = @("$($ours.Count) $FxvadInfName packages are staged; B6 deletes only one it can tell apart")
        return $result
    }
    $p = $ours[0]
    $name = [string](Get-KitValue $p 'published' '')
    $result.published = $name
    $reasons = New-Object System.Collections.Generic.List[string]
    $checks = New-Object System.Collections.Generic.List[object]
    $nameOk = $name -match '^(?i)oem[0-9]+\.inf$'
    if (-not $nameOk) {
        $reasons.Add("its published name '$name' is not oem<N>.inf")
    }
    $checks.Add([ordered]@{ name = 'original name'; ok = $nameOk; detail = "$FxvadInfName, published as '$name' (oem<N>.inf expected)" })
    $provider = [string](Get-KitValue $p 'provider' '')
    $providerOk = $provider -ceq $FxvadProvider
    $checks.Add([ordered]@{ name = 'provider'; ok = $providerOk; detail = "'$provider', expected '$FxvadProvider'" })
    if (-not $providerOk) { $reasons.Add("its provider is '$provider', not '$FxvadProvider'") }
    $version = [string](Get-KitValue $p 'version' '')
    $date = [string](Get-KitValue $p 'date' '')
    $versionOk = ($version -ceq $FxvadVersion -and $date -ceq $FxvadDate)
    $checks.Add([ordered]@{ name = 'version and date'; ok = $versionOk; detail = "$version of $date, expected $FxvadVersion of $FxvadDate" })
    if (-not $versionOk) { $reasons.Add("it is $version of $date, not $FxvadVersion of $FxvadDate") }
    $hash = ''
    if ($nameOk -and $infSha256.ContainsKey($name.ToLowerInvariant())) {
        $hash = [string]$infSha256[$name.ToLowerInvariant()]
    }
    $hashOk = ($hash -ceq $FxvadPlacedInfSha256)
    $checks.Add([ordered]@{ name = 'INF SHA-256'; ok = $hashOk; detail = "%windir%\INF\$name is '$hash', expected the placed INF's $FxvadPlacedInfSha256" })
    if (-not $hashOk) { $reasons.Add("%windir%\INF\$name's SHA-256 is '$hash', not the placed INF's") }
    $present = @($devnodes | Where-Object { $_ })
    $presentNames = (@($present | ForEach-Object { Get-KitValue $_ 'instance' $_ })) -join ', '
    # Beyond the four checks: no device of the hardware id may use the package (pnputil without
    # /force would refuse it anyway). Printed as a check of its own, so that the list says why.
    $checks.Add([ordered]@{ name = "no $FxvadHardwareId device"; ok = ($present.Count -eq 0); detail = $(if ($present.Count -gt 0) { "present: $presentNames" } else { 'none present' }) })
    if ($present.Count -gt 0) {
        $reasons.Add("a $FxvadHardwareId device is still present ($presentNames), so the package is in use")
    }
    $result.checks = [object[]]$checks.ToArray()
    $result.reasons = [string[]]$reasons.ToArray()
    if ($reasons.Count -eq 0) {
        $result.action = 'delete'
    }
    return $result
}

# The roles (KitRoles) whose default is one of $endpointIds in the read $defaults (role -> id).
function Get-RolesOn($defaults, [string[]]$endpointIds) {
    $on = @()
    foreach ($role in $KitRoles) {
        $id = [string](Get-KitValue $defaults $role '')
        if ($id -and @($endpointIds | Where-Object { $_ -ieq $id }).Count -gt 0) {
            $on += $role
        }
    }
    return [string[]]$on
}

# The roles whose default differs between two reads (role -> id).
function Compare-KitDefaults($before, $after) {
    $differ = @()
    foreach ($role in $KitRoles) {
        if ([string](Get-KitValue $before $role '') -ine [string](Get-KitValue $after $role '')) {
            $differ += $role
        }
    }
    return [string[]]$differ
}

# The record's DefaultsBefore (MULTI_SZ "console=<id>" lines; crossfx_core::fxvad::DefaultsBefore)
# as role -> id ('' for none).
function ConvertFrom-DefaultsBeforeLines([string[]]$lines) {
    $map = [ordered]@{ console = ''; multimedia = ''; communications = '' }
    foreach ($line in @($lines)) {
        if ($line -and $line.Contains('=')) {
            $at = $line.IndexOf('=')
            $role = $line.Substring(0, $at).Trim().ToLowerInvariant()
            if ($map.Contains($role)) {
                $map[$role] = $line.Substring($at + 1).Trim()
            }
        }
    }
    return $map
}

# C4's comparison of the record's DefaultsBefore with the kit's own read before the install: the
# roles that differ (the divergence criterion of design section 3.2 item 9).
function Get-Session0Divergence($recordLines, $kitBefore) {
    $record = ConvertFrom-DefaultsBeforeLines ([string[]]@($recordLines))
    return @(Compare-KitDefaults $record $kitBefore)
}

# The keys a .reg export names ("[HKEY_...]" lines), and whether every one lies under the roots
# Phase D imports back: HKCU\Software\FxSound* and HKCU\Software\DFX. The HKLM DFX keys are only
# compared: the original's installer writes HKLM\SOFTWARE\DFX\23\devices (dfx_guid, the buffer
# size) from the endpoint it has just made, whose id may be new, and design section 8's Phase D
# leaves HKLM\Software\DFX\23 alone (wave 5 fix round 1, pb2).
function Get-RegFileKeys([string]$text) {
    return [string[]]@([regex]::Matches($text, '(?m)^\[-?([^\]\r\n]+)\]\s*$') | ForEach-Object { $_.Groups[1].Value })
}

function Test-RegKeyRestorable([string]$key) {
    $k = $key.Trim()
    $patterns = @(
        '^(?i)HKEY_CURRENT_USER\\Software\\FxSound[^\\]*(\\.*)?$',
        '^(?i)HKEY_CURRENT_USER\\Software\\DFX(\\.*)?$'
    )
    foreach ($pattern in $patterns) {
        if ($k -match $pattern) {
            return $true
        }
    }
    return $false
}

# The lines of a folder's hash list (the backup's backup-sha256.txt): "<sha256>  <relative path
# with />", sorted ordinally; $files maps the relative path to the SHA-256.
function Format-KitHashLines([System.Collections.IDictionary]$files) {
    $names = [string[]]@($files.Keys)
    [Array]::Sort($names, [System.StringComparer]::Ordinal)
    return (($names | ForEach-Object { "$($files[$_])  $_" }) -join "`n") + "`n"
}

function Get-KitFolderHashes([string]$folder, [string[]]$skip = @()) {
    $root = (Resolve-Path -LiteralPath $folder).Path.TrimEnd('\')
    $map = [ordered]@{}
    foreach ($file in @(Get-ChildItem -LiteralPath $root -Recurse -File -Force)) {
        $relative = $file.FullName.Substring($root.Length + 1).Replace('\', '/')
        if ($skip -contains $relative) {
            continue
        }
        $map[$relative] = Get-KitSha256 $file.FullName
    }
    return $map
}

function ConvertFrom-KitFolderHashList([string]$text) {
    $map = [ordered]@{}
    foreach ($line in $text.TrimEnd("`n").Split("`n")) {
        if (-not $line) { continue }
        if ($line -cnotmatch '^([0-9a-f]{64})  (.+)$') {
            throw "a hash list line is not in sha256sum's form: '$line'"
        }
        if ($Matches[2] -match '(^|/)\.\.(/|$)' -or $Matches[2].StartsWith('/') -or $Matches[2].Contains(':')) {
            throw "a hash list names a path outside its folder: '$($Matches[2])'"
        }
        $map[$Matches[2]] = $Matches[1]
    }
    return $map
}

# The test tone (the only sound any step plays): a sine of $hertz, $seconds long, at $dbfs dBFS,
# 16-bit PCM stereo at 48 kHz, with 20 ms fades; the WAV file's bytes. $hertz divides 48000, so
# one period's samples are computed and repeated (a sample loop in PowerShell would take minutes).
function New-KitToneBytes([double]$seconds = 10, [int]$hertz = 500, [double]$dbfs = -20) {
    $rate = 48000
    if ($hertz -le 0 -or ($rate % $hertz) -ne 0) {
        throw "the tone's frequency $hertz Hz does not divide $rate"
    }
    $period = $rate / $hertz
    $frames = [int]($seconds * $rate)
    $frames -= $frames % $period
    $amplitude = [Math]::Pow(10, $dbfs / 20) * 32767
    $frameBytes = 4
    $dataBytes = $frames * $frameBytes
    $bytes = New-Object byte[] (44 + $dataBytes)
    $ascii = [System.Text.Encoding]::ASCII
    $put = {
        param([int]$at, [byte[]]$value)
        [Array]::Copy($value, 0, $bytes, $at, $value.Length)
    }
    & $put 0 $ascii.GetBytes('RIFF')
    & $put 4 ([BitConverter]::GetBytes([int](36 + $dataBytes)))
    & $put 8 $ascii.GetBytes('WAVEfmt ')
    & $put 16 ([BitConverter]::GetBytes([int]16))
    & $put 20 ([BitConverter]::GetBytes([int16]1))
    & $put 22 ([BitConverter]::GetBytes([int16]2))
    & $put 24 ([BitConverter]::GetBytes([int]$rate))
    & $put 28 ([BitConverter]::GetBytes([int]($rate * $frameBytes)))
    & $put 32 ([BitConverter]::GetBytes([int16]$frameBytes))
    & $put 34 ([BitConverter]::GetBytes([int16]16))
    & $put 36 $ascii.GetBytes('data')
    & $put 40 ([BitConverter]::GetBytes([int]$dataBytes))
    # One period, both channels.
    $one = New-Object byte[] ($period * $frameBytes)
    for ($i = 0; $i -lt $period; $i++) {
        $sample = [BitConverter]::GetBytes([int16][Math]::Round($amplitude * [Math]::Sin(2 * [Math]::PI * $i / $period)))
        [Array]::Copy($sample, 0, $one, $i * 4, 2)
        [Array]::Copy($sample, 0, $one, $i * 4 + 2, 2)
    }
    for ($at = 44; $at -lt $bytes.Length; $at += $one.Length) {
        [Array]::Copy($one, 0, $bytes, $at, $one.Length)
    }
    # The fades, over the first and the last 20 ms.
    $fade = [int](0.02 * $rate)
    for ($i = 0; $i -lt $fade; $i++) {
        foreach ($frame in @($i, ($frames - 1 - $i))) {
            $gain = $i / $fade
            $at = 44 + $frame * $frameBytes
            $sample = [BitConverter]::GetBytes([int16][Math]::Round([BitConverter]::ToInt16($bytes, $at) * $gain))
            [Array]::Copy($sample, 0, $bytes, $at, 2)
            [Array]::Copy($sample, 0, $bytes, $at + 2, 2)
        }
    }
    return , $bytes
}

# ------------------------------------------------------------------- the record's rows (TOML)

function ConvertTo-KitTomlString([string]$text) {
    return '"' + $text.Replace('\', '\\').Replace('"', '\"') + '"'
}

function ConvertTo-KitTomlList([string[]]$items) {
    return '[' + ((@($items) | ForEach-Object { ConvertTo-KitTomlString $_ }) -join ', ') + ']'
}

# One step's output (its .json) from $outputs (label -> parsed object), or $null.
function Get-KitOutput($outputs, [string]$label) {
    if ($outputs.Contains($label)) {
        return $outputs[$label]
    }
    return $null
}

# What a row's steps say: the ones missing, the ones not ok, and the latest time.
function Get-RowSteps($outputs, [string[]]$labels) {
    $missing = @()
    $failed = @()
    $latest = [DateTime]::MinValue
    foreach ($label in $labels) {
        $o = Get-KitOutput $outputs $label
        if ($null -eq $o) {
            $missing += $label
            continue
        }
        if ([string](Get-KitValue $o 'result' '') -ne 'ok') {
            $failed += $label
        }
        $time = [string](Get-KitValue $o 'time_utc' '')
        $parsed = [DateTime]::MinValue
        if ($time -and [DateTime]::TryParse($time, [System.Globalization.CultureInfo]::InvariantCulture, [System.Globalization.DateTimeStyles]::AdjustToUniversal -bor [System.Globalization.DateTimeStyles]::AssumeUniversal, [ref]$parsed)) {
            if ($parsed -gt $latest) { $latest = $parsed }
        }
    }
    return @{ Missing = $missing; Failed = $failed; Latest = $latest }
}

function Get-FactOf($outputs, [string]$label, [string]$name, $default = $null) {
    return Get-KitValue (Get-KitValue (Get-KitOutput $outputs $label) 'facts' $null) $name $default
}

# Claude's verdict on the tone (out\tone-verdict.txt, written by Claude after the tone step with
# the volume mixer on screen): 'moved' when its line says crossfx_meter_moved = true (CrossFX's
# stream showed a level on the real device: the sound went through the driver), 'still' when
# false, 'missing' when there is no such file or line. T-M1 needs 'moved' (wave 5 fix round 1, pb4).
function ConvertFrom-KitToneVerdict([string]$text) {
    if (-not $text) {
        return 'missing'
    }
    $found = [regex]::Match($text, '(?m)^\s*crossfx_meter_moved\s*=\s*(true|false)\s*$')
    if (-not $found.Success) {
        return 'missing'
    }
    if ($found.Groups[1].Value -ceq 'true') {
        return 'moved'
    }
    return 'still'
}

# The rows T-M4, T-M1 and T-M6 of release-gate.toml (design section 7.4) from the steps' outputs
# ($outputs: label -> the parsed .json each step wrote, its latest run), kit-info.txt's text,
# $earlier (label -> the earlier runs of that step that were not ok, each "<result>: <reason>";
# named in the row's notes, so that a repeated step does not hide its first failure) and the
# text of Claude's tone verdict (ConvertFrom-KitToneVerdict). A row whose steps did not all run,
# or T-M1 without a verdict, stays pending; one with a step not ok, T-M1 with a defaults field
# false or with CrossFX's meter still, is failed. Returns @{ Text = the rows as TOML; Rows =
# label -> result }.
function New-KitRecordRows($outputs, [string]$kitInfo, $earlier = $null, [string]$toneVerdict = '') {
    $pre = Get-KitOutput $outputs '00-precheck'
    if ($null -eq $pre) {
        throw 'no 00-precheck output: the rows take the machine, memory integrity and Secure Boot from A0'
    }
    $preFacts = Get-KitValue $pre 'facts' $null
    $build = Get-KitCiBuild $kitInfo
    $machine = Get-KitMachineLine $preFacts
    $mi = [string](Get-KitValue $preFacts 'memory_integrity' '')
    $sb = [string](Get-KitValue $preFacts 'secure_boot' '')
    $sbNote = ''
    if ($sb -eq 'unsupported') {
        $sb = 'off'
        $sbNote = ' Secure Boot: not supported by the firmware (recorded as off).'
    }
    if (@('on', 'off') -notcontains $mi -or @('on', 'off') -notcontains $sb) {
        throw "A0 read memory integrity '$mi' and Secure Boot '$sb'; the record takes on or off"
    }
    $b6 = Get-KitOutput $outputs 'B6-delete-leftover'
    $leftover = $null
    if ($null -ne $b6) {
        $leftover = [bool](Get-FactOf $outputs 'B6-delete-leftover' 'leftover_fxsound_package' $false)
    }

    $plans = [ordered]@{
        'T-M4' = @('A1-setup-install', 'A1-stands-aside', 'A1-setup-uninstall', 'A2-msi-interactive', 'A2-msi-uninstall-interactive', 'A2-msi-silent', 'A2-msi-uninstall-silent')
        'T-M1' = @('C1-setup-install', 'C1-start-crossfx', 'tone', 'C4-msi-interactive', 'C4-first-start-interactive', 'C4-msi-silent-addlocal', 'C4-first-start-addlocal', 'C4-msi-silent-plain')
        'T-M6' = @('C3-setup-uninstall', 'C4-msi-uninstall-interactive', 'C4-msi-uninstall-addlocal', 'C4-msi-uninstall-plain')
    }
    $tone = ConvertFrom-KitToneVerdict $toneVerdict
    $lines = New-Object System.Collections.Generic.List[string]
    $results = [ordered]@{}
    foreach ($id in $plans.Keys) {
        $steps = Get-RowSteps $outputs $plans[$id]
        [void]$lines.Add('[[check]]')
        [void]$lines.Add("id = `"$id`"")
        if ($steps.Missing.Count -gt 0 -or ($id -ne 'T-M4' -and $null -eq $leftover) -or ($id -eq 'T-M1' -and $tone -eq 'missing')) {
            $why = @($steps.Missing)
            if ($id -ne 'T-M4' -and $null -eq $leftover) { $why += 'B6-delete-leftover' }
            if ($id -eq 'T-M1' -and $tone -eq 'missing') { $why += 'tone-verdict.txt' }
            [void]$lines.Add('result = "pending"')
            [void]$lines.Add("# not run yet: $($why -join ', ')")
            [void]$lines.Add('')
            $results[$id] = 'pending'
            continue
        }
        $result = 'passed'
        $notes = New-Object System.Collections.Generic.List[string]
        if ($steps.Failed.Count -gt 0) {
            $result = 'failed'
            $notes.Add("Not ok: $($steps.Failed -join ', ').")
        }
        $extra = New-Object System.Collections.Generic.List[string]
        if ($id -eq 'T-M1') {
            $movedSetup = [string[]]@(Get-KitList (Get-FactOf $outputs 'C1-setup-install' 'defaults_moved' $null))
            $restoredSetup = [bool](Get-FactOf $outputs 'C1-setup-install' 'defaults_restored' $false)
            $movedInteractive = [string[]]@(Get-KitList (Get-FactOf $outputs 'C4-msi-interactive' 'defaults_moved' $null))
            $movedAddlocal = [string[]]@(Get-KitList (Get-FactOf $outputs 'C4-msi-silent-addlocal' 'defaults_moved' $null))
            $diverged = @()
            $restoredMsi = $true
            foreach ($kind in @('interactive', 'addlocal')) {
                $install = if ($kind -eq 'interactive') { 'C4-msi-interactive' } else { 'C4-msi-silent-addlocal' }
                if (-not [bool](Get-FactOf $outputs $install 'session0_matches_user' $false)) {
                    $diverged += $kind
                }
                if (-not [bool](Get-FactOf $outputs $install 'defaults_restore_pending' $false)) {
                    $restoredMsi = $false
                }
                if (-not [bool](Get-FactOf $outputs "C4-first-start-$kind" 'one_shot_ok' $false)) {
                    $restoredMsi = $false
                }
            }
            $sessionMatches = ($diverged.Count -eq 0)
            if (-not ($restoredSetup -and $restoredMsi -and $sessionMatches)) {
                $result = 'failed'
                $notes.Add("D28: defaults_restored_setup $($restoredSetup.ToString().ToLowerInvariant()), defaults_restored_msi $($restoredMsi.ToString().ToLowerInvariant()), msi_session0_matches_user $($sessionMatches.ToString().ToLowerInvariant()).")
            }
            [void]$extra.Add("defaults_moved_setup = $(ConvertTo-KitTomlList $movedSetup)")
            [void]$extra.Add("defaults_restored_setup = $($restoredSetup.ToString().ToLowerInvariant())")
            [void]$extra.Add("defaults_moved_msi_interactive = $(ConvertTo-KitTomlList $movedInteractive)")
            [void]$extra.Add("defaults_moved_msi_addlocal = $(ConvertTo-KitTomlList $movedAddlocal)")
            [void]$extra.Add("defaults_restored_msi = $($restoredMsi.ToString().ToLowerInvariant())")
            [void]$extra.Add("msi_session0_matches_user = $($sessionMatches.ToString().ToLowerInvariant())")
            [void]$extra.Add("msi_session0_diverged_in = $(ConvertTo-KitTomlList ([string[]]$diverged))")
            $e1 = [string](Get-FactOf $outputs 'C1-setup-install' 'e1' '')
            if ($e1) { $notes.Add("C1's E1: $e1.") }
            if ($tone -eq 'moved') {
                $notes.Add("Tone: CrossFX's stream showed a level on the real device in the volume mixer, so the sound went through the driver.")
            } else {
                $result = 'failed'
                $notes.Add('Tone: CrossFX''s meter on the real device stayed still, so the sound did not go through the driver.')
            }
        }
        if ($id -ne 'T-M4') {
            $published = [string](Get-FactOf $outputs 'B6-delete-leftover' 'published' '')
            if ($leftover) {
                $notes.Add("B6 deleted nothing ($(Get-FactOf $outputs 'B6-delete-leftover' 'reason' '')); the leftover package stays.")
            } elseif ($published) {
                $notes.Add("B6 deleted the leftover package $published before C1.")
            } else {
                $notes.Add('The original FxSound''s uninstall left no fxvad.inf package.')
            }
        }
        $repeated = @()
        foreach ($label in $plans[$id]) {
            foreach ($run in @(Get-KitList (Get-KitValue $earlier $label $null))) {
                $repeated += "$label ($run)"
            }
        }
        if ($repeated.Count -gt 0) {
            $notes.Add("Earlier runs not ok, repeated since: $($repeated -join '; ').")
        }
        if ($result -eq 'passed') {
            $notes.Insert(0,'Every step as planned (the short driver check, AGENTS.md section 2.10, run by Claude).')
        }
        $notesText = (($notes -join ' ') + $sbNote).Trim()
        $date = if ($steps.Latest -gt [DateTime]::MinValue) { Get-BakuDate $steps.Latest } else { Get-BakuDate ([DateTime]::UtcNow) }
        [void]$lines.Add('installer = ["setup", "msi"]')
        [void]$lines.Add("result = `"$result`"")
        [void]$lines.Add("date = `"$date`"")
        [void]$lines.Add("machine = $(ConvertTo-KitTomlString $machine)")
        [void]$lines.Add("crossfx_build = $(ConvertTo-KitTomlString $build)")
        [void]$lines.Add('apo_step = false')
        [void]$lines.Add("memory_integrity = `"$mi`"")
        [void]$lines.Add("secure_boot = `"$sb`"")
        if ($id -ne 'T-M4') {
            [void]$lines.Add("leftover_fxsound_package = $($leftover.ToString().ToLowerInvariant())")
        }
        foreach ($line in $extra) { [void]$lines.Add($line) }
        [void]$lines.Add("notes = $(ConvertTo-KitTomlString $notesText)")
        [void]$lines.Add('')
        $results[$id] = $result
    }
    return @{ Text = (($lines -join "`n").TrimEnd("`n") + "`n"); Rows = $results }
}

# ----------------------------------------------------------------- reads of the system (read-only)

# The native reads PowerShell has no cmdlet for: a process's integrity level and the default
# render endpoint of a role (IMMDeviceEnumerator::GetDefaultAudioEndpoint, its id only). Compiled
# on first use, never on dot-sourcing.
function Initialize-KitNative {
    if ('CrossFxGateKit.Native' -as [type]) {
        return
    }
    Add-Type -Language CSharp -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
namespace CrossFxGateKit {
    [ComImport, Guid("A95664D2-9614-4F35-A746-DE8DB63617E6"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDeviceEnumerator {
        [PreserveSig] int EnumAudioEndpoints(int dataFlow, int stateMask, out IntPtr devices);
        [PreserveSig] int GetDefaultAudioEndpoint(int dataFlow, int role, out IMMDevice endpoint);
    }
    [ComImport, Guid("D666063F-1587-4E43-81F1-B948E807363F"), InterfaceType(ComInterfaceType.InterfaceIsIUnknown)]
    interface IMMDevice {
        [PreserveSig] int Activate(ref Guid iid, int context, IntPtr parameters, out IntPtr result);
        [PreserveSig] int OpenPropertyStore(int access, out IntPtr store);
        [PreserveSig] int GetId([MarshalAs(UnmanagedType.LPWStr)] out string id);
    }
    [ComImport, Guid("BCDE0395-E52F-467C-8E3D-C4579291692E")]
    class MMDeviceEnumeratorObject { }
    public static class Native {
        // The default render endpoint's id for the role (0 console, 1 multimedia, 2
        // communications); "" when there is none. Reads only.
        public static string DefaultRender(int role) {
            IMMDeviceEnumerator e = (IMMDeviceEnumerator)(new MMDeviceEnumeratorObject());
            try {
                IMMDevice d;
                int hr = e.GetDefaultAudioEndpoint(0, role, out d);
                if (hr == unchecked((int)0x80070490)) return "";
                if (hr != 0) Marshal.ThrowExceptionForHR(hr);
                try {
                    string id;
                    hr = d.GetId(out id);
                    if (hr != 0) Marshal.ThrowExceptionForHR(hr);
                    return id;
                } finally { Marshal.ReleaseComObject(d); }
            } finally { Marshal.ReleaseComObject(e); }
        }
        [DllImport("kernel32.dll", SetLastError = true)] static extern IntPtr OpenProcess(uint access, bool inherit, int pid);
        [DllImport("kernel32.dll")] static extern bool CloseHandle(IntPtr handle);
        [DllImport("advapi32.dll", SetLastError = true)] static extern bool OpenProcessToken(IntPtr process, uint access, out IntPtr token);
        [DllImport("advapi32.dll", SetLastError = true)] static extern bool GetTokenInformation(IntPtr token, int infoClass, IntPtr info, int length, out int returned);
        [DllImport("advapi32.dll")] static extern IntPtr GetSidSubAuthorityCount(IntPtr sid);
        [DllImport("advapi32.dll")] static extern IntPtr GetSidSubAuthority(IntPtr sid, uint index);
        [DllImport("kernel32.dll", CharSet = CharSet.Unicode)] static extern int GetPackageFullName(IntPtr process, ref uint length, System.Text.StringBuilder name);
        // The package full name of a process: "" when it has no package identity
        // (APPMODEL_ERROR_NO_PACKAGE, 15700), null when it cannot be read (no access, or another
        // error). Reads only.
        public static string PackageOfProcess(int pid) {
            IntPtr process = OpenProcess(0x1000, false, pid);
            if (process == IntPtr.Zero) return null;
            try {
                uint length = 0;
                int code = GetPackageFullName(process, ref length, null);
                if (code == 15700) return "";
                if (code != 122) return null; // ERROR_INSUFFICIENT_BUFFER: there is a package
                System.Text.StringBuilder text = new System.Text.StringBuilder((int)length);
                code = GetPackageFullName(process, ref length, text);
                return code == 0 ? text.ToString() : null;
            } finally { CloseHandle(process); }
        }
        // The RID of the process's integrity label (0x2000 medium, 0x3000 high, 0x4000 system);
        // -1 when it cannot be read.
        public static int IntegrityRid(int pid) {
            IntPtr process = OpenProcess(0x1000, false, pid);
            if (process == IntPtr.Zero) return -1;
            try {
                IntPtr token;
                if (!OpenProcessToken(process, 8, out token)) return -1;
                try {
                    int length;
                    GetTokenInformation(token, 25, IntPtr.Zero, 0, out length);
                    if (length <= 0) return -1;
                    IntPtr buffer = Marshal.AllocHGlobal(length);
                    try {
                        if (!GetTokenInformation(token, 25, buffer, length, out length)) return -1;
                        IntPtr sid = Marshal.ReadIntPtr(buffer);
                        int count = Marshal.ReadByte(GetSidSubAuthorityCount(sid));
                        return Marshal.ReadInt32(GetSidSubAuthority(sid, (uint)(count - 1)));
                    } finally { Marshal.FreeHGlobal(buffer); }
                } finally { CloseHandle(token); }
            } finally { CloseHandle(process); }
        }
    }
}
'@
}

function Get-KitIntegrity([int]$processId) {
    Initialize-KitNative
    return [CrossFxGateKit.Native]::IntegrityRid($processId)
}

# The package full name of a process: '' for none, $null when it cannot be read.
function Read-KitProcessPackage([int]$processId) {
    Initialize-KitNative
    return [CrossFxGateKit.Native]::PackageOfProcess($processId)
}

# Every process of this computer by id: its id, its parent's id, its name and its creation time.
function Read-KitProcessTable {
    $table = @{}
    foreach ($process in @(Get-CimInstance -ClassName Win32_Process)) {
        $table[[int]$process.ProcessId] = [pscustomobject]@{ Id = [int]$process.ProcessId; Parent = [int]$process.ParentProcessId; Name = [string]$process.Name; Created = $process.CreationDate }
    }
    return $table
}

# What the processes above $start, going up through the parents in $table, say about where it was
# started ($packageOf takes a process id and answers as Read-KitProcessPackage does): the nearest
# process that has a package identity, as an object with Id, Name, Package and Unknown = ''; $null
# when none has and the chain ends at a process Windows starts outside every package
# ($KitOutsideRoots: the parent of explorer.exe, userinit.exe, has ended; the system's own tree
# ends under wininit.exe); and an object with Package = '' and Unknown = the reason when it cannot
# tell: a parent that is not running (a launcher that ended: the process still has the package's
# private view, which it got at its start), a parent that started after its child (the parent
# ended and its id went to another process), a loop, more than 64 parents, or a process whose
# package cannot be read (a root's does not matter: it cannot have one). Id and Name are those of
# the process the walk stopped at.
function Find-KitPackagedAncestor($table, [int]$start, [scriptblock]$packageOf) {
    $seen = @{}
    $id = $start
    $child = $null
    $top = $null
    $reason = ''
    $ended = $false
    for ($hops = 0; $hops -lt 64; $hops++) {
        if ($seen.ContainsKey($id)) {
            $reason = 'the chain of parents loops'
            $ended = $true
            break
        }
        if (-not $table.ContainsKey($id)) {
            $reason = "its parent (process $id) is not running"
            $ended = $true
            break
        }
        $process = $table[$id]
        if ($null -ne $child -and $null -ne $child.Created -and $null -ne $process.Created -and $process.Created -gt $child.Created) {
            $reason = "its parent (process $id) started after it, so that id belongs to another process"
            $ended = $true
            break
        }
        $seen[$id] = $true
        $top = $process
        $package = & $packageOf $id
        if ($package) {
            return [pscustomobject]@{ Id = $id; Name = [string]$process.Name; Package = [string]$package; Unknown = '' }
        }
        if ($null -eq $package -and $KitOutsideRoots -notcontains ([string]$process.Name).ToLowerInvariant()) {
            $reason = "the package of process $id could not be read"
            break
        }
        $child = $process
        $id = $process.Parent
    }
    if ($ended -and $null -ne $top -and $KitOutsideRoots -contains ([string]$top.Name).ToLowerInvariant()) {
        return $null
    }
    if (-not $reason) {
        $reason = 'there are more than 64 parents'
    }
    return [pscustomobject]@{ Id = $(if ($null -ne $top) { $top.Id } else { $start }); Name = $(if ($null -ne $top) { [string]$top.Name } else { '' }); Package = ''; Unknown = $reason }
}

# What stops a step that touches the user's profile and HKCU (the $KitProfileSteps) from running
# when it is under an app package or cannot tell, or '' when it may run. Pure: it takes
# Find-KitPackagedAncestor's answer.
function Get-KitPackageProblem($ancestor) {
    if ($null -eq $ancestor) {
        return ''
    }
    # How to start the step instead. A double-click or explorer.exe puts a window on the desktop
    # Claude clicks in. A process made through WMI (Win32_Process Create) belongs to the session of
    # the caller: Claude's own shell is in the desktop's session, but a call from a service or over
    # the network is in session 0, where nobody can click, and the two steps that run an
    # uninstaller (A1-setup-uninstall, C3-setup-uninstall) would wait their 30 minutes. So WMI is
    # only for the steps that need no clicks.
    $start = "by a double-click in Explorer or by explorer.exe `"<file>.cmd`" from the shell"
    $wmi = "it may be run through WMI (Win32_Process Create) only if it needs no clicks (B3-backup-fxsound, D2-restore-fxsound-data, D8-check, C1-start-crossfx, C4-first-start), because a window made through WMI is in the caller's session, which for a service or a remote call is session 0, where nobody can click it: A1-setup-uninstall and C3-setup-uninstall, whose uninstaller needs clicks, are started only $start"
    if (-not $ancestor.Package) {
        return "this step cannot tell whether it was started from inside an app package: the chain of processes above it stops at $($ancestor.Name) (process $($ancestor.Id)), because $($ancestor.Unknown); a program that a launcher inside the Claude app's package started and that outlived it has the package's private copy of %APPDATA%, %LOCALAPPDATA% and HKCU, which shadows the real ones, and a step that touches the user's profile must not guess; run this step $start; $wmi"
    }
    return "this step was started from inside the app package $($ancestor.Package) (by $($ancestor.Name), process $($ancestor.Id), or a program that it started): %APPDATA%, %LOCALAPPDATA% and HKCU there are a private copy that shadows the real ones, so the step would read or write the wrong profile and check it through the same view; run this step $start, not by cmd /c from the Claude app's shell; $wmi"
}

# The package identity above this very process, for Assert-KitProtected.
function Get-KitPackagedAncestorOfThisProcess {
    return (Find-KitPackagedAncestor (Read-KitProcessTable) $PID { param([int]$processId) Read-KitProcessPackage $processId })
}

# The three default render endpoints: role -> endpoint id ('' for none).
function Read-KitDefaults {
    Initialize-KitNative
    $map = [ordered]@{}
    for ($i = 0; $i -lt 3; $i++) {
        $map[$KitRoles[$i]] = [CrossFxGateKit.Native]::DefaultRender($i)
    }
    return $map
}

# The present audio endpoints: endpoint id -> friendly name (as the Sound control panel shows it).
function Read-KitEndpointNames {
    $names = [ordered]@{}
    foreach ($device in @(Get-PnpDevice -Class AudioEndpoint -PresentOnly -ErrorAction SilentlyContinue)) {
        $instance = [string]$device.InstanceId
        $at = $instance.LastIndexOf('\')
        if ($at -ge 0) {
            $names[$instance.Substring($at + 1).ToLowerInvariant()] = [string]$device.FriendlyName
        }
    }
    return $names
}

# The render endpoints whose names name the driver (FxSound Audio Enhancer, DFX Audio Enhancer).
function Get-FxvadEndpointIds($names) {
    $ids = @()
    foreach ($id in @($names.Keys)) {
        $name = ([string]$names[$id]).ToLowerInvariant()
        if ($id -like '{0.0.0.*' -and @($FxvadEndpointNames | Where-Object { $name.Contains($_) }).Count -gt 0) {
            $ids += $id
        }
    }
    return [string[]]$ids
}

# The present devnodes of the driver's hardware id (any spelling): instance, name, status, problem.
function Read-FxvadDevnodes {
    return @(Get-CimInstance -ClassName Win32_PnPEntity |
        Where-Object { $_.HardwareID -and (@($_.HardwareID) -contains $FxvadHardwareId) } |
        Sort-Object DeviceID |
        ForEach-Object {
            [ordered]@{
                instance = [string]$_.DeviceID
                name     = [string]$_.Name
                status   = [string]$_.Status
                problem  = [int]$_.ConfigManagerErrorCode
            }
        })
}

# The driver store's fxvad.inf packages (DISM's view, not pnputil's localized text).
function Read-FxvadPackages {
    return @(Get-WindowsDriver -Online |
        Where-Object { $_.OriginalFileName -and ((Split-Path -Leaf $_.OriginalFileName) -ieq $FxvadInfName) } |
        Sort-Object Driver |
        ForEach-Object { New-KitPackage ([string]$_.Driver) ([string]$_.OriginalFileName) ([string]$_.ProviderName) ([string]$_.Version) (ConvertTo-KitIsoDate $_.Date) })
}

# A value under HKLM through the 64-bit view, or $null.
function Read-KitHklmValue([string]$subKey, [string]$name) {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $base.OpenSubKey($subKey)
        if ($null -eq $key) { return $null }
        try { return $key.GetValue($name, $null) } finally { $key.Dispose() }
    } finally {
        $base.Dispose()
    }
}

# Whether a key under HKLM exists (64-bit view); read only.
function Test-KitHklmKey([string]$subKey) {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $base.OpenSubKey($subKey)
        if ($null -eq $key) { return $false }
        $key.Dispose()
        return $true
    } finally {
        $base.Dispose()
    }
}

# Every value of CrossFX's record (HKLM\SOFTWARE\CrossFX\Fxvad), or $null without one.
function Read-KitRecord {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $base.OpenSubKey($CrossFxRecordKey)
        if ($null -eq $key) { return $null }
        try {
            $map = [ordered]@{}
            foreach ($name in @($key.GetValueNames() | Sort-Object)) {
                $value = $key.GetValue($name, $null)
                if ($value -is [string[]]) { $map[$name] = [string[]]$value } else { $map[$name] = $value }
            }
            return $map
        } finally { $key.Dispose() }
    } finally {
        $base.Dispose()
    }
}

# CrossFX's Apps and Features entries.
function Read-CrossFxEntries {
    $keys = @('HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*', 'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*')
    return @(Get-ItemProperty -Path $keys -ErrorAction SilentlyContinue |
        Where-Object { $_.PSObject.Properties['DisplayName'] -and $_.DisplayName -eq $CrossFxProduct } |
        ForEach-Object { [ordered]@{ version = [string](Get-KitValue $_ 'DisplayVersion' ''); key = [string]$_.PSChildName } })
}

# The original FxSound's registrations with Windows Installer, by its upgrade code: product code
# and version of each. Asked of Windows Installer only (AGENTS.md section 2.4).
function Read-FxsoundRegistration {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $related = [System.__ComObject].InvokeMember('RelatedProducts', [System.Reflection.BindingFlags]::GetProperty, $null, $installer, @($FxsoundUpgradeCode))
    $found = @()
    foreach ($code in @($related)) {
        if (-not $code) { continue }
        $version = ''
        try {
            $version = [string][System.__ComObject].InvokeMember('ProductInfo', [System.Reflection.BindingFlags]::GetProperty, $null, $installer, @([string]$code, 'VersionString'))
        } catch {
            $version = ''
        }
        $found += [ordered]@{ product_code = [string]$code; version = $version }
    }
    return $found
}

# The original FxSound's running processes (its program by path), as PIDs.
function Read-FxsoundProcesses {
    return [int[]]@(Get-Process -Name $FxsoundProcessName -ErrorAction SilentlyContinue |
        Where-Object { $_.Path -and ($_.Path -ieq $FxsoundExe) } | ForEach-Object { $_.Id })
}

function Read-CrossFxProcesses {
    return [int[]]@(Get-Process -Name 'crossfx' -ErrorAction SilentlyContinue | ForEach-Object { $_.Id })
}

# The user's SID (the account every step runs as).
function Get-KitUserSid {
    return [System.Security.Principal.WindowsIdentity]::GetCurrent().User.Value
}
