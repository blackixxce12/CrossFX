<#
.SYNOPSIS
    One step of the driver gate's short check on the owner's PC (driver design rev 3, section 8,
    as the owner's decisions of 2026-12-01 reduce it; package W9). Each <step>.cmd beside this
    file runs it with its own name.

.DESCRIPTION
    Claude runs the sitting itself (AGENTS.md section 2.10, 2026-12-01): from its elevated shell
    (cmd /c "<kit>\<step>.cmd", except the steps named below) or by a double-click in Explorer.
    So no step waits for a key or for typed input: each runs to its end by itself, takes every
    value from fixed paths and the earlier steps' output files, writes its log and its facts under
    the protected kit folder's out\ (<label>.txt and <label>.json; an earlier run's files are kept
    with a time stamp), and ends with one last line, "<step>: done" (exit code 0) or
    "<step>: STOPPED - <reason>" (exit code 1). An unexpected state stops the step before it
    changes anything; a check that does not hold after a step's action stops it too and says
    which.

    Every step but 01-protect-kit runs only from C:\ProgramData\CrossFX-Checks\fxvad\ (the
    protected copy 01-protect-kit makes), at High integrity, and first checks the folder's DACL,
    its own .cmd, this file, kit-common.ps1 and every kit file it uses against the protected
    kit-sha256.txt.

    Not every step may run from Claude's shell. The Claude app is an MSIX package: its shells,
    and every program they start, see a private copy of %APPDATA%, %LOCALAPPDATA% and HKCU that
    shadows the real ones (AGENTS.md section 6), so a step run there would read the wrong profile,
    or write the backup back into the private copy and then check it through the same view; and
    what it deletes from HKCU stays in the real one (a file it deletes is gone for real). A
    step that reads or writes the user's profile or HKCU, or starts the program that does
    (kit-common.ps1's $KitProfileSteps: B3-backup-fxsound, D2-restore-fxsound-data, D8-check,
    C1-start-crossfx, C4-first-start, and the two that run the setup program's uninstaller,
    A1-setup-uninstall and C3-setup-uninstall) refuses when it or a process above it has a
    package identity (the app's own processes do; the shells below them report none, yet get the
    private copy, so the check walks up the parents), and also when it cannot tell: when the
    chain of parents breaks before it reaches explorer.exe or the system's own tree (a launcher
    that ended: its child keeps the private copy it got at its start), or a process's package
    cannot be read. Run it by a double-click in Explorer or by explorer.exe "<kit>\<step>.cmd" from
    the shell, and read its out\ files. Through WMI (Win32_Process Create) run only a step that
    needs no clicks (B3-backup-fxsound, D2-restore-fxsound-data, D8-check, C1-start-crossfx,
    C4-first-start): a window made through WMI is in the caller's session, which for a service or a
    remote call is session 0, where nobody can click it, so A1-setup-uninstall and
    C3-setup-uninstall, whose uninstaller needs clicks (Claude answers its questions) and would
    wait its 30 minutes, are started only by a double-click or explorer.exe.

    What a step may change on the PC, and nothing else: the installers it runs (CrossFX's gate
    build; the original FxSound's uninstall and reinstall by AGENTS.md section 2.4), B6's one
    pnputil /delete-driver without /force after its four checks, Phase D's copy-back of the
    original's data under its own places, and the test tone (the only sound a step plays). No
    step switches Secure Boot or memory integrity, changes a default device, cleans the original's
    other leftovers (HKLM\Software\DFX\23, the power-request override) or downloads anything.

    Windows PowerShell 5.1. ASCII only.

.PARAMETER Step
    The step's name (kit-common.ps1's $KitSteps; the .cmd's name).
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$Step
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
. (Join-Path $PSScriptRoot 'kit-common.ps1')

$script:KitRoot = $PSScriptRoot.TrimEnd('\')
$script:OutDir = Join-Path $KitProtectedRoot 'out'
$script:Label = $Step
$script:Lines = New-Object System.Collections.Generic.List[string]
$script:Checks = New-Object System.Collections.Generic.List[object]
$script:Facts = [ordered]@{}
$script:StartUtc = [DateTime]::UtcNow
$script:List = $null
# Set by a step that refuses without writing its output (00-precheck after B3).
$script:KeepOutputs = $false

# ------------------------------------------------------------------------------- the framework

function Write-KitLine([string]$text) {
    $script:Lines.Add($text)
    Write-Host (ConvertTo-KitAscii $text)
}

function Stop-KitStep([string]$reason) {
    throw (New-Object System.Exception ("KITSTOP: $reason"))
}

function Set-KitFact([string]$name, $value) {
    $script:Facts[$name] = $value
}

# A check of what a step did: kept in the output; a failed one stops the step at its end.
function Add-KitCheck([string]$name, [bool]$ok, [string]$detail = '') {
    $script:Checks.Add([ordered]@{ name = $name; ok = $ok; detail = $detail })
    $mark = if ($ok) { 'ok  ' } else { 'FAIL' }
    if ($detail) { Write-KitLine "  $mark $name ($detail)" } else { Write-KitLine "  $mark $name" }
}

function Test-SamePath([string]$a, [string]$b) {
    return ([System.IO.Path]::GetFullPath($a).TrimEnd('\') -ieq [System.IO.Path]::GetFullPath($b).TrimEnd('\'))
}

# The step's output files: <label>.txt (the log) and <label>.json (step, label, time, result,
# reason, checks, facts). An earlier run's pair is kept with its time stamp.
function Save-KitOutput([string]$result, [string]$reason, [string]$last) {
    if ($Step -eq '99-remove-kit' -or $script:KeepOutputs) {
        return
    }
    $dir = $script:OutDir
    if (-not (Test-Path -LiteralPath $dir -PathType Container)) {
        # 01-protect-kit before the protected folder exists: beside the delivered kit.
        $dir = $script:KitRoot
    }
    $stamp = $script:StartUtc.ToString('yyyyMMddTHHmmssZ')
    foreach ($ext in @('txt', 'json')) {
        $path = Join-Path $dir "$($script:Label).$ext"
        if (Test-Path -LiteralPath $path) {
            $old = (Get-Item -LiteralPath $path).LastWriteTimeUtc.ToString('yyyyMMddTHHmmssZ')
            Move-Item -LiteralPath $path -Destination (Join-Path $dir "$($script:Label).$old.$ext") -Force
        }
    }
    $json = [ordered]@{
        step     = $Step
        label    = $script:Label
        time_utc = $script:StartUtc.ToString('yyyy-MM-ddTHH:mm:ssZ')
        end_utc  = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ')
        result   = $result
        reason   = $reason
        checks   = [object[]]$script:Checks.ToArray()
        facts    = $script:Facts
    }
    $utf8 = New-Object System.Text.UTF8Encoding $false
    [System.IO.File]::WriteAllText((Join-Path $dir "$($script:Label).json"), ($json | ConvertTo-Json -Depth 12), $utf8)
    [System.IO.File]::WriteAllText((Join-Path $dir "$($script:Label).txt"), ((@($script:Lines) + @($last)) -join "`r`n") + "`r`n", $utf8)
}

# The protected folder's DACL as 01-protect-kit sets it: protected (nothing inherited), owned by
# Administrators or SYSTEM, full control only for SYSTEM and Administrators, Users read and
# execute at most. Returns what differs.
function Get-KitDaclProblems([string]$path) {
    $problems = @()
    $item = Get-Item -LiteralPath $path -Force
    if ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
        return @("$path is a reparse point")
    }
    $acl = Get-Acl -LiteralPath $path
    if (-not $acl.AreAccessRulesProtected) {
        $problems += "$path inherits access rules"
    }
    $owner = $acl.GetOwner([System.Security.Principal.SecurityIdentifier]).Value
    if (@('S-1-5-32-544', 'S-1-5-18') -notcontains $owner) {
        $problems += "$path is owned by $owner"
    }
    $readOnly = [int]([System.Security.AccessControl.FileSystemRights]::ReadAndExecute -bor [System.Security.AccessControl.FileSystemRights]::Synchronize)
    foreach ($rule in @($acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier]))) {
        if ($rule.AccessControlType -ne [System.Security.AccessControl.AccessControlType]::Allow) {
            continue
        }
        $sid = $rule.IdentityReference.Value
        if (@('S-1-5-18', 'S-1-5-32-544') -contains $sid) {
            continue
        }
        if ($sid -eq 'S-1-5-32-545' -and (([int]$rule.FileSystemRights) -band (-bnot $readOnly)) -eq 0) {
            continue
        }
        $problems += "$path allows $sid $($rule.FileSystemRights)"
    }
    return [string[]]$problems
}

function New-KitDirectorySecurity {
    $security = New-Object System.Security.AccessControl.DirectorySecurity
    $security.SetAccessRuleProtection($true, $false)
    $security.SetOwner((New-Object System.Security.Principal.SecurityIdentifier 'S-1-5-32-544'))
    foreach ($pair in @(@('S-1-5-18', 'FullControl'), @('S-1-5-32-544', 'FullControl'), @('S-1-5-32-545', 'ReadAndExecute'))) {
        $rule = New-Object System.Security.AccessControl.FileSystemAccessRule (
            (New-Object System.Security.Principal.SecurityIdentifier $pair[0]),
            [System.Security.AccessControl.FileSystemRights]$pair[1],
            [System.Security.AccessControl.InheritanceFlags]'ContainerInherit, ObjectInherit',
            [System.Security.AccessControl.PropagationFlags]::None,
            [System.Security.AccessControl.AccessControlType]::Allow)
        $security.AddAccessRule($rule)
    }
    return $security
}

function Read-KitListText([string]$path) {
    $bytes = Read-KitSharedBytes $path
    return (New-Object System.Text.UTF8Encoding $false, $true).GetString($bytes)
}

# The protected kit, before a step does anything (design section 8, "Step 01"): this step runs
# from the protected folder, at High integrity; the folder's DACL is 01-protect-kit's; the
# protected list is the one 01-protect-kit copied; this step's .cmd, this file, kit-common.ps1 and
# $inputs are the files the list names.
function Assert-KitProtected([string[]]$inputs = @(), [switch]$AnyIntegrity) {
    if (-not (Test-SamePath $script:KitRoot $KitProtectedRoot)) {
        Stop-KitStep "this step runs only from $KitProtectedRoot (01-protect-kit copies the kit there); it runs from $($script:KitRoot)"
    }
    if ($KitProfileSteps -contains $Step) {
        $problem = Get-KitPackageProblem (Get-KitPackagedAncestorOfThisProcess)
        if ($problem) {
            Stop-KitStep $problem
        }
    }
    if (-not $AnyIntegrity) {
        $rid = Get-KitIntegrity $PID
        if ($rid -lt $IntegrityHigh) {
            Stop-KitStep "this step runs below High integrity (RID 0x$($rid.ToString('x'))): run it elevated, in the PC's normal state"
        }
    }
    foreach ($folder in @($KitChecksRoot, $KitProtectedRoot)) {
        $problems = @(Get-KitDaclProblems $folder)
        if ($folder -eq $KitChecksRoot) {
            $problems = @($problems | Where-Object { $_ -match 'reparse point' })
        }
        if ($problems.Count -gt 0) {
            Stop-KitStep "the protected folder is not as 01-protect-kit left it: $($problems -join '; ')"
        }
    }
    $listPath = Join-Path $KitProtectedRoot $KitHashListName
    $script:List = ConvertFrom-KitHashList (Read-KitListText $listPath)
    $protect = Read-KitStepOutput '01-protect-kit' -Required
    $listSha = Get-KitSha256 $listPath
    if ($listSha -ne [string](Get-KitValue (Get-KitValue $protect 'facts' $null) 'list_sha256' '')) {
        Stop-KitStep "the protected $KitHashListName ($listSha) is not the list 01-protect-kit copied"
    }
    foreach ($name in @("$Step.cmd", 'kit-step.ps1', 'kit-common.ps1') + @($inputs)) {
        [void](Get-KitFile $name)
    }
    Write-KitLine "the protected kit: $KitProtectedRoot, $KitHashListName $listSha; this step's files match it"
}

# A file of the protected kit, checked against the protected list right before it is used.
function Get-KitFile([string]$name) {
    if (-not $script:List.Contains($name)) {
        Stop-KitStep "$KitHashListName does not list $name"
    }
    $path = Join-Path $KitProtectedRoot $name
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        Stop-KitStep "$path is missing"
    }
    $sha = Get-KitSha256 $path
    if ($sha -ne $script:List[$name]) {
        Stop-KitStep "$name is not the file $KitHashListName lists (SHA-256 $sha)"
    }
    return $path
}

# The gate's setup program and .msi of the protected kit, checked.
function Get-KitInstallers {
    $names = Get-KitInstallerNames ([string[]]@($script:List.Keys))
    return @{ Version = $names.Version; Setup = (Get-KitFile $names.Setup); Msi = (Get-KitFile $names.Msi) }
}

# An earlier step's output (<label>.json in out\), or $null.
function Read-KitStepOutput([string]$label, [switch]$Required) {
    $path = Join-Path $script:OutDir "$label.json"
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        if ($Required) {
            Stop-KitStep "no output of $label in $($script:OutDir): run that step first"
        }
        return $null
    }
    return ((Read-KitSharedText $path) | ConvertFrom-Json)
}

function Get-KitStepFacts([string]$label, [switch]$Required, [switch]$MustBeOk) {
    $o = Read-KitStepOutput $label -Required:$Required
    if ($null -eq $o) {
        return $null
    }
    if ($MustBeOk -and [string](Get-KitValue $o 'result' '') -ne 'ok') {
        Stop-KitStep "$label ended '$(Get-KitValue $o 'result' '')' ($(Get-KitValue $o 'reason' '')); this step needs it done"
    }
    return Get-KitValue $o 'facts' $null
}

# A program run to its end (an installer, msiexec, reg.exe), its exit code; $minutes at most.
function Invoke-KitProcess([string]$file, [string]$arguments, [int]$minutes, [string]$what) {
    Write-KitLine "running $what"
    Write-KitLine "  $file $arguments"
    $process = Start-Process -FilePath $file -ArgumentList $arguments -PassThru
    $null = $process.Handle
    if (-not $process.WaitForExit($minutes * 60000)) {
        Stop-KitStep "$what did not end within $minutes minutes; it is left as it is"
    }
    $code = $process.ExitCode
    Write-KitLine "  exit code $code"
    return $code
}

# A program's output to files, hidden, within $seconds; returns @{ Code; Out; Err }.
function Invoke-KitCapture([string]$file, [string[]]$arguments, [string]$outFile, [int]$seconds) {
    $errFile = "$outFile.err"
    $process = Start-Process -FilePath $file -ArgumentList $arguments -RedirectStandardOutput $outFile -RedirectStandardError $errFile -WindowStyle Hidden -PassThru
    $null = $process.Handle
    if (-not $process.WaitForExit($seconds * 1000)) {
        Stop-KitStep "$file $($arguments -join ' ') did not end within $seconds s"
    }
    return @{ Code = $process.ExitCode; Out = (Read-KitSharedText $outFile); Err = (Read-KitSharedText $errFile) }
}

function Save-KitText([string]$name, [string]$text) {
    $path = Join-Path $script:OutDir $name
    [System.IO.File]::WriteAllText($path, $text, (New-Object System.Text.UTF8Encoding $false))
    return $path
}

# pnputil's own view, for the record (localized text; the checks use DISM's and CIM's views).
function Save-KitPnpListing([string]$name) {
    $lines = @()
    $lines += (Invoke-KitNative 'pnputil.exe' @('/enum-devices', '/deviceid', $FxvadHardwareId, '/drivers')).Lines
    $lines += ''
    $lines += (Invoke-KitNative 'pnputil.exe' @('/enum-drivers', '/class', 'MEDIA')).Lines
    return Save-KitText "$name-pnputil.txt" (($lines -join "`r`n") + "`r`n")
}

# What a step compares before and after its action.
function Read-KitSnapshot([string]$name) {
    Write-KitLine "reading the state ($name)"
    $names = Read-KitEndpointNames
    $defaults = Read-KitDefaults
    $fx = Get-FxvadEndpointIds $names
    $defaultNames = [ordered]@{}
    foreach ($role in $KitRoles) {
        $id = [string]$defaults[$role]
        $defaultNames[$role] = if ($id -and $names.Contains($id.ToLowerInvariant())) { $names[$id.ToLowerInvariant()] } else { '' }
    }
    $snapshot = [ordered]@{
        defaults          = $defaults
        default_names     = $defaultNames
        fxvad_endpoints   = @($fx | ForEach-Object { [ordered]@{ id = $_; name = $names[$_] } })
        roles_on_fxvad    = @(Get-RolesOn $defaults $fx)
        devnodes          = @(Read-FxvadDevnodes)
        packages          = @(Read-FxvadPackages)
        record            = Read-KitRecord
        crossfx_entries   = @(Read-CrossFxEntries)
        crossfx_dir       = (Test-Path -LiteralPath $CrossFxDir)
        edition           = Read-KitHklmValue $CrossFxKey 'Edition'
        fxvad_bundled     = Read-KitHklmValue $CrossFxKey 'FxvadBundled'
        fxvad_outcome     = Read-KitHklmValue $CrossFxKey 'FxvadOutcome'
        fxsound           = @(Read-FxsoundRegistration)
        fxsound_running   = @(Read-FxsoundProcesses)
        crossfx_running   = @(Read-CrossFxProcesses)
    }
    foreach ($role in $KitRoles) {
        Write-KitLine "  default $role`: $($defaults[$role]) $($defaultNames[$role])"
    }
    Write-KitLine "  FxSound endpoints: $(@($snapshot.fxvad_endpoints | ForEach-Object { "$($_.id) $($_.name)" }) -join '; ')"
    Write-KitLine "  $FxvadHardwareId devnodes: $(@($snapshot.devnodes | ForEach-Object { "$($_.instance) problem $($_.problem)" }) -join '; ')"
    Write-KitLine "  $FxvadInfName packages: $(@($snapshot.packages | ForEach-Object { "$($_.published) $($_.provider) $($_.version) $($_.date)" }) -join '; ')"
    Write-KitLine "  CrossFX: entries $(@($snapshot.crossfx_entries).Count), folder $($snapshot.crossfx_dir), Edition '$($snapshot.edition)', record $($null -ne $snapshot.record), FxvadOutcome '$($snapshot.fxvad_outcome)', running $(@($snapshot.crossfx_running) -join ',')"
    Write-KitLine "  the original FxSound: $(@($snapshot.fxsound | ForEach-Object { "$($_.version) $($_.product_code)" }) -join '; '), running $(@($snapshot.fxsound_running) -join ',')"
    Set-KitFact "state_$name" $snapshot
    [void](Save-KitPnpListing "$($script:Label)-$name")
    return $snapshot
}

function Get-InstanceList($snapshot) {
    return [string[]]@($snapshot.devnodes | ForEach-Object { $_.instance.ToUpperInvariant() } | Sort-Object)
}

function Get-PackageList($snapshot) {
    return [string[]]@($snapshot.packages | ForEach-Object { $_.published.ToLowerInvariant() } | Sort-Object)
}

function Test-KitSameList([string[]]$a, [string[]]$b) {
    return ((@($a) -join '|') -ceq (@($b) -join '|'))
}

# The lines of an installer's log that speak of the driver (for the output, and for the checks).
function Get-DriverLogLines([string]$text) {
    return [string[]]@($text -split "`r?`n" | Where-Object { $_ -match '(?i)driver|fxvad|crossfx-driver-setup|E1[: ]|E4|defaults' } | Select-Object -First 300)
}

function Read-KitLog([string]$path) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        Stop-KitStep "no log at $path"
    }
    return (Read-KitSharedText $path)
}

# A Windows Installer deferred action ran (driver-legs.ps1's Test-ActionRan).
function Test-MsiActionRan([string]$text, [string]$action) {
    return $text.Contains("Executing op: CustomActionSchedule(Action=$action,")
}

function Wait-CrossFxGone([int]$minutes) {
    $deadline = (Get-Date).AddMinutes($minutes)
    while ((@(Read-CrossFxEntries).Count -gt 0 -or (Test-Path -LiteralPath $CrossFxDir)) -and (Get-Date) -lt $deadline) {
        Start-Sleep -Seconds 2
    }
}

# CrossFX's --status --json from the running instance (AGENTS.md section 6: through
# Start-Process with redirected output); the parsed object, or $null.
function Read-CrossFxStatus([string]$name) {
    $exe = Join-Path $CrossFxDir 'crossfx.exe'
    if (@(Read-CrossFxProcesses).Count -eq 0) {
        Write-KitLine '  CrossFX is not running: no status'
        return $null
    }
    $file = Join-Path $script:OutDir "$($script:Label).$name.crossfx-status.json"
    $run = Invoke-KitCapture $exe @('--status', '--json') $file 60
    Write-KitLine "  crossfx.exe --status --json: exit code $($run.Code), saved as $(Split-Path -Leaf $file)"
    try {
        return ($run.Out | ConvertFrom-Json)
    } catch {
        Write-KitLine "  its output is not JSON: $($_.Exception.Message)"
        return $null
    }
}

# The installed helper's read-only plan --json, saved for the output.
function Save-HelperPlan([string]$name) {
    $helper = Join-Path $CrossFxDir 'crossfx-driver-setup.exe'
    if (-not (Test-Path -LiteralPath $helper -PathType Leaf)) {
        Write-KitLine '  no installed helper: no plan'
        return $null
    }
    $file = Join-Path $script:OutDir "$($script:Label).$name.helper-plan.json"
    $run = Invoke-KitCapture $helper @('plan', '--json') $file 120
    Write-KitLine "  crossfx-driver-setup.exe plan --json: exit code $($run.Code), saved as $(Split-Path -Leaf $file)"
    try {
        return ($run.Out | ConvertFrom-Json)
    } catch {
        return $null
    }
}

function Get-ModeEntry($status, [string]$id) {
    foreach ($entry in @(Get-KitValue (Get-KitValue $status 'audio_mode' $null) 'entries' @())) {
        if ([string](Get-KitValue $entry 'id' '') -eq $id) {
            return $entry
        }
    }
    return $null
}

# The files left in %LOCALAPPDATA%\CrossFX: an uninstall keeps only the user's own (wave 5's
# policy: browser.toml, claimed-defaults.toml, fxvad-defaults-done.toml and, since 1.1.2,
# fxsound-level.toml, the record by which a device a run left raised is lowered at the next start).
function Test-LocalFilesAfterUninstall {
    $kept = @('browser.toml', 'claimed-defaults.toml', 'fxvad-defaults-done.toml', 'fxsound-level.toml')
    $left = @()
    if (Test-Path -LiteralPath $CrossFxLocalDir) {
        $left = @(Get-ChildItem -LiteralPath $CrossFxLocalDir -Force | ForEach-Object { $_.Name })
    }
    $other = @($left | Where-Object { $kept -notcontains $_.ToLowerInvariant() })
    Add-KitCheck 'only the user''s own files stay in %LOCALAPPDATA%\CrossFX' ($other.Count -eq 0) "left: $($left -join ', ')"
}

# ------------------------------------------------------------------- 01-protect-kit (set-up)

function Invoke-ProtectKit {
    $source = $script:KitRoot
    $rid = Get-KitIntegrity $PID
    if ($rid -lt $IntegrityHigh) {
        Stop-KitStep "this step runs below High integrity (RID 0x$($rid.ToString('x'))): run it elevated, in the PC's normal state"
    }
    $listPath = Join-Path $source $KitHashListName
    if (-not (Test-Path -LiteralPath $listPath -PathType Leaf)) {
        Stop-KitStep "no $KitHashListName beside this step"
    }
    $list = ConvertFrom-KitHashList (Read-KitListText $listPath)
    $listSha = Get-KitSha256 $listPath
    $inside = Test-SamePath $source $KitProtectedRoot
    Write-KitLine "the kit at $source; $KitHashListName $listSha; $($list.Count) files"
    foreach ($name in $list.Keys) {
        $path = Join-Path $source $name
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
            Stop-KitStep "$name is listed but not in $source"
        }
        if ((Get-KitSha256 $path) -ne $list[$name]) {
            Stop-KitStep "$name is not the file $KitHashListName lists"
        }
    }
    $ownOutput = '^01-protect-kit(\.[0-9TZ]+)?\.(txt|json)$'
    foreach ($item in @(Get-ChildItem -LiteralPath $source -Force)) {
        if ($item.PSIsContainer) {
            if ($inside -and @('out', 'backup', $KitFxsoundInstallerDir) -contains $item.Name) { continue }
            Stop-KitStep "$source holds a folder $($item.Name); the delivered kit is flat"
        }
        if ($item.Name -eq $KitHashListName -or $list.Contains($item.Name) -or $item.Name -match $ownOutput -or ($inside -and $item.Name -eq $KitBackupCopiedMarker)) {
            continue
        }
        Stop-KitStep "$source holds $($item.Name), which $KitHashListName does not list"
    }
    if ($inside) {
        $problems = @(Get-KitDaclProblems $KitProtectedRoot)
        if ($problems.Count -gt 0) {
            Stop-KitStep "the protected folder's DACL: $($problems -join '; ')"
        }
        Write-KitLine 'run inside the protected folder: its files match the list again'
        Set-KitFact 'list_sha256' $listSha
        Set-KitFact 'files' ([string[]]@($list.Keys))
        return
    }
    if (Test-Path -LiteralPath $KitChecksRoot) {
        $item = Get-Item -LiteralPath $KitChecksRoot -Force
        if ($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint) {
            Stop-KitStep "$KitChecksRoot is a reparse point"
        }
        $owner = (Get-Acl -LiteralPath $KitChecksRoot).GetOwner([System.Security.Principal.SecurityIdentifier]).Value
        if (@('S-1-5-32-544', 'S-1-5-18') -notcontains $owner) {
            Stop-KitStep "$KitChecksRoot exists and is owned by $owner, not by Administrators or SYSTEM"
        }
    } else {
        [void][System.IO.Directory]::CreateDirectory($KitChecksRoot, (New-KitDirectorySecurity))
        Write-KitLine "created $KitChecksRoot (Administrators and SYSTEM: full; Users: read)"
    }
    if (Test-Path -LiteralPath $KitProtectedRoot) {
        $problems = @(Get-KitDaclProblems $KitProtectedRoot)
        if ($problems.Count -gt 0) {
            Stop-KitStep "$KitProtectedRoot exists and is not protected: $($problems -join '; ')"
        }
        $protectedList = Join-Path $KitProtectedRoot $KitHashListName
        if (-not (Test-Path -LiteralPath $protectedList) -or (Get-KitSha256 $protectedList) -ne $listSha) {
            Stop-KitStep "$KitProtectedRoot holds another kit; its sitting ends with 99-remove-kit first"
        }
        Write-KitLine "$KitProtectedRoot holds this kit already: checking its copies"
    } else {
        [void][System.IO.Directory]::CreateDirectory($KitProtectedRoot, (New-KitDirectorySecurity))
        Write-KitLine "created $KitProtectedRoot (protected DACL: SYSTEM and Administrators full, Users read and execute; owner Administrators)"
    }
    $problems = @(Get-KitDaclProblems $KitProtectedRoot)
    if ($problems.Count -gt 0) {
        Stop-KitStep "the new folder's DACL: $($problems -join '; ')"
    }
    foreach ($name in @($list.Keys) + @($KitHashListName)) {
        $target = Join-Path $KitProtectedRoot $name
        if (-not (Test-Path -LiteralPath $target)) {
            Copy-Item -LiteralPath (Join-Path $source $name) -Destination $target
        }
    }
    foreach ($name in $list.Keys) {
        if ((Get-KitSha256 (Join-Path $KitProtectedRoot $name)) -ne $list[$name]) {
            Stop-KitStep "the protected copy of $name is not the listed file"
        }
    }
    if ((Get-KitSha256 (Join-Path $KitProtectedRoot $KitHashListName)) -ne $listSha) {
        Stop-KitStep "the protected copy of $KitHashListName differs"
    }
    foreach ($sub in @('out', 'backup', $KitFxsoundInstallerDir)) {
        $path = Join-Path $KitProtectedRoot $sub
        if (-not (Test-Path -LiteralPath $path)) {
            [void](New-Item -ItemType Directory -Path $path)
        }
    }
    Write-KitLine "every copy matches $KitHashListName"
    Write-KitLine "SHA-256 of ${KitHashListName}: $listSha (compare it with the one the CI run printed)"
    Set-KitFact 'list_sha256' $listSha
    Set-KitFact 'files' ([string[]]@($list.Keys))
    Set-KitFact 'delivered_from' $source
}

# ------------------------------------------------------------------------------- A0: pre-check

function Read-FxPropertiesHits {
    $hits = @()
    $unreadable = $false
    $classes = @{}
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        foreach ($flow in @('Render', 'Capture')) {
            $flowKey = $base.OpenSubKey("SOFTWARE\Microsoft\Windows\CurrentVersion\MMDevices\Audio\$flow")
            if ($null -eq $flowKey) { $unreadable = $true; continue }
            try {
                foreach ($endpoint in $flowKey.GetSubKeyNames()) {
                    $fx = $null
                    try { $fx = $flowKey.OpenSubKey("$endpoint\FxProperties") } catch { $unreadable = $true; continue }
                    if ($null -eq $fx) { continue }
                    try {
                        foreach ($valueName in $fx.GetValueNames()) {
                            $data = $fx.GetValue($valueName, $null)
                            $text = if ($data -is [string[]]) { $data -join ' ' } elseif ($data -is [string]) { $data } else { '' }
                            foreach ($clsid in $E1bClsids) {
                                if ($text.IndexOf($clsid, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) {
                                    $hits += "$flow $endpoint $valueName = $clsid (E1b)"
                                }
                            }
                            foreach ($m in [regex]::Matches($text, '\{[0-9A-Fa-f]{8}(-[0-9A-Fa-f]{4}){3}-[0-9A-Fa-f]{12}\}')) {
                                $guid = $m.Value.ToUpperInvariant()
                                if (-not $classes.ContainsKey($guid)) {
                                    $server = ''
                                    $key = $base.OpenSubKey("SOFTWARE\Classes\CLSID\$guid\InprocServer32")
                                    if ($null -ne $key) {
                                        try { $server = [string]$key.GetValue('', '') } finally { $key.Dispose() }
                                    }
                                    $classes[$guid] = $server
                                }
                                if ($classes[$guid] -match '(?i)crossfx') {
                                    $hits += "$flow $endpoint $valueName = $guid ($($classes[$guid]))"
                                }
                            }
                        }
                    } finally {
                        $fx.Dispose()
                    }
                }
            } finally {
                $flowKey.Dispose()
            }
        }
    } finally {
        $base.Dispose()
    }
    return @{ Hits = [string[]]$hits; Unreadable = $unreadable }
}

function Read-PrecheckFacts {
    $nt = 'SOFTWARE\Microsoft\Windows NT\CurrentVersion'
    $policy = 'SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\System'
    $facts = [ordered]@{}
    $facts.build = [int](Read-KitHklmValue $nt 'CurrentBuildNumber')
    $facts.ubr = Read-KitHklmValue $nt 'UBR'
    $facts.edition_id = [string](Read-KitHklmValue $nt 'EditionID')
    $facts.display_version = [string](Read-KitHklmValue $nt 'DisplayVersion')
    $facts.arch = if ($env:PROCESSOR_ARCHITECTURE -eq 'AMD64') { 'x64' } else { [string]$env:PROCESSOR_ARCHITECTURE }
    try {
        $facts.secure_boot = if (Confirm-SecureBootUEFI) { 'on' } else { 'off' }
    } catch {
        $facts.secure_boot = if ($_.Exception.Message -match '(?i)not supported') { 'unsupported' } else { "unreadable: $($_.Exception.Message)" }
    }
    try {
        $guard = Get-CimInstance -Namespace 'root\Microsoft\Windows\DeviceGuard' -ClassName Win32_DeviceGuard
        $running = @($guard.SecurityServicesRunning)
        $facts.memory_integrity = if ($running -contains 2) { 'on' } else { 'off' }
        $facts.security_services_running = [int[]]$running
    } catch {
        $facts.memory_integrity = "unreadable: $($_.Exception.Message)"
    }
    $facts.smart_app_control = Read-KitHklmValue 'SYSTEM\CurrentControlSet\Control\CI\Policy' 'VerifiedAndReputablePolicyState'
    $facts.enable_lua = Read-KitHklmValue $policy 'EnableLUA'
    $facts.filter_administrator_token = Read-KitHklmValue $policy 'FilterAdministratorToken'
    $facts.consent_prompt_behavior_admin = Read-KitHklmValue $policy 'ConsentPromptBehaviorAdmin'
    $facts.integrity_self = Get-KitIntegrity $PID
    $session = (Get-Process -Id $PID).SessionId
    $facts.integrity_explorer = [int[]]@(Get-Process -Name 'explorer' -ErrorAction SilentlyContinue | Where-Object { $_.SessionId -eq $session } | ForEach-Object { Get-KitIntegrity $_.Id })
    $facts.e1b_kit_present = (Test-Path -LiteralPath $E1bKitRoot)
    $fx = Read-FxPropertiesHits
    $facts.fxproperties_hits = $fx.Hits
    $facts.fxproperties_unreadable = $fx.Unreadable
    $registration = @(Read-FxsoundRegistration)
    $facts.fxsound_products = $registration
    $facts.fxsound_version = if ($registration.Count -ge 1) { [string]$registration[0].version } else { '' }
    $facts.fxsound_product_code = if ($registration.Count -ge 1) { [string]$registration[0].product_code } else { '' }
    $facts.fxsound_running = @(Read-FxsoundProcesses)
    $facts.crossfx_installed = (@(Read-CrossFxEntries).Count -gt 0 -or (Test-Path -LiteralPath $CrossFxDir))
    $facts.devnodes = @(Get-CimInstance -ClassName Win32_PnPEntity |
        Where-Object { $_.HardwareID -and (@($_.HardwareID) -contains $FxvadHardwareId) } |
        ForEach-Object { [ordered]@{ instance = [string]$_.DeviceID; hardware_ids = [string[]]@($_.HardwareID); name = [string]$_.Name; problem = [int]$_.ConfigManagerErrorCode } })
    return $facts
}

function Invoke-Precheck {
    Assert-KitProtected -AnyIntegrity
    # After B3 the record and Phase D rest on the A0 run B3 checked against; a new run (FxSound
    # uninstalled by then) would only replace it, so it refuses and writes nothing (wave 5 fix
    # round 1, pb5).
    if (Test-Path -LiteralPath (Join-Path $script:OutDir 'B3-backup-fxsound.json')) {
        $script:KeepOutputs = $true
        Stop-KitStep 'B3 has run: the sitting is past Phase A, and a new A0 would replace the read the record and Phase D take; nothing is written (read the state from the latest outputs instead)'
    }
    $facts = Read-PrecheckFacts
    foreach ($key in @($facts.Keys)) {
        Set-KitFact $key $facts[$key]
        $value = $facts[$key]
        $shown = if ($value -is [System.Collections.IEnumerable] -and $value -isnot [string]) { (@($value) | ForEach-Object { if ($_ -is [System.Collections.IDictionary]) { ($_.Values | ForEach-Object { "$_" }) -join ' ' } else { "$_" } }) -join '; ' } else { "$value" }
        Write-KitLine "  $key`: $shown"
    }
    $state = Read-KitSnapshot 'a0'
    Set-KitFact 'defaults' $state.defaults
    Set-KitFact 'default_names' $state.default_names
    if (@($facts.fxsound_running).Count -eq 0) {
        Write-KitLine '  note: the original FxSound is not running; A1 and A2 need it running'
    }
    $stops = @(Get-PrecheckStops $facts)
    foreach ($field in @('memory_integrity', 'secure_boot')) {
        $value = [string]$facts[$field]
        if (@('on', 'off', 'unsupported') -notcontains $value) {
            $stops += "$field could not be read for the record: $value"
        }
    }
    if ($stops.Count -gt 0) {
        Stop-KitStep ($stops -join '; ')
    }
    Write-KitLine "the record will take: $(Get-KitMachineLine $facts); memory integrity $($facts.memory_integrity); Secure Boot $($facts.secure_boot)"
}

# --------------------------------------------------------------------------- Phase A (T-M4)

function Assert-PhaseAStart([switch]$CrossFxInstalled, [string]$Edition) {
    $a0 = Get-KitStepFacts '00-precheck' -Required -MustBeOk
    $registration = @(Read-FxsoundRegistration)
    if ($registration.Count -ne 1 -or [string]$registration[0].product_code -ine [string](Get-KitValue $a0 'fxsound_product_code' '')) {
        Stop-KitStep 'the original FxSound is not registered as A0 read it; Phase A needs it installed'
    }
    if (@(Read-FxsoundProcesses).Count -eq 0) {
        Stop-KitStep 'the original FxSound is not running; Phase A runs with it running (start it from the Start menu)'
    }
    $installed = (@(Read-CrossFxEntries).Count -gt 0)
    if ($CrossFxInstalled -and -not $installed) {
        Stop-KitStep 'CrossFX is not installed; run the step that installs it first'
    }
    if (-not $CrossFxInstalled -and ($installed -or (Test-Path -LiteralPath $CrossFxDir))) {
        Stop-KitStep 'CrossFX is installed already; uninstall it first'
    }
    if ($Edition -and [string](Read-KitHklmValue $CrossFxKey 'Edition') -ne $Edition) {
        Stop-KitStep "CrossFX's installed edition is '$(Read-KitHklmValue $CrossFxKey 'Edition')', not $Edition"
    }
    return $a0
}

# T-M4's invariants after an install or uninstall beside the original FxSound: nothing of the
# driver changed, no record, the defaults as A0 read them, the original still installed and running.
function Test-PhaseAUntouched($a0, $before, $after) {
    Add-KitCheck "the $FxvadHardwareId devnodes are unchanged" (Test-KitSameList (Get-InstanceList $before) (Get-InstanceList $after)) "$((Get-InstanceList $after) -join ', ')"
    Add-KitCheck "the $FxvadInfName packages are unchanged" (Test-KitSameList (Get-PackageList $before) (Get-PackageList $after)) "$((Get-PackageList $after) -join ', ')"
    Add-KitCheck 'no CrossFX record (HKLM\SOFTWARE\CrossFX\Fxvad)' ($null -eq $after.record)
    $differ = @(Compare-KitDefaults (Get-KitValue $a0 'defaults' $null) $after.defaults)
    Add-KitCheck 'the default devices are the ones A0 read' ($differ.Count -eq 0) "differ: $($differ -join ', ')"
    Add-KitCheck 'the original FxSound is still installed and running' (@($after.fxsound).Count -eq 1 -and @($after.fxsound_running).Count -gt 0)
}

function Invoke-A1SetupInstall {
    $kit = Get-KitInstallers
    $a0 = Assert-PhaseAStart
    $before = Read-KitSnapshot 'before'
    $log = Join-Path $script:OutDir 'A1-setup-install.log'
    $code = Invoke-KitProcess $kit.Setup "/LOG=`"$log`"" 60 'the gate''s setup program (interactive; Claude clicks through it)'
    $after = Read-KitSnapshot 'after'
    $text = Read-KitLog $log
    Set-KitFact 'exit_code' $code
    Set-KitFact 'driver_log' @(Get-DriverLogLines $text)
    Add-KitCheck 'the setup program exited with 0' ($code -eq 0) "$code"
    Add-KitCheck 'CrossFX is installed by the setup program' (@($after.crossfx_entries).Count -eq 1 -and [string]$after.edition -eq 'setup')
    # Exit code 3 of the plan is "the original FxSound is installed"; the setup program logs the
    # same words for every other code that keeps the driver out (wave 5 fix round 1, pb8).
    Add-KitCheck 'the driver is not offered because the original FxSound is installed (plan exit code 3)' ($text.Contains('The driver is not offered: plan exit code 3')) 'log: "The driver is not offered: plan exit code 3"'
    Add-KitCheck 'the helper''s install never ran' (-not $text.Contains('The driver step: crossfx-driver-setup.exe install'))
    Add-KitCheck 'the driver package files are in CrossFX''s folder, for Install driver' ((Test-Path -LiteralPath (Join-Path $CrossFxDir 'drivers\fxvad\x64\fxvad.inf') -PathType Leaf) -and (Test-Path -LiteralPath (Join-Path $CrossFxDir 'drivers\fxvad\x64\fxvad.sys') -PathType Leaf) -and (Test-Path -LiteralPath (Join-Path $CrossFxDir 'drivers\fxvad\x64\fxvadntamd64.cat') -PathType Leaf))
    Test-PhaseAUntouched $a0 $before $after
}

function Invoke-A1StandsAside {
    $a0 = Assert-PhaseAStart -CrossFxInstalled -Edition 'setup'
    if (@(Read-CrossFxProcesses).Count -eq 0) {
        Stop-KitStep 'CrossFX is not running; start it from the Start menu first'
    }
    $after = Read-KitSnapshot 'running'
    $status = Read-CrossFxStatus 'running'
    $mode = Get-KitValue $status 'audio_mode' $null
    $entry3 = Get-ModeEntry $status 'fxsound-crossfx'
    $driver = Get-KitValue $status 'fxsound_driver' $null
    Set-KitFact 'effective_mode' ([string](Get-KitValue $mode 'effective' ''))
    Set-KitFact 'chosen_mode' ([string](Get-KitValue $mode 'chosen' ''))
    Set-KitFact 'entries' @(Get-KitValue $mode 'entries' @())
    Add-KitCheck 'CrossFX sees the original FxSound running' ([bool](Get-KitValue $status 'original_fxsound_running' $false) -eq $true)
    Add-KitCheck 'entry 3 is unavailable: original_installed' ([string](Get-KitValue $entry3 'reason' '') -eq 'original_installed') "reason '$(Get-KitValue $entry3 'reason' '')'"
    Add-KitCheck 'CrossFX installed no driver of its own' ([string](Get-KitValue $driver 'installed_by' '') -ne 'crossfx') "installed_by '$(Get-KitValue $driver 'installed_by' '')'"
    Add-KitCheck 'the effective mode is not CrossFX''s driver' ([string](Get-KitValue $mode 'effective' '') -ne 'fxsound-crossfx') "effective '$(Get-KitValue $mode 'effective' '')'"
    # The stand-aside itself (wave 5 fix round 1, pb9): the lane is on the original's driver
    # (entry 4) and waits for the original FxSound, rendering nowhere else.
    Add-KitCheck 'the lane stands aside: effective fxsound-other, waiting original_fxsound' ([string](Get-KitValue $mode 'effective' '') -eq 'fxsound-other' -and [string](Get-KitValue $mode 'waiting' '') -eq 'original_fxsound') "effective '$(Get-KitValue $mode 'effective' '')', waiting '$(Get-KitValue $mode 'waiting' '')'"
    Set-KitFact 'waiting' ([string](Get-KitValue $mode 'waiting' ''))
    $differ = @(Compare-KitDefaults (Get-KitValue $a0 'defaults' $null) $after.defaults)
    Add-KitCheck 'CrossFX moved no default device (A0''s)' ($differ.Count -eq 0) "differ: $($differ -join ', ')"
    Add-KitCheck 'no CrossFX record' ($null -eq $after.record)
}

function Invoke-A1SetupUninstall {
    $a0 = Assert-PhaseAStart -CrossFxInstalled -Edition 'setup'
    $before = Read-KitSnapshot 'before'
    $uninstaller = Join-Path $CrossFxDir 'unins000.exe'
    if (-not (Test-Path -LiteralPath $uninstaller -PathType Leaf)) {
        Stop-KitStep "$uninstaller does not exist"
    }
    $log = Join-Path $script:OutDir 'A1-setup-uninstall.log'
    [void](Invoke-KitProcess $uninstaller "/LOG=`"$log`"" 30 'the setup program''s uninstaller (interactive; Claude answers its questions)')
    Wait-CrossFxGone 30
    $after = Read-KitSnapshot 'after'
    $text = Read-KitLog $log
    Set-KitFact 'driver_log' @(Get-DriverLogLines $text)
    Add-KitCheck 'CrossFX is uninstalled' (@($after.crossfx_entries).Count -eq 0 -and -not $after.crossfx_dir)
    Add-KitCheck 'the uninstall ran its driver step' ($text.Contains('The driver step:')) 'log: "The driver step:"'
    Test-PhaseAUntouched $a0 $before $after
}

# A2's two installs are both fresh, each followed by A2-msi-uninstall (labelled by the install's
# kind from A2-last-install.state): the silent ADDLOCAL=ALL one is the deployment path a user
# runs beside the original FxSound, not a maintenance run over the wizard's install (wave 5 fix
# round 1, pc5).
function Invoke-A2Msi([string]$kind) {
    $kit = Get-KitInstallers
    $a0 = Assert-PhaseAStart
    if ($kind -eq 'silent' -and $null -eq (Read-KitStepOutput 'A2-msi-uninstall-interactive')) {
        Stop-KitStep 'A2-msi-silent follows the interactive install and its uninstall (A2-msi-uninstall)'
    }
    $before = Read-KitSnapshot 'before'
    $log = Join-Path $script:OutDir "$($script:Label).log"
    if ($kind -eq 'interactive') {
        $code = Invoke-KitProcess 'msiexec.exe' "/i `"$($kit.Msi)`" /l*v `"$log`"" 60 'the gate''s .msi (interactive; Claude clicks through it)'
    } else {
        $code = Invoke-KitProcess 'msiexec.exe' "/i `"$($kit.Msi)`" /qn /norestart ADDLOCAL=ALL /l*v `"$log`"" 30 'the gate''s .msi, /qn ADDLOCAL=ALL'
    }
    [void](Save-KitText 'A2-last-install.state' $kind)
    $after = Read-KitSnapshot 'after'
    $text = Read-KitLog $log
    Set-KitFact 'exit_code' $code
    Set-KitFact 'driver_log' @(Get-DriverLogLines $text)
    Add-KitCheck 'msiexec exited with 0' ($code -eq 0) "$code"
    Add-KitCheck 'CrossFX is installed by the .msi' (@($after.crossfx_entries).Count -eq 1 -and [string]$after.edition -eq 'msi')
    Add-KitCheck 'the driver feature is not installed (Level 0 beside the original)' (-not ($text -match 'Feature: FxvadDriver; Installed: \w+;\s+Request: Local'))
    Add-KitCheck 'FxvadInstall did not run' (-not (Test-MsiActionRan $text 'FxvadInstall'))
    Add-KitCheck 'the driver package files are in CrossFX''s folder, for Install driver' ((Test-Path -LiteralPath (Join-Path $CrossFxDir 'drivers\fxvad\x64\fxvad.inf') -PathType Leaf) -and (Test-Path -LiteralPath (Join-Path $CrossFxDir 'drivers\fxvad\x64\fxvad.sys') -PathType Leaf) -and (Test-Path -LiteralPath (Join-Path $CrossFxDir 'drivers\fxvad\x64\fxvadntamd64.cat') -PathType Leaf))
    Test-PhaseAUntouched $a0 $before $after
}

function Invoke-A2MsiUninstall {
    $kit = Get-KitInstallers
    $statePath = Join-Path $script:OutDir 'A2-last-install.state'
    $kind = if (Test-Path -LiteralPath $statePath -PathType Leaf) { (Read-KitSharedText $statePath).Trim() } else { '' }
    if (@('interactive', 'silent') -notcontains $kind) {
        Stop-KitStep 'no A2 install has run yet'
    }
    $script:Label = "A2-msi-uninstall-$kind"
    $a0 = Assert-PhaseAStart -CrossFxInstalled -Edition 'msi'
    $before = Read-KitSnapshot 'before'
    $log = Join-Path $script:OutDir "$($script:Label).log"
    $code = Invoke-KitProcess 'msiexec.exe' "/x `"$($kit.Msi)`" /qn /norestart /l*v `"$log`"" 30 'the .msi''s uninstall, /qn'
    $after = Read-KitSnapshot 'after'
    $text = Read-KitLog $log
    Set-KitFact 'exit_code' $code
    Set-KitFact 'driver_log' @(Get-DriverLogLines $text)
    Add-KitCheck 'msiexec exited with 0' ($code -eq 0) "$code"
    Add-KitCheck 'CrossFX is uninstalled' (@($after.crossfx_entries).Count -eq 0 -and -not $after.crossfx_dir)
    Test-PhaseAUntouched $a0 $before $after
}

# ------------------------------------------------------------------- Phase B (AGENTS.md 2.4)

# The original FxSound's installer Claude put into the protected folder before Phase B (from
# GitHub fxsound2/fxsound-app), accepted only with AGENTS.md section 2.4's size and SHA-256 for
# $version.
function Get-FxsoundInstaller([string]$version) {
    if (-not $FxsoundReleases.Contains($version)) {
        Stop-KitStep "no installer of the original FxSound $version is pinned (AGENTS.md section 2.4)"
    }
    $pin = $FxsoundReleases[$version]
    $path = Join-Path (Join-Path $KitProtectedRoot $KitFxsoundInstallerDir) $FxsoundInstallerName
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        Stop-KitStep "no $FxsoundInstallerName in $(Split-Path -Parent $path): download the $version installer from the release '$($pin.Release)' of fxsound2/fxsound-app there first"
    }
    $size = (Get-Item -LiteralPath $path).Length
    $sha = Get-KitSha256 $path
    if ($size -ne $pin.Size -or $sha -ne $pin.Sha256) {
        Stop-KitStep "$path is $size bytes, SHA-256 $sha; the $version installer is $($pin.Size) bytes, $($pin.Sha256)"
    }
    Write-KitLine "the original FxSound's $version installer: $path, SHA-256 $sha (AGENTS.md section 2.4)"
    return $path
}

# The Run value of the original FxSound in a hive: present, kind and data.
function Read-RunValue([Microsoft.Win32.RegistryHive]$hive) {
    $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, [Microsoft.Win32.RegistryView]::Registry64)
    try {
        $key = $base.OpenSubKey($RunKey)
        if ($null -eq $key) { return [ordered]@{ present = $false; kind = ''; data = '' } }
        try {
            $data = $key.GetValue($FxsoundRunValueName, $null, [Microsoft.Win32.RegistryValueOptions]::DoNotExpandEnvironmentNames)
            if ($null -eq $data) { return [ordered]@{ present = $false; kind = ''; data = '' } }
            return [ordered]@{ present = $true; kind = [string]$key.GetValueKind($FxsoundRunValueName); data = [string]$data }
        } finally { $key.Dispose() }
    } finally {
        $base.Dispose()
    }
}

# The registry keys Phase B exports: HKCU\Software\FxSound*, HKCU\Software\DFX and the HKLM DFX
# keys in both views; each @{ file; key; view } for those that exist.
function Get-FxsoundRegistryExports {
    $exports = @()
    $software = [Microsoft.Win32.Registry]::CurrentUser.OpenSubKey('Software')
    try {
        foreach ($name in @($software.GetSubKeyNames() | Where-Object { $_ -like 'FxSound*' } | Sort-Object)) {
            $exports += [ordered]@{ file = "HKCU-Software-$name.reg"; key = "HKCU\Software\$name"; view = '' }
        }
        $dfx = $software.OpenSubKey('DFX')
        if ($null -ne $dfx) {
            $dfx.Dispose()
            $exports += [ordered]@{ file = 'HKCU-Software-DFX.reg'; key = 'HKCU\Software\DFX'; view = '' }
        }
    } finally {
        $software.Dispose()
    }
    foreach ($view in @('64', '32')) {
        $registryView = if ($view -eq '64') { [Microsoft.Win32.RegistryView]::Registry64 } else { [Microsoft.Win32.RegistryView]::Registry32 }
        $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey([Microsoft.Win32.RegistryHive]::LocalMachine, $registryView)
        try {
            $key = $base.OpenSubKey('SOFTWARE\DFX')
            if ($null -ne $key) {
                $key.Dispose()
                $exports += [ordered]@{ file = "HKLM-SOFTWARE-DFX-$view.reg"; key = 'HKLM\SOFTWARE\DFX'; view = $view }
            }
        } finally {
            $base.Dispose()
        }
    }
    return $exports
}

function Export-KitRegistry($export, [string]$file) {
    $arguments = @('export', $export.key, $file, '/y')
    if ($export.view) { $arguments += "/reg:$($export.view)" }
    $run = Invoke-KitNative 'reg.exe' $arguments
    if ($run.Code -ne 0) {
        Stop-KitStep "reg.exe export $($export.key) failed ($($run.Code)): $($run.Lines -join ' ')"
    }
}

# A fresh export of a key Phase B exported, for Phase D's comparison; reg.exe's exit code (1 for a
# key that is not there now, whose file is then not written and compares as empty).
function Export-KitRegistryNow($export, [string]$file) {
    $arguments = @('export', [string]$export.key, $file, '/y')
    if ($export.view) { $arguments += "/reg:$($export.view)" }
    if (Test-Path -LiteralPath $file) { Remove-Item -LiteralPath $file -Force }
    return (Invoke-KitNative 'reg.exe' $arguments).Code
}

function Get-BackupFolder($b3) {
    $folder = [string](Get-KitValue $b3 'backup_dir' '')
    if (-not $folder -or -not (Test-Path -LiteralPath $folder -PathType Container)) {
        Stop-KitStep "B3's backup folder '$folder' is not there"
    }
    if (-not (Test-SamePath (Split-Path -Parent $folder) (Join-Path $KitProtectedRoot 'backup'))) {
        Stop-KitStep "B3's backup folder '$folder' is not in the protected folder"
    }
    return $folder
}

# Every file of the backup is the one its list names, and nothing else is there.
function Assert-BackupIntact([string]$folder) {
    $listPath = Join-Path $folder 'backup-sha256.txt'
    if (-not (Test-Path -LiteralPath $listPath -PathType Leaf)) {
        Stop-KitStep "$folder has no backup-sha256.txt"
    }
    $listed = ConvertFrom-KitFolderHashList (Read-KitSharedText $listPath)
    $now = Get-KitFolderHashes $folder @('backup-sha256.txt')
    foreach ($name in $listed.Keys) {
        if (-not $now.Contains($name) -or $now[$name] -ne $listed[$name]) {
            Stop-KitStep "the backup's $name is missing or changed; nothing is restored from it"
        }
    }
    foreach ($name in $now.Keys) {
        if (-not $listed.Contains($name) -and -not $name.StartsWith('after-reinstall/')) {
            Stop-KitStep "the backup holds $name, which its list does not name"
        }
    }
    Write-KitLine "the backup in $folder matches its list ($($listed.Count) files; backup-sha256.txt $(Get-KitSha256 $listPath))"
    return $listed
}

function Invoke-B3Backup {
    # Once per sitting: a complete backup (one with its list) or B4's run means the backup Phase D
    # restores from exists already, and a new one would replace it with whatever is there now (the
    # reinstall's defaults after D1, for one; wave 5 fix round 1, pb6). A backup B3 left without
    # its list (it stopped part-way) does not count.
    $backupRoot = Join-Path $KitProtectedRoot 'backup'
    if (Test-Path -LiteralPath $backupRoot) {
        $complete = @(Get-ChildItem -LiteralPath $backupRoot -Directory | Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'backup-sha256.txt') -PathType Leaf })
        if ($complete.Count -gt 0) {
            Stop-KitStep "a backup exists already ($(@($complete | ForEach-Object { "backup\$($_.Name)" }) -join ', ')): B3 runs once per sitting, and Phase D restores from that backup"
        }
    }
    if (Test-Path -LiteralPath (Join-Path $script:OutDir 'B4-uninstall-fxsound.json')) {
        Stop-KitStep 'B4 has run already: B3 runs once per sitting, before B4'
    }
    $a0 = Get-KitStepFacts '00-precheck' -Required -MustBeOk
    $version = [string](Get-KitValue $a0 'fxsound_version' '')
    $code = [string](Get-KitValue $a0 'fxsound_product_code' '')
    $registration = @(Read-FxsoundRegistration)
    if ($registration.Count -ne 1 -or [string]$registration[0].version -ne $version -or [string]$registration[0].product_code -ine $code) {
        Stop-KitStep "the original FxSound is not registered as A0 read it ($version $code): found $(@($registration | ForEach-Object { "$($_.version) $($_.product_code)" }) -join '; ')"
    }
    if (@(Read-CrossFxEntries).Count -gt 0) {
        Stop-KitStep 'CrossFX is installed; Phase B starts after A2''s uninstall'
    }
    [void](Get-FxsoundInstaller $version)
    Write-KitLine "the original FxSound: $version, product code $code (Windows Installer, upgrade code $FxsoundUpgradeCode)"
    $folder = Join-Path (Join-Path $KitProtectedRoot 'backup') ([DateTime]::Now.ToString('yyyyMMdd-HHmmss'))
    [void](New-Item -ItemType Directory -Path $folder)
    $appData = [System.Environment]::GetFolderPath('ApplicationData')
    $localAppData = [System.Environment]::GetFolderPath('LocalApplicationData')
    $places = @(
        @{ From = (Join-Path $appData 'FxSound'); To = 'appdata' },
        @{ From = (Join-Path $localAppData 'FxSound'); To = 'localappdata' }
    )
    $copied = @()
    foreach ($place in $places) {
        if (Test-Path -LiteralPath $place.From -PathType Container) {
            $target = Join-Path $folder $place.To
            [void](New-Item -ItemType Directory -Path $target)
            Copy-Item -LiteralPath $place.From -Destination $target -Recurse
            $copied += "$($place.To)\FxSound"
            Write-KitLine "copied $($place.From) whole"
        } else {
            Write-KitLine "$($place.From) does not exist"
        }
    }
    if ($copied -notcontains 'appdata\FxSound') {
        Stop-KitStep 'the original FxSound has no folder in %APPDATA%; nothing of its presets would come back, so Phase B does not go on'
    }
    $regDir = Join-Path $folder 'reg'
    [void](New-Item -ItemType Directory -Path $regDir)
    $exports = @(Get-FxsoundRegistryExports)
    foreach ($export in $exports) {
        Export-KitRegistry $export (Join-Path $regDir $export.file)
        Write-KitLine "exported $($export.key)$(if ($export.view) { " (/reg:$($export.view))" }) to reg\$($export.file)"
    }
    $utf8 = New-Object System.Text.UTF8Encoding $false
    [System.IO.File]::WriteAllText((Join-Path $folder 'exports.json'), (ConvertTo-Json -InputObject @($exports) -Depth 4), $utf8)
    $runs = [ordered]@{ hkcu = (Read-RunValue ([Microsoft.Win32.RegistryHive]::CurrentUser)); hklm = (Read-RunValue ([Microsoft.Win32.RegistryHive]::LocalMachine)) }
    [System.IO.File]::WriteAllText((Join-Path $folder 'run-values.json'), ($runs | ConvertTo-Json -Depth 4), $utf8)
    Write-KitLine "the Run value $FxsoundRunValueName`: HKCU present $($runs.hkcu.present), HKLM present $($runs.hklm.present)"
    $registrationRecord = [ordered]@{ version = $version; product_code = $code; upgrade_code = $FxsoundUpgradeCode }
    [System.IO.File]::WriteAllText((Join-Path $folder 'fxsound-registration.json'), ($registrationRecord | ConvertTo-Json), $utf8)
    $hashes = Get-KitFolderHashes $folder
    $listPath = Join-Path $folder 'backup-sha256.txt'
    [System.IO.File]::WriteAllText($listPath, (Format-KitHashLines $hashes), $utf8)
    $listSha = Get-KitSha256 $listPath
    Write-KitLine "the backup: $folder, $($hashes.Count) files"
    Write-KitLine "SHA-256 of its backup-sha256.txt: $listSha (Claude writes it into the chat and copies the folder to crossfx-research\v1.1\fxsound-backup\)"
    Set-KitFact 'backup_dir' $folder
    Set-KitFact 'backup_list_sha256' $listSha
    Set-KitFact 'files' $hashes.Count
    Set-KitFact 'fxsound_version' $version
    Set-KitFact 'fxsound_product_code' $code
    Set-KitFact 'registry_exports' @($exports)
    Set-KitFact 'run_values' $runs
    # What Phase D compares with, taken from the A0 run B3 checked against: kept here, so that
    # Phase D never depends on a later run of 00-precheck (wave 5 fix round 1, pb5).
    Set-KitFact 'a0' ([ordered]@{
            fxsound_version      = $version
            fxsound_product_code = $code
            defaults             = (Get-KitValue $a0 'defaults' $null)
            default_names        = (Get-KitValue $a0 'default_names' $null)
        })
}

function Invoke-B4Uninstall {
    $b3 = Get-KitStepFacts 'B3-backup-fxsound' -Required -MustBeOk
    $folder = Get-BackupFolder $b3
    [void](Assert-BackupIntact $folder)
    $version = [string](Get-KitValue $b3 'fxsound_version' '')
    $code = [string](Get-KitValue $b3 'fxsound_product_code' '')
    $registration = @(Read-FxsoundRegistration)
    if ($registration.Count -ne 1 -or [string]$registration[0].product_code -ine $code) {
        Stop-KitStep "the original FxSound is not registered as B3 read it ($version $code)"
    }
    if ($code -ine $FxsoundReleases[$version].ProductCode) {
        Stop-KitStep "B3 read product code $code for $version; AGENTS.md section 2.4 pins $($FxsoundReleases[$version].ProductCode)"
    }
    [void](Get-FxsoundInstaller $version)
    # The original closed first (taskkill /F, which AGENTS.md section 2.4 allows for checks): with
    # it running, Windows Installer may leave FxSound.exe and its device until a restart (3010;
    # wave 5 fix round 1, pb7).
    foreach ($processId in @(Read-FxsoundProcesses)) {
        Write-KitLine "the original FxSound runs (PID $processId): closed with taskkill /F before its uninstall"
        foreach ($line in (Invoke-KitNative 'taskkill.exe' @('/F', '/PID', "$processId")).Lines) { Write-KitLine "  $line" }
    }
    $deadline = (Get-Date).AddSeconds(15)
    while (@(Read-FxsoundProcesses).Count -gt 0 -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
    if (@(Read-FxsoundProcesses).Count -gt 0) {
        Stop-KitStep 'the original FxSound still runs after taskkill /F; nothing is uninstalled'
    }
    $log = Join-Path $script:OutDir 'B4-fxsound-uninstall.log'
    $exit = Invoke-KitProcess 'msiexec.exe' "/x $code /qn /norestart /l*v `"$log`"" 30 "the original FxSound's own uninstall ($version)"
    Set-KitFact 'exit_code' $exit
    Add-KitCheck 'msiexec exited with 0 or 3010' ($exit -eq 0 -or $exit -eq 3010) "$exit"
    $after = @(Read-FxsoundRegistration)
    if ($after.Count -gt 0) {
        Stop-KitStep "the original FxSound is still registered after its uninstall (exit code $exit); Phase D restores it"
    }
    Add-KitCheck 'the original FxSound is no longer registered' $true
    Add-KitCheck 'the original FxSound is not running' (@(Read-FxsoundProcesses).Count -eq 0)
    # B5, right after: the leftovers, the package's published name taken from here only.
    $packages = @(Read-FxvadPackages)
    $devnodes = @(Read-FxvadDevnodes)
    $dfx23 = Test-KitHklmKey 'SOFTWARE\DFX\23'
    $overrides = (Invoke-KitNative 'powercfg.exe' @('/requestsoverride')).Text
    $listing = Save-KitPnpListing 'B5-leftovers'
    $lines = @('B5: the original FxSound''s leftovers, read right after its uninstall.', '')
    $lines += "fxvad.inf packages (DISM): $(@($packages | ForEach-Object { "$($_.published) original $($_.original) provider '$($_.provider)' $($_.version) $($_.date)" }) -join '; ')"
    $lines += "$FxvadHardwareId devnodes: $(@($devnodes | ForEach-Object { $_.instance }) -join '; ')"
    $lines += "HKLM\Software\DFX\23 exists: $dfx23 (left as it is)"
    $lines += 'powercfg /requestsoverride (left as it is):'
    $lines += $overrides
    $lines += ''
    $lines += "pnputil's listing: $(Split-Path -Leaf $listing)"
    [void](Save-KitText 'B5-leftovers.txt' (($lines -join "`r`n") + "`r`n"))
    foreach ($line in $lines) { Write-KitLine "  $line" }
    Set-KitFact 'leftover_packages' @($packages)
    Set-KitFact 'leftover_devnodes' @($devnodes)
    Set-KitFact 'restart_needed' ($exit -eq 3010)
    if ($exit -eq 3010) {
        Stop-KitStep 'Windows Installer asks for a restart (3010): restart the PC, then go on with B6 (Phase C and D need the restart first)'
    }
}

function Invoke-B6DeleteLeftover {
    $b4 = Get-KitStepFacts 'B4-uninstall-fxsound' -Required
    if (@(Read-FxsoundRegistration).Count -gt 0) {
        Stop-KitStep 'the original FxSound is registered; B6 runs only after B4 removed it'
    }
    $b5 = @(Get-KitValue $b4 'leftover_packages' @())
    $packages = @(Read-FxvadPackages)
    $devnodes = @(Read-FxvadDevnodes)
    $b5Names = [string[]]@($b5 | ForEach-Object { ([string](Get-KitValue $_ 'published' '')).ToLowerInvariant() } | Sort-Object)
    $nowNames = [string[]]@($packages | ForEach-Object { $_.published.ToLowerInvariant() } | Sort-Object)
    $hashes = @{}
    foreach ($p in $packages) {
        $inf = Join-Path $env:windir "INF\$($p.published)"
        $hashes[$p.published.ToLowerInvariant()] = if (Test-Path -LiteralPath $inf -PathType Leaf) { Get-KitSha256 $inf } else { '' }
    }
    $verdict = Get-LeftoverVerdict $packages $hashes $devnodes
    if (-not (Test-KitSameList $b5Names $nowNames)) {
        $verdict.action = 'keep'
        $verdict.reasons = @($verdict.reasons) + @("the driver store's fxvad.inf packages ($($nowNames -join ', ')) are not B5's ($($b5Names -join ', '))")
    }
    foreach ($c in @($verdict.checks)) { Add-KitCheck "B6 check: $($c.name)" ([bool]$c.ok) $c.detail }
    $deleted = $false
    $reason = ''
    switch ($verdict.action) {
        'none' {
            $reason = 'the uninstall left no fxvad.inf package'
            Write-KitLine "  $reason; nothing to delete"
        }
        'keep' {
            $reason = "not deleted: $(@($verdict.reasons) -join '; ')"
            Write-KitLine "  $reason"
        }
        'delete' {
            Write-KitLine "  all four checks hold: pnputil /delete-driver $($verdict.published) (without /force)"
            $run = Invoke-KitNative 'pnputil.exe' @('/delete-driver', $verdict.published)
            $output = $run.Text
            $code = $run.Code
            Write-KitLine "  pnputil exit code $code"
            foreach ($line in ($output -split "`r`n")) { Write-KitLine "    $line" }
            $left = @(Read-FxvadPackages | Where-Object { $_.published -ieq $verdict.published })
            $deleted = ($left.Count -eq 0)
            $reason = if ($deleted) { "deleted $($verdict.published)" } else { "pnputil did not delete $($verdict.published) (exit code $code)" }
        }
    }
    $after = @(Read-FxvadPackages)
    [void](Save-KitPnpListing 'B6-result')
    $leftover = ($verdict.action -ne 'none' -and -not $deleted)
    Set-KitFact 'action' $verdict.action
    Set-KitFact 'published' $verdict.published
    Set-KitFact 'deleted' $deleted
    Set-KitFact 'reason' $reason
    Set-KitFact 'leftover_fxsound_package' $leftover
    Set-KitFact 'packages_after' @($after)
    Write-KitLine "B6: $reason; leftover_fxsound_package = $($leftover.ToString().ToLowerInvariant())"
    if ($leftover) {
        Stop-KitStep "$reason. Phase C runs with the leftover package (C1 then expects E1 skipped)"
    }
}

# ------------------------------------------------------------------- Phase C (T-M1, T-M6)

function Assert-PhaseCStart {
    $b6 = Read-KitStepOutput 'B6-delete-leftover' -Required
    if (@(Read-FxsoundRegistration).Count -gt 0 -or @(Read-FxsoundProcesses).Count -gt 0) {
        Stop-KitStep 'the original FxSound is installed or running; Phase C runs without it'
    }
    if (@(Read-CrossFxEntries).Count -gt 0 -or (Test-Path -LiteralPath $CrossFxDir)) {
        Stop-KitStep 'CrossFX is installed; uninstall it first'
    }
    if (@(Read-FxvadDevnodes).Count -gt 0) {
        Stop-KitStep "a $FxvadHardwareId devnode is present: $(@(Read-FxvadDevnodes | ForEach-Object { $_.instance }) -join ', ')"
    }
    if ($null -ne (Read-KitRecord)) {
        Stop-KitStep 'a CrossFX record (HKLM\SOFTWARE\CrossFX\Fxvad) is present'
    }
    return Get-KitValue $b6 'facts' $null
}

function Get-RecordList($record, [string]$name) {
    return [string[]]@(Get-KitValue $record $name @() | Where-Object { $_ })
}

# What C1 and C4 check after an install that adds the driver.
function Test-DriverInstalled($after, [string]$edition) {
    Add-KitCheck "CrossFX is installed (Edition $edition, with the driver)" (@($after.crossfx_entries).Count -eq 1 -and [string]$after.edition -eq $edition -and "$($after.fxvad_bundled)" -eq '1')
    $nodes = @($after.devnodes)
    Add-KitCheck "one $FxvadHardwareId devnode, bound without a problem" ($nodes.Count -eq 1 -and [int]$nodes[0].problem -eq 0) "$(@($nodes | ForEach-Object { "$($_.instance) problem $($_.problem)" }) -join '; ')"
    Add-KitCheck 'the FxSound endpoint is there' (@($after.fxvad_endpoints).Count -ge 1) "$(@($after.fxvad_endpoints | ForEach-Object { $_.name }) -join '; ')"
    Add-KitCheck 'FxvadOutcome 0' ("$($after.fxvad_outcome)" -eq '0') "'$($after.fxvad_outcome)'"
    $record = $after.record
    Add-KitCheck 'the record says State Installed' ([string](Get-KitValue $record 'State' '') -eq 'Installed') "'$(Get-KitValue $record 'State' '')'"
    $instance = [string](Get-KitValue $record 'DeviceInstanceId' '')
    Add-KitCheck 'the record names the devnode' ($nodes.Count -eq 1 -and $instance -ieq [string]$nodes[0].instance) $instance
    Add-KitCheck 'the record''s DefaultsUser is this account' ([string](Get-KitValue $record 'DefaultsUser' '') -ieq (Get-KitUserSid)) "'$(Get-KitValue $record 'DefaultsUser' '')'"
}

# E1's staging line: after B6 deleted the leftover (or none was left), E1 stages CrossFX's own
# package (added = 1); after B6 kept it, E1 is skipped.
function Test-E1Line([string]$text, $b6) {
    $line = @($text -split "`r?`n" | Where-Object { $_ -match 'E1(:| skipped)' } | Select-Object -First 1)
    $found = if ($line.Count -gt 0) { $line[0].Substring($line[0].IndexOf('E1')).Trim() } else { '' }
    if ([bool](Get-KitValue $b6 'leftover_fxsound_package' $false)) {
        Add-KitCheck 'E1 skipped (B6 kept the leftover package)' ($found -match 'E1 skipped') $found
    } else {
        Add-KitCheck 'E1 staged CrossFX''s own package (added = 1)' ($found -match 'E1: oem[0-9]+\.inf staged') $found
    }
    return $found
}

function Invoke-C1SetupInstall {
    $kit = Get-KitInstallers
    $b6 = Assert-PhaseCStart
    $before = Read-KitSnapshot 'before'
    $log = Join-Path $script:OutDir 'C1-setup-install.log'
    $code = Invoke-KitProcess $kit.Setup "/LOG=`"$log`"" 60 'the gate''s setup program with the driver task (interactive; Claude clicks through it)'
    $after = Read-KitSnapshot 'after'
    $text = Read-KitLog $log
    [void](Save-HelperPlan 'after')
    Set-KitFact 'exit_code' $code
    Set-KitFact 'driver_log' @(Get-DriverLogLines $text)
    Add-KitCheck 'the setup program exited with 0' ($code -eq 0) "$code"
    Add-KitCheck 'the helper''s install ran' ($text.Contains('The driver step: crossfx-driver-setup.exe install'))
    Test-DriverInstalled $after 'setup'
    $record = $after.record
    $e1 = Test-E1Line $text $b6
    $moved = @(Get-RecordList $record 'DefaultsMoved')
    $restored = @(Get-RecordList $record 'DefaultsRestored')
    $restoreDone = ([string](Get-KitValue $record 'DefaultsRestore' '') -eq 'done')
    $differ = @(Compare-KitDefaults $before.defaults $after.defaults)
    $allBack = (@($moved | Where-Object { $restored -notcontains $_ }).Count -eq 0)
    Add-KitCheck 'the record says DefaultsRestore = done' $restoreDone "'$(Get-KitValue $record 'DefaultsRestore' '')'"
    Add-KitCheck 'every moved role was put back' $allBack "moved: $($moved -join ', '); restored: $($restored -join ', ')"
    Add-KitCheck 'the defaults after the settle window are the ones before the install' ($differ.Count -eq 0) "differ: $($differ -join ', ')"
    Add-KitCheck 'no role is left on the FxSound endpoint, communications included' (@($after.roles_on_fxvad).Count -eq 0) "$(@($after.roles_on_fxvad) -join ', ')"
    Set-KitFact 'defaults_moved' $moved
    Set-KitFact 'defaults_restored' ($restoreDone -and $allBack -and $differ.Count -eq 0 -and @($after.roles_on_fxvad).Count -eq 0)
    Set-KitFact 'record_id' ([string](Get-KitValue $record 'RecordId' ''))
    Set-KitFact 'e1' $e1
}

function Invoke-C1StartCrossFx {
    if ([string](Read-KitHklmValue $CrossFxKey 'Edition') -ne 'setup' -or $null -eq (Read-KitRecord)) {
        Stop-KitStep 'CrossFX with the driver is not installed by the setup program; C1-setup-install first'
    }
    $started = $false
    if (@(Read-CrossFxProcesses).Count -eq 0) {
        $logFile = Join-Path $script:OutDir 'C1-start-crossfx.crossfx.log'
        Write-KitLine "starting CrossFX, its log in $(Split-Path -Leaf $logFile) (run this step by a double-click, so that CrossFX outlives it)"
        Start-Process -FilePath (Join-Path $CrossFxDir 'crossfx.exe') -WorkingDirectory $CrossFxDir -RedirectStandardError $logFile -RedirectStandardOutput "$logFile.out" | Out-Null
        $started = $true
    } else {
        Write-KitLine 'CrossFX runs already (the setup''s Launch box): no log of its start'
    }
    $deadline = (Get-Date).AddSeconds(45)
    do {
        Start-Sleep -Seconds 1
        $names = Read-KitEndpointNames
        $on = @(Get-RolesOn (Read-KitDefaults) (Get-FxvadEndpointIds $names))
    } while (-not ($on -contains 'console' -and $on -contains 'multimedia') -and (Get-Date) -lt $deadline)
    $after = Read-KitSnapshot 'running'
    $status = Read-CrossFxStatus 'running'
    $mode = Get-KitValue $status 'audio_mode' $null
    Set-KitFact 'started_by_step' $started
    Set-KitFact 'effective_mode' ([string](Get-KitValue $mode 'effective' ''))
    Add-KitCheck 'console and multimedia are on the FxSound endpoint (CrossFX''s claim)' (@($after.roles_on_fxvad) -contains 'console' -and @($after.roles_on_fxvad) -contains 'multimedia') "$(@($after.roles_on_fxvad) -join ', ')"
    Add-KitCheck 'communications is not on the FxSound endpoint' (@($after.roles_on_fxvad) -notcontains 'communications')
    Add-KitCheck 'the effective mode is CrossFX''s driver' ([string](Get-KitValue $mode 'effective' '') -eq 'fxsound-crossfx') "'$(Get-KitValue $mode 'effective' '')'"
    Add-KitCheck 'the driver is CrossFX''s' ([string](Get-KitValue (Get-KitValue $status 'fxsound_driver' $null) 'installed_by' '') -eq 'crossfx')
}

function Invoke-Tone {
    $path = Join-Path $script:OutDir 'tone.wav'
    [System.IO.File]::WriteAllBytes($path, (New-KitToneBytes 10 500 -20))
    $names = Read-KitEndpointNames
    $defaults = Read-KitDefaults
    $id = [string]$defaults['multimedia']
    $name = if ($id -and $names.Contains($id.ToLowerInvariant())) { $names[$id.ToLowerInvariant()] } else { '' }
    Write-KitLine "playing a 10 s, 500 Hz tone at -20 dBFS on the default playback device $id $name"
    Set-KitFact 'device' $id
    Set-KitFact 'device_name' $name
    $player = New-Object System.Media.SoundPlayer $path
    try {
        $player.Load()
        $player.PlaySync()
    } finally {
        $player.Dispose()
    }
    Write-KitLine 'the tone has ended'
    Write-KitLine "T-M1 needs Claude's verdict from the volume mixer: out\tone-verdict.txt with the line 'crossfx_meter_moved = true' (CrossFX's stream showed a level on the real device) or '= false' (it stayed still)"
}

function Get-B6After {
    $b6 = Get-KitStepFacts 'B6-delete-leftover' -Required
    return [string[]]@(Get-KitValue $b6 'packages_after' @() | ForEach-Object { ([string](Get-KitValue $_ 'published' '')).ToLowerInvariant() } | Sort-Object)
}

# What C3 and C4's uninstalls check: nothing of CrossFX or its driver left, the driver store as B6
# left it, the defaults as before the install.
function Test-RemovedClean($after, $defaultsBefore) {
    Add-KitCheck 'CrossFX is uninstalled' (@($after.crossfx_entries).Count -eq 0 -and -not $after.crossfx_dir)
    Add-KitCheck "no $FxvadHardwareId devnode" (@($after.devnodes).Count -eq 0) "$(@($after.devnodes | ForEach-Object { $_.instance }) -join ', ')"
    Add-KitCheck 'no CrossFX record' ($null -eq $after.record)
    Add-KitCheck 'no Edition, FxvadBundled or FxvadOutcome value' ($null -eq $after.edition -and $null -eq $after.fxvad_bundled -and $null -eq $after.fxvad_outcome)
    $expected = @(Get-B6After)
    Add-KitCheck "the $FxvadInfName packages are as B6 left them (CrossFX's own removed)" (Test-KitSameList $expected (Get-PackageList $after)) "now: $((Get-PackageList $after) -join ', '); after B6: $($expected -join ', ')"
    $differ = @(Compare-KitDefaults $defaultsBefore $after.defaults)
    Add-KitCheck 'the defaults are the ones before the install' ($differ.Count -eq 0) "differ: $($differ -join ', ')"
    Test-LocalFilesAfterUninstall
}

function Invoke-C3SetupUninstall {
    $c1 = Get-KitStepFacts 'C1-setup-install' -Required
    if ([string](Read-KitHklmValue $CrossFxKey 'Edition') -ne 'setup') {
        Stop-KitStep 'CrossFX is not installed by the setup program'
    }
    $uninstaller = Join-Path $CrossFxDir 'unins000.exe'
    if (-not (Test-Path -LiteralPath $uninstaller -PathType Leaf)) {
        Stop-KitStep "$uninstaller does not exist"
    }
    $before = Read-KitSnapshot 'before'
    $log = Join-Path $script:OutDir 'C3-setup-uninstall.log'
    [void](Invoke-KitProcess $uninstaller "/LOG=`"$log`"" 30 'the setup program''s uninstaller (interactive; Claude answers its questions)')
    Wait-CrossFxGone 30
    $after = Read-KitSnapshot 'after'
    $text = Read-KitLog $log
    Set-KitFact 'driver_log' @(Get-DriverLogLines $text)
    Add-KitCheck 'the uninstall ran its driver step' ($text.Contains('The driver step:'))
    Test-RemovedClean $after (Get-KitValue (Get-KitValue $c1 'state_before' $null) 'defaults' $null)
}

function Save-C4Last([string]$kind, [string]$recordId) {
    $value = [ordered]@{ kind = $kind; record_id = $recordId; time_utc = [DateTime]::UtcNow.ToString('yyyy-MM-ddTHH:mm:ssZ') }
    [void](Save-KitText 'C4-last-install.state' ($value | ConvertTo-Json))
}

function Read-C4Last {
    $path = Join-Path $script:OutDir 'C4-last-install.state'
    if (-not (Test-Path -LiteralPath $path)) {
        Stop-KitStep 'no C4 install has run yet'
    }
    return ((Read-KitSharedText $path) | ConvertFrom-Json)
}

function Invoke-C4Install([string]$kind) {
    $kit = Get-KitInstallers
    $b6 = Assert-PhaseCStart
    $before = Read-KitSnapshot 'before'
    $log = Join-Path $script:OutDir "$($script:Label).log"
    switch ($kind) {
        'interactive' { $code = Invoke-KitProcess 'msiexec.exe' "/i `"$($kit.Msi)`" /l*v `"$log`"" 60 'the gate''s .msi with the driver feature (interactive; Claude clicks through it, unticking "Launch CrossFX")' }
        'addlocal' { $code = Invoke-KitProcess 'msiexec.exe' "/i `"$($kit.Msi)`" /qn /norestart ADDLOCAL=ALL /l*v `"$log`"" 30 'the gate''s .msi, /qn ADDLOCAL=ALL' }
        'plain' { $code = Invoke-KitProcess 'msiexec.exe' "/i `"$($kit.Msi)`" /qn /norestart /l*v `"$log`"" 30 'the gate''s .msi, /qn without ADDLOCAL' }
    }
    $after = Read-KitSnapshot 'after'
    $text = Read-KitLog $log
    Set-KitFact 'kind' $kind
    Set-KitFact 'exit_code' $code
    Set-KitFact 'driver_log' @(Get-DriverLogLines $text)
    Add-KitCheck 'msiexec exited with 0' ($code -eq 0) "$code"
    if ($kind -eq 'plain') {
        Add-KitCheck 'CrossFX is installed by the .msi' (@($after.crossfx_entries).Count -eq 1 -and [string]$after.edition -eq 'msi')
        Add-KitCheck 'FxvadInstall did not run' (-not (Test-MsiActionRan $text 'FxvadInstall'))
        Add-KitCheck "no $FxvadHardwareId devnode, no record" (@($after.devnodes).Count -eq 0 -and $null -eq $after.record)
        Add-KitCheck 'the driver package files are in CrossFX''s folder, for Install driver' ((Test-Path -LiteralPath (Join-Path $CrossFxDir 'drivers\fxvad\x64\fxvad.inf') -PathType Leaf) -and (Test-Path -LiteralPath (Join-Path $CrossFxDir 'drivers\fxvad\x64\fxvad.sys') -PathType Leaf) -and (Test-Path -LiteralPath (Join-Path $CrossFxDir 'drivers\fxvad\x64\fxvadntamd64.cat') -PathType Leaf))
        $differ = @(Compare-KitDefaults $before.defaults $after.defaults)
        Add-KitCheck 'the defaults are the ones before the install' ($differ.Count -eq 0) "differ: $($differ -join ', ')"
        Save-C4Last 'plain' ''
        return
    }
    Add-KitCheck 'FxvadInstall ran' (Test-MsiActionRan $text 'FxvadInstall')
    Test-DriverInstalled $after 'msi'
    $record = $after.record
    $runId = [regex]::Match($text, 'FxvadRunInit: FXVADRUNID = (\{[0-9A-Fa-f-]{36}\})')
    $recordId = [string](Get-KitValue $record 'RecordId' '')
    Add-KitCheck 'the record''s RecordId is the run''s id' ($runId.Success -and $recordId -ieq $runId.Groups[1].Value) "record $recordId, run $(if ($runId.Success) { $runId.Groups[1].Value })"
    $pending = ([string](Get-KitValue $record 'DefaultsRestore' '') -eq 'pending')
    Add-KitCheck 'the record says DefaultsRestore = pending' $pending "'$(Get-KitValue $record 'DefaultsRestore' '')'"
    $diverged = @(Get-Session0Divergence (Get-RecordList $record 'DefaultsBefore') $before.defaults)
    Add-KitCheck 'the record''s DefaultsBefore is this account''s read before the install' ($diverged.Count -eq 0) "differ: $($diverged -join ', ')"
    $e1 = Test-E1Line $text $b6
    $moved = @(Get-RecordList $record 'DefaultsMoved')
    Set-KitFact 'defaults_moved' $moved
    Set-KitFact 'defaults_restore_pending' $pending
    Set-KitFact 'session0_matches_user' ($diverged.Count -eq 0)
    Set-KitFact 'session0_diverged_roles' ([string[]]$diverged)
    Set-KitFact 'record_id' $recordId
    Set-KitFact 'e1' $e1
    Set-KitFact 'roles_on_fxvad_after_install' @($after.roles_on_fxvad)
    Write-KitLine "the defaults after the install (session 0's restore): roles on the FxSound endpoint: $(@($after.roles_on_fxvad) -join ', ')"
    Save-C4Last $kind $recordId
}

function Invoke-C4FirstStart {
    $last = Read-C4Last
    $kind = [string](Get-KitValue $last 'kind' '')
    if (@('interactive', 'addlocal') -notcontains $kind) {
        Stop-KitStep "the last C4 install was '$kind'; a first start's one-shot follows only the interactive and the ADDLOCAL install"
    }
    $script:Label = "C4-first-start-$kind"
    $record = Read-KitRecord
    $recordId = [string](Get-KitValue $record 'RecordId' '')
    if ([string](Read-KitHklmValue $CrossFxKey 'Edition') -ne 'msi' -or $recordId -ine [string](Get-KitValue $last 'record_id' '')) {
        Stop-KitStep "CrossFX's .msi with the record of the last C4 install ($(Get-KitValue $last 'record_id' '')) is not what is installed"
    }
    $logFile = Join-Path $script:OutDir "$($script:Label).crossfx.log"
    $started = $false
    if (@(Read-CrossFxProcesses).Count -eq 0) {
        Write-KitLine "starting CrossFX, its log in $(Split-Path -Leaf $logFile) (run this step by a double-click, so that CrossFX outlives it)"
        Start-Process -FilePath (Join-Path $CrossFxDir 'crossfx.exe') -WorkingDirectory $CrossFxDir -RedirectStandardError $logFile -RedirectStandardOutput "$logFile.out" | Out-Null
        $started = $true
    } else {
        Write-KitLine 'CrossFX runs already (the .msi''s "Launch CrossFX" box): no log of its first start'
    }
    $mark = Join-Path $CrossFxLocalDir 'fxvad-defaults-done.toml'
    $named = ''
    $deadline = (Get-Date).AddSeconds(60)
    do {
        Start-Sleep -Seconds 1
        if (Test-Path -LiteralPath $mark -PathType Leaf) {
            $found = [regex]::Match((Read-KitSharedText $mark), '(?m)^record_id\s*=\s*"([^"]*)"')
            if ($found.Success) { $named = $found.Groups[1].Value.Trim() }
        }
    } while ($named -ine $recordId -and (Get-Date) -lt $deadline)
    Start-Sleep -Seconds 3
    $after = Read-KitSnapshot 'running'
    $status = Read-CrossFxStatus 'running'
    $effective = [string](Get-KitValue (Get-KitValue $status 'audio_mode' $null) 'effective' '')
    $oneShot = @()
    if ($started -and (Test-Path -LiteralPath $logFile)) {
        $oneShot = [string[]]@((Read-KitSharedText $logFile) -split "`r?`n" | Where-Object { $_ -match "setup left the|role_kept_on_fxvad|account that installed it" })
    }
    foreach ($line in $oneShot) { Write-KitLine "  one-shot: $line" }
    $on = @($after.roles_on_fxvad)
    $laneClaims = ($effective -eq 'fxsound-crossfx')
    $doneOk = ($named -ieq $recordId)
    $commsOk = ($on -notcontains 'communications')
    $othersOk = (@($on | Where-Object { $_ -ne 'communications' }).Count -eq 0 -or $laneClaims)
    Add-KitCheck 'fxvad-defaults-done.toml names the record''s RecordId' $doneOk "named '$named', record $recordId"
    Add-KitCheck 'communications is not on the FxSound endpoint' $commsOk
    Add-KitCheck 'console and multimedia are on the FxSound endpoint only as the lane''s claim' $othersOk "on: $($on -join ', '); effective '$effective'"
    Set-KitFact 'kind' $kind
    Set-KitFact 'started_by_step' $started
    Set-KitFact 'one_shot_lines' $oneShot
    Set-KitFact 'effective_mode' $effective
    Set-KitFact 'one_shot_ok' ($doneOk -and $commsOk -and $othersOk)
}

function Invoke-C4MsiUninstall {
    $kit = Get-KitInstallers
    $last = Read-C4Last
    $kind = [string](Get-KitValue $last 'kind' '')
    $script:Label = "C4-msi-uninstall-$kind"
    if ([string](Read-KitHklmValue $CrossFxKey 'Edition') -ne 'msi') {
        Stop-KitStep 'CrossFX is not installed by the .msi'
    }
    $install = if ($kind -eq 'interactive') { 'C4-msi-interactive' } elseif ($kind -eq 'addlocal') { 'C4-msi-silent-addlocal' } else { 'C4-msi-silent-plain' }
    $facts = Get-KitStepFacts $install -Required
    $before = Read-KitSnapshot 'before'
    $log = Join-Path $script:OutDir "$($script:Label).log"
    $code = Invoke-KitProcess 'msiexec.exe' "/x `"$($kit.Msi)`" /qn /norestart /l*v `"$log`"" 30 'the .msi''s uninstall, /qn'
    $after = Read-KitSnapshot 'after'
    $text = Read-KitLog $log
    Set-KitFact 'kind' $kind
    Set-KitFact 'exit_code' $code
    Set-KitFact 'driver_log' @(Get-DriverLogLines $text)
    Add-KitCheck 'msiexec exited with 0' ($code -eq 0) "$code"
    Add-KitCheck 'FxvadRemove ran' (Test-MsiActionRan $text 'FxvadRemove')
    Test-RemovedClean $after (Get-KitValue (Get-KitValue $facts 'state_before' $null) 'defaults' $null)
}

# ----------------------------------------------------------------------- Phase D (AGENTS.md 2.4)

# Phase D's facts from B3's output alone: the version and product code it backed up, and its
# copy of the A0 run it checked against (a later run of 00-precheck changes nothing here).
function Get-PhaseDFacts {
    $b3 = Get-KitStepFacts 'B3-backup-fxsound' -Required -MustBeOk
    $version = [string](Get-KitValue $b3 'fxsound_version' '')
    $code = [string](Get-KitValue $b3 'fxsound_product_code' '')
    $a0 = Get-KitValue $b3 'a0' $null
    if ($null -eq $a0 -or -not $version -or -not $code -or $version -ne [string](Get-KitValue $a0 'fxsound_version' '') -or $code -ine [string](Get-KitValue $a0 'fxsound_product_code' '')) {
        Stop-KitStep "B3's output does not hold the version, the product code and A0's read it checked against ($version $code)"
    }
    return @{ A0 = $a0; B3 = $b3; Version = $version; Code = $code }
}

function Test-FxsoundRegisteredAs([string]$version, [string]$code) {
    $registration = @(Read-FxsoundRegistration)
    return ($registration.Count -eq 1 -and [string]$registration[0].version -eq $version -and [string]$registration[0].product_code -ieq $code)
}

function Invoke-D1Reinstall {
    $d = Get-PhaseDFacts
    if (Test-FxsoundRegisteredAs $d.Version $d.Code) {
        Write-KitLine "the original FxSound $($d.Version) is registered already: nothing to install"
        Set-KitFact 'already_installed' $true
        return
    }
    if (@(Read-FxsoundRegistration).Count -gt 0) {
        Stop-KitStep 'another version of the original FxSound is registered'
    }
    if (@(Read-CrossFxEntries).Count -gt 0 -or $null -ne (Read-KitRecord)) {
        Stop-KitStep 'CrossFX or its record is installed; its uninstall (C3 or C4-msi-uninstall) runs before Phase D'
    }
    if (@(Read-FxvadDevnodes).Count -gt 0) {
        Stop-KitStep "a $FxvadHardwareId devnode is present; the original's installer would add another"
    }
    $installer = Get-FxsoundInstaller $d.Version
    $log = Join-Path $script:OutDir 'D1-fxsound-install.log'
    # Its own options first, then Windows Installer's: the other order is "Invalid command line".
    $exit = Invoke-KitProcess $installer "/exenoui /exelog `"$log`" /qn /norestart" 30 "the original FxSound's $($d.Version) installer, silent"
    Set-KitFact 'exit_code' $exit
    Set-KitFact 'already_installed' $false
    Add-KitCheck 'the installer exited with 0 or 3010' ($exit -eq 0 -or $exit -eq 3010) "$exit"
    if (-not (Test-FxsoundRegisteredAs $d.Version $d.Code)) {
        Stop-KitStep "the original FxSound $($d.Version) $($d.Code) is not registered after its installer (exit code $exit)"
    }
    Add-KitCheck "the original FxSound $($d.Version) is registered as before ($($d.Code))" $true
    Set-KitFact 'running_after' @(Read-FxsoundProcesses)
}

function ConvertTo-KitRegText([string]$path) {
    if (-not (Test-Path -LiteralPath $path)) { return '' }
    return (Read-KitSharedText $path).Replace("`r`n", "`n").Trim()
}

function Invoke-D2Restore {
    $d = Get-PhaseDFacts
    if (-not (Test-FxsoundRegisteredAs $d.Version $d.Code)) {
        Stop-KitStep 'the original FxSound is not reinstalled yet; D1 first'
    }
    $folder = Get-BackupFolder $d.B3
    $listed = Assert-BackupIntact $folder
    foreach ($processId in @(Read-FxsoundProcesses)) {
        Write-KitLine "the original FxSound runs (PID $processId): closed with taskkill /F before its data is copied back (AGENTS.md section 2.4)"
        foreach ($line in (Invoke-KitNative 'taskkill.exe' @('/F', '/PID', "$processId")).Lines) { Write-KitLine "  $line" }
    }
    $deadline = (Get-Date).AddSeconds(15)
    while (@(Read-FxsoundProcesses).Count -gt 0 -and (Get-Date) -lt $deadline) { Start-Sleep -Milliseconds 500 }
    if (@(Read-FxsoundProcesses).Count -gt 0) {
        Stop-KitStep 'the original FxSound still runs; nothing is copied back'
    }
    $actions = @()
    # %APPDATA%\FxSound whole: what the reinstall wrote is moved aside into the backup folder, kept.
    $appData = Join-Path ([System.Environment]::GetFolderPath('ApplicationData')) 'FxSound'
    $saved = Join-Path $folder 'appdata\FxSound'
    if (Test-Path -LiteralPath $appData) {
        $aside = Join-Path $folder "after-reinstall\appdata-$([DateTime]::Now.ToString('yyyyMMdd-HHmmss'))"
        [void](New-Item -ItemType Directory -Path $aside -Force)
        Move-Item -LiteralPath $appData -Destination $aside
        $actions += "moved what the reinstall wrote in %APPDATA%\FxSound aside to $aside"
    }
    Copy-Item -LiteralPath $saved -Destination (Split-Path -Parent $appData) -Recurse
    $actions += 'copied %APPDATA%\FxSound back whole from the backup'
    $bad = @()
    foreach ($name in @($listed.Keys | Where-Object { $_.StartsWith('appdata/FxSound/') })) {
        $path = Join-Path (Split-Path -Parent $appData) ($name.Substring('appdata/'.Length).Replace('/', '\'))
        if (-not (Test-Path -LiteralPath $path -PathType Leaf) -or (Get-KitSha256 $path) -ne $listed[$name]) { $bad += $name }
    }
    Add-KitCheck '%APPDATA%\FxSound is the backup''s, file for file' ($bad.Count -eq 0) "differ: $($bad -join ', ')"
    # %LOCALAPPDATA%\FxSound: compared, read-only.
    $local = Join-Path ([System.Environment]::GetFolderPath('LocalApplicationData')) 'FxSound'
    $localDiff = @()
    $savedLocal = @($listed.Keys | Where-Object { $_.StartsWith('localappdata/FxSound/') })
    $nowLocal = [ordered]@{}
    if (Test-Path -LiteralPath $local) {
        $nowLocal = Get-KitFolderHashes $local
    }
    foreach ($name in $savedLocal) {
        $rel = $name.Substring('localappdata/FxSound/'.Length)
        if (-not $nowLocal.Contains($rel) -or $nowLocal[$rel] -ne $listed[$name]) { $localDiff += "%LOCALAPPDATA%\FxSound\$rel differs or is missing" }
    }
    foreach ($rel in $nowLocal.Keys) {
        if ($savedLocal -notcontains "localappdata/FxSound/$rel") { $localDiff += "%LOCALAPPDATA%\FxSound\$rel is new" }
    }
    foreach ($line in $localDiff) { Write-KitLine "  compared only: $line" }
    Set-KitFact 'localappdata_differences' ([string[]]$localDiff)
    # The registry: a fresh export compared with the backup's. HKCU\Software\FxSound* and
    # HKCU\Software\DFX: a differing one is imported back. The HKLM DFX keys: compared only, a
    # difference reported, never imported (the reinstall wrote DFX\23\devices for the endpoint it
    # made, whose id may be new; design section 8, Phase D step 9; wave 5 fix round 1, pb2).
    $exports = @((Read-KitSharedText (Join-Path $folder 'exports.json')) | ConvertFrom-Json)
    $regLeft = @()
    $hklmDiffer = @()
    foreach ($export in $exports) {
        $savedFile = Join-Path $folder "reg\$($export.file)"
        $nowFile = Join-Path $script:OutDir "D2-now-$($export.file)"
        $shown = "$($export.key)$(if ($export.view) { " (/reg:$($export.view))" })"
        [void](Export-KitRegistryNow $export $nowFile)
        if ((ConvertTo-KitRegText $savedFile) -ceq (ConvertTo-KitRegText $nowFile)) {
            Write-KitLine "  ${shown}: as saved"
            continue
        }
        $keys = @(Get-RegFileKeys (Read-KitSharedText $savedFile))
        $outside = @($keys | Where-Object { -not (Test-RegKeyRestorable $_) })
        if ($keys.Count -eq 0 -or $outside.Count -gt 0) {
            if ([string]$export.key -like 'HKLM\*') {
                $hklmDiffer += "${shown}: differs from the saved export (compared only, never imported; see D2-now-$($export.file))"
            } else {
                $regLeft += "$($export.file): not imported, it names $($outside -join ', ')"
            }
            continue
        }
        $importArgs = @('import', $savedFile)
        if ($export.view) { $importArgs += "/reg:$($export.view)" }
        $import = Invoke-KitNative 'reg.exe' $importArgs
        $actions += "imported $($export.file) back (reg.exe exit code $($import.Code))"
        if ($import.Code -ne 0) {
            $regLeft += "$($export.file): reg.exe import exited with $($import.Code): $($import.Lines -join ' ')"
            continue
        }
        [void](Export-KitRegistryNow $export $nowFile)
        if ((ConvertTo-KitRegText $savedFile) -cne (ConvertTo-KitRegText $nowFile)) {
            $regLeft += "$($export.file): still differs after the import (values the reinstall added stay; see D2-now-$($export.file))"
        }
    }
    foreach ($line in $regLeft) { Write-KitLine "  registry: $line" }
    foreach ($line in $hklmDiffer) { Write-KitLine "  compared only: $line" }
    Set-KitFact 'registry_left' ([string[]]$regLeft)
    Set-KitFact 'hklm_dfx_differences' ([string[]]$hklmDiffer)
    # The Run value, set back to its recorded data.
    $runs = (Read-KitSharedText (Join-Path $folder 'run-values.json')) | ConvertFrom-Json
    foreach ($hiveName in @('hkcu', 'hklm')) {
        $saved = Get-KitValue $runs $hiveName $null
        $hive = if ($hiveName -eq 'hkcu') { [Microsoft.Win32.RegistryHive]::CurrentUser } else { [Microsoft.Win32.RegistryHive]::LocalMachine }
        $now = Read-RunValue $hive
        if (-not [bool](Get-KitValue $saved 'present' $false)) {
            if ($now.present) { $regLeft += "the $hiveName Run value $FxsoundRunValueName is there now but was not before (left)" }
            continue
        }
        if ($now.present -and $now.data -ceq [string]$saved.data -and $now.kind -eq [string]$saved.kind) {
            continue
        }
        $base = [Microsoft.Win32.RegistryKey]::OpenBaseKey($hive, [Microsoft.Win32.RegistryView]::Registry64)
        try {
            $key = $base.OpenSubKey($RunKey, $true)
            try {
                $key.SetValue($FxsoundRunValueName, [string]$saved.data, [Microsoft.Win32.RegistryValueKind]([string]$saved.kind))
            } finally { $key.Dispose() }
        } finally { $base.Dispose() }
        $actions += "set the $hiveName Run value $FxsoundRunValueName back to its recorded data"
    }
    $runNow = Read-RunValue ([Microsoft.Win32.RegistryHive]::CurrentUser)
    Add-KitCheck "the Run value $FxsoundRunValueName is as recorded" ($runNow.present -eq [bool]$runs.hkcu.present -and (-not $runNow.present -or $runNow.data -ceq [string]$runs.hkcu.data))
    Add-KitCheck 'the registry exports are as saved, or why not is listed' ($regLeft.Count -eq 0) "$($regLeft -join '; ')"
    foreach ($action in $actions) { Write-KitLine "  $action" }
    Set-KitFact 'actions' ([string[]]$actions)
}

function Invoke-D7StartFxsound {
    $d = Get-PhaseDFacts
    if (-not (Test-FxsoundRegisteredAs $d.Version $d.Code)) {
        Stop-KitStep 'the original FxSound is not reinstalled yet'
    }
    if (-not (Test-Path -LiteralPath $FxsoundExe -PathType Leaf)) {
        Stop-KitStep "$FxsoundExe is not there"
    }
    $start = Get-Date
    $running = @(Read-FxsoundProcesses)
    if ($running.Count -gt 0) {
        Write-KitLine "the original FxSound runs already (PID $($running -join ', ')): not started again"
        Set-KitFact 'started_by_step' $false
    } else {
        Write-KitLine 'starting the original FxSound through Explorer, as the Start menu does'
        Start-Process -FilePath 'explorer.exe' -ArgumentList "`"$FxsoundExe`""
        Set-KitFact 'started_by_step' $true
        $deadline = (Get-Date).AddSeconds(10)
        do {
            Start-Sleep -Milliseconds 500
            $running = @(Read-FxsoundProcesses)
        } while ($running.Count -eq 0 -and (Get-Date) -lt $deadline)
    }
    if ($running.Count -eq 0) {
        Stop-KitStep 'the original FxSound did not start within 10 s'
    }
    $first = $running[0]
    $wait = 15 - ((Get-Date) - $start).TotalSeconds
    if ($wait -gt 0) { Start-Sleep -Seconds ([int][Math]::Ceiling($wait)) }
    $now = @(Read-FxsoundProcesses)
    Set-KitFact 'pid' $first
    Add-KitCheck 'the same FxSound.exe still runs about 15 s later' ($now -contains $first) "PID $first; now $($now -join ', ')"
    Write-KitLine 'Claude now looks for its icon by the clock or under the arrow (a screenshot)'
}

function Invoke-D8Check {
    $d = Get-PhaseDFacts
    $folder = Get-BackupFolder $d.B3
    $state = Read-KitSnapshot 'now'
    Add-KitCheck "the original FxSound $($d.Version) is registered as before" (Test-FxsoundRegisteredAs $d.Version $d.Code)
    Add-KitCheck 'the original FxSound runs' (@($state.fxsound_running).Count -gt 0)
    $nodes = @($state.devnodes)
    Add-KitCheck "FxSound Speakers is back: one $FxvadHardwareId devnode without a problem" ($nodes.Count -eq 1 -and [int]$nodes[0].problem -eq 0) "$(@($nodes | ForEach-Object { "$($_.instance) $($_.name) problem $($_.problem)" }) -join '; ')"
    Add-KitCheck 'its endpoint is there (found by name, its id may be new)' (@($state.fxvad_endpoints).Count -ge 1) "$(@($state.fxvad_endpoints | ForEach-Object { "$($_.id) $($_.name)" }) -join '; ')"
    Add-KitCheck "the original's $FxvadInfName package is staged again" (@($state.packages).Count -ge 1) "$((Get-PackageList $state) -join ', ')"
    $runs = (Read-KitSharedText (Join-Path $folder 'run-values.json')) | ConvertFrom-Json
    $runNow = Read-RunValue ([Microsoft.Win32.RegistryHive]::CurrentUser)
    Add-KitCheck "the Run value $FxsoundRunValueName is as recorded" ($runNow.present -eq [bool]$runs.hkcu.present -and (-not $runNow.present -or $runNow.data -ceq [string]$runs.hkcu.data))
    Add-KitCheck 'no CrossFX and no CrossFX record' (@($state.crossfx_entries).Count -eq 0 -and $null -eq $state.record)
    # The defaults against A0's, by name (the original's endpoint id may have changed): a
    # difference is reported to the owner, never changed.
    $a0Names = Get-KitValue $d.A0 'default_names' $null
    $differ = @()
    foreach ($role in $KitRoles) {
        if ([string](Get-KitValue $a0Names $role '') -ne [string]$state.default_names[$role]) {
            $differ += "$role`: A0 '$(Get-KitValue $a0Names $role '')', now '$($state.default_names[$role])'"
        }
    }
    Set-KitFact 'defaults_differ_from_a0' ([string[]]$differ)
    Add-KitCheck 'the default devices are A0''s by name (a difference is reported, never changed)' ($differ.Count -eq 0) "$($differ -join '; ')"
}

# ------------------------------------------------------------------- the record's rows, the end

function Invoke-RecordRows {
    $outputs = [ordered]@{}
    # The earlier runs of a step (<label>.<stamp>.json) that were not ok: named in the rows' notes
    # (wave 5 fix round 1, pb10).
    $earlier = @{}
    foreach ($file in @(Get-ChildItem -LiteralPath $script:OutDir -File -Filter '*.json' | Sort-Object Name)) {
        $form = [regex]::Match($file.Name, '^[A-Za-z0-9-]+(\.\d{8}T\d{6}Z)?\.json$')
        if (-not $form.Success) {
            continue
        }
        $o = (Read-KitSharedText $file.FullName) | ConvertFrom-Json
        $label = [string](Get-KitValue $o 'label' '')
        if (-not $label) {
            continue
        }
        if ($form.Groups[1].Success) {
            $result = [string](Get-KitValue $o 'result' '')
            if ($result -ne 'ok') {
                if (-not $earlier.ContainsKey($label)) { $earlier[$label] = @() }
                $earlier[$label] += "$result at $(Get-KitValue $o 'time_utc' ''): $(Get-KitValue $o 'reason' '')"
            }
        } else {
            $outputs[$label] = $o
        }
    }
    foreach ($label in $earlier.Keys) {
        foreach ($run in $earlier[$label]) { Write-KitLine "  an earlier run of $label was not ok: $run" }
    }
    $verdictPath = Join-Path $script:OutDir 'tone-verdict.txt'
    $verdict = if (Test-Path -LiteralPath $verdictPath -PathType Leaf) { (Read-KitSharedText $verdictPath) } else { '' }
    Write-KitLine "the tone's verdict (out\tone-verdict.txt): $(ConvertFrom-KitToneVerdict $verdict)"
    $info = (Read-KitSharedText (Get-KitFile $KitInfoName))
    $rows = New-KitRecordRows $outputs $info $earlier $verdict
    $path = Save-KitText 'record-rows.toml' $rows.Text
    foreach ($id in $rows.Rows.Keys) {
        Write-KitLine "  $id`: $($rows.Rows[$id])"
        Set-KitFact $id $rows.Rows[$id]
    }
    Write-KitLine "the rows, for release-gate.toml (they replace its pending T-M1, T-M4 and T-M6; bundle = true is a separate reviewed commit):"
    foreach ($line in ($rows.Text -split "`n")) { Write-KitLine "    $line" }
    Write-KitLine "saved as $path"
}

function Invoke-RemoveKit {
    $backups = @()
    $backupRoot = Join-Path $KitProtectedRoot 'backup'
    if (Test-Path -LiteralPath $backupRoot) {
        $backups = @(Get-ChildItem -LiteralPath $backupRoot -Directory)
    }
    if ($backups.Count -gt 0) {
        $marker = Join-Path $KitProtectedRoot $KitBackupCopiedMarker
        if (-not (Test-Path -LiteralPath $marker -PathType Leaf)) {
            Stop-KitStep "no ${KitBackupCopiedMarker}: the backup has not been copied out and checked yet"
        }
        $text = (Read-KitSharedText $marker)
        foreach ($backup in $backups) {
            $list = Join-Path $backup.FullName 'backup-sha256.txt'
            if (-not (Test-Path -LiteralPath $list)) {
                Stop-KitStep "backup\$($backup.Name) has no backup-sha256.txt"
            }
            $line = "$(Get-KitSha256 $list)  backup/$($backup.Name)/backup-sha256.txt"
            if (-not $text.Contains($line)) {
                Stop-KitStep "$KitBackupCopiedMarker does not confirm backup\$($backup.Name) ('$line')"
            }
        }
        $b3 = Get-KitStepFacts 'B3-backup-fxsound'
        if ($null -ne $b3 -and -not (Test-FxsoundRegisteredAs ([string](Get-KitValue $b3 'fxsound_version' '')) ([string](Get-KitValue $b3 'fxsound_product_code' '')))) {
            Stop-KitStep 'the original FxSound is not reinstalled; Phase D ends the sitting before the kit goes'
        }
    }
    Set-Location -LiteralPath $env:SystemRoot
    Write-KitLine "removing $KitProtectedRoot"
    Remove-Item -LiteralPath $KitProtectedRoot -Recurse -Force -ErrorAction SilentlyContinue
    if (Test-Path -LiteralPath $KitProtectedRoot) {
        # A double-click holds the folder as cmd.exe's working directory: it goes a few seconds
        # after that window closes.
        $command = "/c ping -n 6 127.0.0.1 >nul & rd /s /q `"$KitProtectedRoot`" & rd `"$KitChecksRoot`""
        Start-Process -FilePath (Join-Path $env:SystemRoot 'System32\cmd.exe') -ArgumentList $command -WorkingDirectory $env:SystemRoot -WindowStyle Hidden
        Write-KitLine "the folder is in use by this window; it goes about 5 s after the window closes (check: Test-Path '$KitProtectedRoot')"
        return
    }
    if (@(Get-ChildItem -LiteralPath $KitChecksRoot -Force -ErrorAction SilentlyContinue).Count -eq 0) {
        Remove-Item -LiteralPath $KitChecksRoot -Force -ErrorAction SilentlyContinue
    }
    Write-KitLine 'the protected kit is gone'
}

# ------------------------------------------------------------------------------------ dispatch

$table = @{
    '01-protect-kit'          = { Invoke-ProtectKit }
    '00-precheck'             = { Invoke-Precheck }
    'A1-setup-install'        = { Assert-KitProtected; Invoke-A1SetupInstall }
    'A1-stands-aside'         = { Assert-KitProtected; Invoke-A1StandsAside }
    'A1-setup-uninstall'      = { Assert-KitProtected; Invoke-A1SetupUninstall }
    'A2-msi-interactive'      = { Assert-KitProtected; Invoke-A2Msi 'interactive' }
    'A2-msi-silent'           = { Assert-KitProtected; Invoke-A2Msi 'silent' }
    'A2-msi-uninstall'        = { Assert-KitProtected; Invoke-A2MsiUninstall }
    'B3-backup-fxsound'       = { Assert-KitProtected; Invoke-B3Backup }
    'B4-uninstall-fxsound'    = { Assert-KitProtected; Invoke-B4Uninstall }
    'B6-delete-leftover'      = { Assert-KitProtected; Invoke-B6DeleteLeftover }
    'C1-setup-install'        = { Assert-KitProtected; Invoke-C1SetupInstall }
    'C1-start-crossfx'        = { Assert-KitProtected; Invoke-C1StartCrossFx }
    'tone'                    = { Assert-KitProtected; Invoke-Tone }
    'C3-setup-uninstall'      = { Assert-KitProtected; Invoke-C3SetupUninstall }
    'C4-msi-interactive'      = { Assert-KitProtected; Invoke-C4Install 'interactive' }
    'C4-msi-silent-addlocal'  = { Assert-KitProtected; Invoke-C4Install 'addlocal' }
    'C4-msi-silent-plain'     = { Assert-KitProtected; Invoke-C4Install 'plain' }
    'C4-first-start'          = { Assert-KitProtected; Invoke-C4FirstStart }
    'C4-msi-uninstall'        = { Assert-KitProtected; Invoke-C4MsiUninstall }
    'D1-reinstall-fxsound'    = { Assert-KitProtected; Invoke-D1Reinstall }
    'D2-restore-fxsound-data' = { Assert-KitProtected; Invoke-D2Restore }
    'D7-start-fxsound'        = { Assert-KitProtected; Invoke-D7StartFxsound }
    'D8-check'                = { Assert-KitProtected; Invoke-D8Check }
    '90-record-rows'          = { Assert-KitProtected @($KitInfoName); Invoke-RecordRows }
    '99-remove-kit'           = { Assert-KitProtected; Invoke-RemoveKit }
}

$result = 'ok'
$reason = ''
try {
    if (-not $KitSteps.Contains($Step) -or -not $table.ContainsKey($Step)) {
        Stop-KitStep "no step is named '$Step'"
    }
    Write-KitLine "== $Step`: $($KitSteps[$Step])"
    Write-KitLine "   $([DateTime]::UtcNow.ToString('yyyy-MM-dd HH:mm:ss')) UTC, from $($script:KitRoot)"
    & $table[$Step]
    $failed = @($script:Checks | Where-Object { -not $_.ok } | ForEach-Object { $_.name })
    if ($failed.Count -gt 0) {
        $result = 'failed'
        $reason = "$($failed.Count) check(s) failed: $($failed -join '; ')"
    }
} catch {
    $message = $_.Exception.Message
    if ($message.StartsWith('KITSTOP: ')) {
        $reason = $message.Substring(9)
    } else {
        $reason = "unexpected error: $message (line $($_.InvocationInfo.ScriptLineNumber))"
    }
    $result = 'stopped'
}
if ($result -eq 'ok') {
    $last = "${Step}: done"
} else {
    $last = "${Step}: STOPPED - $reason"
}
try {
    Save-KitOutput $result $reason $last
} catch {
    Write-Host (ConvertTo-KitAscii "the output could not be written: $($_.Exception.Message)")
    if ($result -eq 'ok') {
        $result = 'stopped'
        $last = "${Step}: STOPPED - the output could not be written"
    }
}
Write-Host (ConvertTo-KitAscii $last)
if ($result -eq 'ok') { exit 0 } else { exit 1 }
