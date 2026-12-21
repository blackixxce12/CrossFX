<#
.SYNOPSIS
    The driver gate kit's step files (packaging\windows\gate-kit\, package W9) on made-up inputs:
    their form, and dry runs of their read-only and composing parts.

.DESCRIPTION
    Nothing is installed, uninstalled, deleted, played or changed on this computer, and no step of
    the kit is run against the real system. What runs:
      - the form of the folder: one thin .cmd per step of kit-common.ps1's $KitSteps, each the
        same three lines naming its step, CRLF, ASCII; no step waits for a key or for input (no
        pause, set /p, choice, Read-Host, ReadKey, "press any key"); every .ps1 parses in Windows
        PowerShell 5.1 and is ASCII; gate-kit.ps1's rules take the folder (Get-KitStepFiles) and
        a kit holding it (Assert-KitNames, T-B8's list written and read back);
      - kit-common.ps1's pure functions on made-up facts: the hash list, the gate's installers
        among the kit's names, kit-info.txt's CI build, the machine line, the pre-check's stops,
        B6's four checks, the defaults' comparisons, the record's DefaultsBefore, the .reg roots
        Phase D may restore, the backup's hash list, the test tone's bytes (written, never
        played), the record's rows T-M4, T-M1 and T-M6 composed from made-up step outputs, and the
        walk up the parents to a process with an app package, or to where the chain breaks
        (made-up process tables), with the messages that stop a step touching the user's profile
        under one or when it cannot tell (the walk's read of this computer's processes changes
        nothing);
      - kit-step.ps1 itself, copied into -WorkDir, for the one thing it does anywhere: refusing,
        with its last line and exit code 1, to run outside the protected folder.
    It writes -WorkDir\record-rows.toml (the rows of a sitting where every step was ok), which
    crates/crossfx-app/tests/gate_kit.rs holds against the release gate's rule.

    crates/crossfx-app/tests/gate_kit.rs runs this script in the Windows test suite. Exit code 0
    when every case passed, 1 otherwise. ASCII only (Windows PowerShell 5.1).
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$WorkDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$kitDir = Join-Path $here 'gate-kit'
. (Join-Path $here 'payload-checks.ps1')
. (Join-Path $kitDir 'kit-common.ps1')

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

function Assert-Throws([scriptblock]$block, [string]$part) {
    $message = $null
    try {
        & $block *> $null
    } catch {
        $message = $_.Exception.Message
    }
    if ($null -eq $message) { throw "expected a failure naming '$part', but it passed" }
    if ($part -and $message.IndexOf($part, [System.StringComparison]::Ordinal) -lt 0) { throw "expected '$part' in: $message" }
}

function Assert-Equal($expected, $actual, [string]$what) {
    if ("$expected" -cne "$actual") { throw "$what`: expected '$expected', got '$actual'" }
}

# ---- the folder's form ----

$cmdPrefix = '"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0kit-step.ps1" -Step '

Test-Case 'one thin .cmd per step, and a step for every .cmd' {
    $cmds = @(Get-ChildItem -LiteralPath $kitDir -File -Filter '*.cmd' | ForEach-Object { $_.BaseName } | Sort-Object)
    $steps = @($KitSteps.Keys | Sort-Object)
    Assert-Equal ($steps -join ',') ($cmds -join ',') 'the .cmd files'
    foreach ($step in $KitSteps.Keys) {
        $text = [System.IO.File]::ReadAllText((Join-Path $kitDir "$step.cmd"))
        $expected = "@echo off`r`nrem The CrossFX driver gate kit: the step $step (kit-step.ps1). It never waits for a key.`r`nsetlocal EnableDelayedExpansion`r`n$cmdPrefix$step & exit /b !ERRORLEVEL!`r`n"
        if ($text -cne $expected) { throw "$step.cmd is not the step template" }
    }
}

Test-Case 'every step file is ASCII and no step waits for a key or for input' {
    foreach ($file in @(Get-ChildItem -LiteralPath $kitDir -File | Where-Object { $_.Extension -in @('.cmd', '.ps1') })) {
        $bytes = [System.IO.File]::ReadAllBytes($file.FullName)
        if (@($bytes | Where-Object { $_ -gt 127 }).Count -gt 0) { throw "$($file.Name) is not ASCII" }
        $text = [System.Text.Encoding]::ASCII.GetString($bytes)
        foreach ($wait in @('Read-Host', 'ReadKey', 'ReadLine()', '$Host.UI', 'PromptForChoice', 'Get-Credential', 'Out-GridView', 'press any key', 'pause', 'set /p', 'choice ')) {
            foreach ($line in ($text -split "`r?`n")) {
                $code = ($line -replace '#.*$', '').Trim()
                if ($code -and $code.IndexOf($wait, [System.StringComparison]::OrdinalIgnoreCase) -ge 0 -and $code -notmatch '^(rem |<#|\.)') {
                    throw "$($file.Name) waits: '$line'"
                }
            }
        }
    }
}

Test-Case 'every .ps1 of the kit parses in Windows PowerShell 5.1' {
    foreach ($file in @(Get-ChildItem -LiteralPath $kitDir -File -Filter '*.ps1')) {
        $tokens = $null
        $errors = $null
        [void][System.Management.Automation.Language.Parser]::ParseFile($file.FullName, [ref]$tokens, [ref]$errors)
        if ($errors.Count -gt 0) { throw "$($file.Name): $($errors[0].Message) (line $($errors[0].Extent.StartLineNumber))" }
    }
}

# Windows PowerShell 5.1 finds no AppendAllLines or WriteAllLines for an Object[], and arrays joined
# with + are one, casts on their parts or not: gate-kit.ps1's last lines failed on that after the
# kit was made (CI run 47730909182, the first kit build). So the lines are one [string[]] value.
Test-Case 'every AppendAllLines and WriteAllLines of packagingwindows gets one [string[]]' {
    $calls = 0
    foreach ($file in @(Get-ChildItem -LiteralPath $here -Recurse -File -Filter '*.ps1')) {
        $tokens = $null
        $errors = $null
        $ast = [System.Management.Automation.Language.Parser]::ParseFile($file.FullName, [ref]$tokens, [ref]$errors)
        $found = $ast.FindAll({
                param($n)
                $n -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -and
                @('AppendAllLines', 'WriteAllLines') -contains [string]$n.Member.Value
            }, $true)
        foreach ($call in $found) {
            $calls++
            $lines = $call.Arguments[1]
            if ($lines -isnot [System.Management.Automation.Language.ConvertExpressionAst] -or $lines.Type.TypeName.FullName -ne 'string[]') {
                throw "$($file.Name), line $($call.Extent.StartLineNumber): $($lines.Extent.Text)"
            }
        }
    }
    if ($calls -lt 8) { throw "only $calls calls found" }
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

Test-Case 'the kit reads a file another process holds open for appending, as the crash guard holds guard.log' {
    $path = Join-Path $WorkDir 'held-guard.log'
    $line = 'guard: the parent ended with 0xc0000409 after 61 s; disengage_apo true, repair none, restart true'
    $holder = Start-FileHolder $path $line
    try {
        # What C4-first-start and every read of a live writer's file did before: refused.
        $refused = $null
        try { [void][System.IO.File]::ReadAllText($path) } catch { $refused = $_.Exception }
        if ($null -eq $refused) { throw 'ReadAllText read a file another process holds open for writing; this case proves nothing here' }
        if ($refused.InnerException -isnot [System.IO.IOException] -and $refused -isnot [System.IO.IOException]) { throw "ReadAllText failed otherwise: $($refused.Message)" }
        Assert-Equal $line (Read-KitSharedText $path) 'Read-KitSharedText'
        Assert-Equal $line ((New-Object System.Text.UTF8Encoding $false).GetString((Read-KitSharedBytes $path))) 'Read-KitSharedBytes'
        Assert-Equal (Get-KitTextSha256 $line) (Get-KitSha256 $path) 'Get-KitSha256'
        # Held by the reader too, the file can still be renamed, as a guard rotates guard.log.
        $reader = Open-KitSharedRead $path
        try {
            [System.IO.File]::Move($path, "$path.old")
        } finally {
            $reader.Dispose()
        }
        Assert-Equal $line (Read-KitSharedText "$path.old") 'the renamed file'
    } finally {
        Stop-FileHolder $holder $path
    }
    # Text decodes as ReadAllText decodes it: UTF-16 with its byte order mark (msiexec's verbose
    # log), UTF-8 with and without one.
    $utf16 = Join-Path $WorkDir 'msiexec-like.log'
    [System.IO.File]::WriteAllText($utf16, "=== Verbose logging started`r`nProperty(S): FXVAD = 1`r`n", [System.Text.Encoding]::Unicode)
    $utf8 = Join-Path $WorkDir 'utf8-bom.txt'
    [System.IO.File]::WriteAllText($utf8, "record_id = `"x`"`n", (New-Object System.Text.UTF8Encoding $true))
    $plain = Join-Path $WorkDir 'utf8-plain.txt'
    [System.IO.File]::WriteAllBytes($plain, [byte[]](0x61, 0xC3, 0xA9, 0x0A))
    foreach ($file in @($utf16, $utf8, $plain)) {
        Assert-Equal ([System.IO.File]::ReadAllText($file)) (Read-KitSharedText $file) (Split-Path -Leaf $file)
    }
}

Test-Case 'kit-step.ps1 and kit-common.ps1 read files only through the shared reads' {
    foreach ($name in @('kit-step.ps1', 'kit-common.ps1')) {
        $tokens = $null
        $errors = $null
        $ast = [System.Management.Automation.Language.Parser]::ParseFile((Join-Path $kitDir $name), [ref]$tokens, [ref]$errors)
        $calls = @($ast.FindAll({
                    param($node)
                    $node -is [System.Management.Automation.Language.InvokeMemberExpressionAst] -and $node.Static -and
                    $node.Expression.TypeName.FullName -match '^(System\.)?IO\.File$' -and
                    $node.Member.Value -match '^(ReadAllText|ReadAllLines|ReadAllBytes|ReadLines|OpenRead|OpenText)$'
                }, $true) | ForEach-Object { "line $($_.Extent.StartLineNumber): $($_.Extent.Text)" })
        if ($calls.Count -gt 0) { throw "$name reads a file sharing it for reading only: $($calls -join '; ')" }
    }
}

Test-Case 'kit-step.ps1 dispatches exactly the steps' {
    $text = [System.IO.File]::ReadAllText((Join-Path $kitDir 'kit-step.ps1'))
    $table = $text.Substring($text.IndexOf('$table = @{'))
    $table = $table.Substring(0, $table.IndexOf("`n}") + 2)
    $named = @([regex]::Matches($table, "(?m)^\s+'([^']+)'\s+=") | ForEach-Object { $_.Groups[1].Value } | Sort-Object)
    Assert-Equal (@($KitSteps.Keys | Sort-Object) -join ',') ($named -join ',') 'the dispatch table'
    foreach ($line in ($table -split "`n" | Where-Object { $_ -match "^\s+'" })) {
        if ($line -match "'(01-protect-kit|00-precheck)'") { continue }
        if ($line -notmatch '\{ Assert-KitProtected') { throw "a step does not check the protected kit first: $line" }
    }
}

Test-Case 'gate-kit.ps1 takes the folder, and a kit holding it passes T-B7 and T-B8' {
    $files = @(Get-KitStepFiles $kitDir | ForEach-Object { Split-Path -Leaf $_ })
    foreach ($step in $KitSteps.Keys) {
        if ($files -notcontains "$step.cmd") { throw "Get-KitStepFiles leaves out $step.cmd" }
    }
    foreach ($name in @('kit-common.ps1', 'kit-step.ps1')) {
        if ($files -notcontains $name) { throw "Get-KitStepFiles leaves out $name" }
    }
    if ($files -contains 'FOLDER.txt') { throw 'FOLDER.txt goes into the kit' }
    $kit = Join-Path $WorkDir 'kit'
    [void](New-Item -ItemType Directory -Path $kit)
    foreach ($file in @(Get-KitStepFiles $kitDir)) { Copy-Item -LiteralPath $file -Destination $kit }
    foreach ($n in @('crossfx-1.1.0-windows-x64-setup.exe', 'crossfx-1.1.0-windows-x64.msi', 'crossfx-1.1.1-upgradetest-windows-x64-setup.exe', 'crossfx-1.1.1-upgradetest-windows-x64.msi', 'crossfx-1.1.0-crashtest-windows-x64-setup.exe', 'fxsound-driver-v14.1.0.0-source.zip', 'kit-info.txt')) {
        [System.IO.File]::WriteAllText((Join-Path $kit $n), "made-up $n")
    }
    Assert-KitNames $kit
    [void](Write-KitHashList $kit)
    [void](Assert-KitHashList $kit)
    $list = ConvertFrom-KitHashList ([System.IO.File]::ReadAllText((Join-Path $kit $KitHashListName)))
    if (-not $list.Contains('00-precheck.cmd') -or -not $list.Contains('kit-step.ps1')) { throw 'the kit list leaves a step file out' }
    $pair = Get-KitInstallerNames ([string[]]@($list.Keys))
    Assert-Equal 'crossfx-1.1.0-windows-x64-setup.exe' $pair.Setup 'the gate''s setup program'
    Assert-Equal 'crossfx-1.1.0-windows-x64.msi' $pair.Msi 'the gate''s .msi'
}

# ---- kit-common.ps1's facts against the repository's ----

Test-Case 'the driver''s facts are manifest.toml''s and crossfx-core''s' {
    $manifest = [System.IO.File]::ReadAllText((Join-Path $here 'fxvad\manifest.toml'))
    $inf = $manifest.Substring($manifest.IndexOf('role = "inf"'))
    $inf = $inf.Substring(0, $inf.IndexOf('[[file]]'))
    Assert-Equal ([regex]::Match($inf, '(?m)^placed_sha256 = "([0-9a-f]{64})"').Groups[1].Value) $FxvadPlacedInfSha256 'placed_sha256'
    Assert-Equal ([regex]::Match($inf, '(?m)^provider = "([^"]+)"').Groups[1].Value) $FxvadProvider 'provider'
    $ver = [regex]::Match($inf, '(?m)^driver_ver = "(\d\d)/(\d\d)/(\d{4}),([0-9.]+)"')
    Assert-Equal "$($ver.Groups[3].Value)-$($ver.Groups[1].Value)-$($ver.Groups[2].Value)" $FxvadDate 'the date'
    Assert-Equal $ver.Groups[4].Value $FxvadVersion 'the version'
    if ([regex]::Match($inf, "(?m)^hardware_id = '([^']+)'").Groups[1].Value -ine $FxvadHardwareId) { throw 'the hardware id' }
    $core = [System.IO.File]::ReadAllText((Join-Path $here '..\..\crates\crossfx-core\src\fxvad.rs'))
    Assert-Equal ([regex]::Match($core, 'FXSOUND_UPGRADE_CODE: &str = "(\{[0-9A-F-]+\})"').Groups[1].Value) $FxsoundUpgradeCode 'the upgrade code'
    foreach ($name in $FxvadEndpointNames) {
        if (-not $core.Contains("(`"$name`",")) { throw "crossfx-core's DRIVER_NAMES has no '$name'" }
    }
    foreach ($version in $FxsoundReleases.Keys) {
        $pin = $FxsoundReleases[$version]
        if ($pin.ProductCode -cnotmatch '^\{[0-9A-F]{8}(-[0-9A-F]{4}){3}-[0-9A-F]{12}\}$' -or $pin.Sha256 -cnotmatch '^[0-9a-f]{64}$' -or $pin.Size -lt 1000000) { throw "the pin of $version" }
    }
    Assert-Equal '1.2.16.0,1.2.17.0,1.2.18.0' (@($FxsoundReleases.Keys) -join ',') 'the versions AGENTS.md section 2.4 pins'
}

Test-Case 'gate-kit.ps1 writes kit-info.txt in the form the record''s crossfx_build is read from' {
    $gateKit = [System.IO.File]::ReadAllText((Join-Path $here 'gate-kit.ps1'))
    foreach ($part in @('"run:     $run"', '/actions/runs/$($env:GITHUB_RUN_ID) (attempt', '"the gate''s build ($($gate.Version)):"')) {
        if (-not $gateKit.Contains($part)) { throw "gate-kit.ps1 no longer writes $part" }
    }
    $info = "CrossFX: the driver gate's kit (driver design rev 3, section 8). Never published.`r`ncommit:  0123`r`nrun:     https://github.com/blackixxce12/CrossFX/actions/runs/47620849479 (attempt 2)`r`n`r`nthe gate's build (1.1.0):`r`n    crossfx-1.1.0-windows-x64-setup.exe`r`n"
    Assert-Equal 'CI run 47620849479, 1.1.0' (Get-KitCiBuild $info) 'crossfx_build'
    Assert-Throws { Get-KitCiBuild "run:     a local build (never for the owner's PC)`r`nthe gate's build (1.1.0):" } 'not built by CI'
    Assert-Throws { Get-KitCiBuild 'run:     https://github.com/a/b/actions/runs/1 (attempt 1)' } 'version'
}

# ---- pure functions ----

Test-Case 'the hash list: sha256sum''s form, one level, once each' {
    $a = 'a' * 64
    $b = 'b' * 64
    $map = ConvertFrom-KitHashList "$a  00-precheck.cmd`n$b  kit-step.ps1`n"
    Assert-Equal $b $map['kit-step.ps1'] 'a listed hash'
    Assert-Throws { ConvertFrom-KitHashList "$a  00-precheck.cmd`r`n" } 'CR'
    Assert-Throws { ConvertFrom-KitHashList "$([char]0xFEFF)$a  x.cmd`n" } 'byte-order mark'
    Assert-Throws { ConvertFrom-KitHashList "$a  sub/x.cmd`n" } 'one level'
    Assert-Throws { ConvertFrom-KitHashList "$a  ..`n" } 'one level'
    Assert-Throws { ConvertFrom-KitHashList "$a  x.cmd`n$b  X.CMD`n" } 'twice'
    Assert-Throws { ConvertFrom-KitHashList "$a  kit-sha256.txt`n" } 'itself'
    Assert-Throws { ConvertFrom-KitHashList '' } 'empty'
}

Test-Case 'the gate''s installers among the kit''s names' {
    Assert-Throws { Get-KitInstallerNames @('crossfx-1.1.0-windows-x64-setup.exe', 'crossfx-1.1.1-windows-x64.msi') } 'one version'
    Assert-Throws { Get-KitInstallerNames @('crossfx-1.1.0-crashtest-windows-x64-setup.exe', 'crossfx-1.1.0-windows-x64.msi') } 'not one of each'
}

Test-Case 'the machine line names Windows, never a person' {
    Assert-Equal "owner's PC: Windows 11 Home x64, build 26300.7000" (Get-KitMachineLine @{ build = 26300; ubr = 7000; edition_id = 'Core'; arch = 'x64' }) 'the machine'
    Assert-Equal "owner's PC: Windows 10 Pro x64, build 19045" (Get-KitMachineLine @{ build = 19045; edition_id = 'Professional'; arch = 'x64' }) 'the machine'
}

function New-GoodPrecheck {
    return [ordered]@{
        build = 26300; ubr = 7000; edition_id = 'Core'; arch = 'x64'
        secure_boot = 'off'; memory_integrity = 'off'
        integrity_self = 0x3000; integrity_explorer = @(0x3000)
        filter_administrator_token = 0
        e1b_kit_present = $false; fxproperties_hits = @(); fxproperties_unreadable = $false
        fxsound_version = '1.2.18.0'; fxsound_product_code = '{EC23DEC8-F336-47F7-8B65-24F9F530744E}'
        fxsound_products = @([ordered]@{ version = '1.2.18.0'; product_code = '{EC23DEC8-F336-47F7-8B65-24F9F530744E}' })
        crossfx_installed = $false
        smart_app_control = 2
    }
}

Test-Case 'the pre-check stops below High, with the E1b kit, a CLSID left, an unpinned FxSound, CrossFX installed or Smart App Control on' {
    $stops = @(Get-PrecheckStops (New-GoodPrecheck))
    if ($stops.Count -ne 0) { throw "a good PC stops: $($stops -join '; ')" }
    $cases = @(
        @{ Key = 'integrity_self'; Value = 0x2000; Part = 'this step runs below High' },
        @{ Key = 'integrity_explorer'; Value = @(0x3000, 0x2000); Part = 'Admin Approval Mode is on' },
        @{ Key = 'integrity_explorer'; Value = @(); Part = 'no explorer.exe' },
        @{ Key = 'e1b_kit_present'; Value = $true; Part = 'E1b kit' },
        @{ Key = 'fxproperties_hits'; Value = @('Render x {6F9A2C14-8E37-4B5D-9A21-C7E05F3B1D88}'); Part = 'CLSID is listed' },
        @{ Key = 'fxproperties_unreadable'; Value = $true; Part = 'could not be read' },
        @{ Key = 'fxsound_version'; Value = ''; Part = 'not registered' },
        @{ Key = 'fxsound_version'; Value = '1.2.19.0'; Part = 'pins no installer' },
        @{ Key = 'fxsound_product_code'; Value = '{5E5C926D-4257-4A4E-9324-30E5A5720C43}'; Part = 'not {EC23DEC8' },
        @{ Key = 'crossfx_installed'; Value = $true; Part = 'CrossFX is installed' },
        @{ Key = 'smart_app_control'; Value = 1; Part = 'Smart App Control is on' }
    )
    foreach ($case in $cases) {
        $facts = New-GoodPrecheck
        $facts[$case.Key] = $case.Value
        $found = @(Get-PrecheckStops $facts)
        if (@($found | Where-Object { $_.Contains($case.Part) }).Count -eq 0) { throw "$($case.Key) = $($case.Value): no stop naming '$($case.Part)' ($($found -join '; '))" }
    }
    # Read back from a step's JSON, a list that came out empty or null is still no stop.
    $json = (New-GoodPrecheck | ConvertTo-Json -Depth 6 | ConvertFrom-Json)
    $json.fxproperties_hits = $null
    if (@(Get-PrecheckStops $json).Count -ne 0) { throw 'a JSON null list stops' }
}

function New-Package([string]$name, [string]$provider = 'FxSound', [string]$version = '14.1.0.0', [string]$date = '2021-03-17') {
    return New-KitPackage $name "C:\Windows\System32\DriverStore\FileRepository\fxvad.inf_amd64_0123\fxvad.inf" $provider $version $date
}

Test-Case 'B6: the four checks, and nothing deleted on any mismatch' {
    $good = @{ 'oem12.inf' = $FxvadPlacedInfSha256 }
    $v = Get-LeftoverVerdict @() @{} @()
    Assert-Equal 'none' $v.action 'no package left'
    $v = Get-LeftoverVerdict @((New-KitPackage 'oem3.inf' 'C:\x\other.inf' 'Realtek' '1.0' '2020-01-01')) @{} @()
    Assert-Equal 'none' $v.action 'another package only'
    $v = Get-LeftoverVerdict @((New-Package 'oem12.inf')) $good @()
    Assert-Equal 'delete' $v.action 'all four hold'
    Assert-Equal 'oem12.inf' $v.published 'the published name'
    Assert-Equal 5 @($v.checks).Count 'the four checks and the device line'
    if (@($v.checks | Where-Object { -not $_.ok }).Count -ne 0) { throw 'a check of a package to delete is not ok' }
    foreach ($case in @(
            @{ P = (New-Package 'oem12.inf' 'FxSound LLC'); H = $good; D = @(); Part = 'provider' },
            @{ P = (New-Package 'oem12.inf' 'FxSound' '14.0.2.0'); H = $good; D = @(); Part = '14.0.2.0' },
            @{ P = (New-Package 'oem12.inf' 'FxSound' '14.1.0.0' '2021-03-18'); H = $good; D = @(); Part = '2021-03-18' },
            @{ P = (New-Package 'oem12.inf'); H = @{ 'oem12.inf' = ('0' * 64) }; D = @(); Part = 'SHA-256' },
            @{ P = (New-Package 'oem12.inf'); H = @{}; D = @(); Part = 'SHA-256' },
            @{ P = (New-Package 'fxvad.inf'); H = @{ 'fxvad.inf' = $FxvadPlacedInfSha256 }; D = @(); Part = 'not oem' },
            @{ P = (New-Package 'oem12.inf'); H = $good; D = @([ordered]@{ instance = 'ROOT\MEDIA\0000' }); Part = 'in use' })) {
        $v = Get-LeftoverVerdict @($case.P) $case.H $case.D
        Assert-Equal 'keep' $v.action "the case '$($case.Part)'"
        if (@($v.reasons | Where-Object { $_.Contains($case.Part) }).Count -eq 0) { throw "no reason naming '$($case.Part)': $($v.reasons -join '; ')" }
        # The printed list shows the failing check too (wave 5 fix round 1, pb11).
        if (@($v.checks | Where-Object { -not $_.ok }).Count -eq 0) { throw "the case '$($case.Part)' prints every check ok" }
    }
    $v = Get-LeftoverVerdict @((New-Package 'oem12.inf'), (New-Package 'oem13.inf')) @{ 'oem12.inf' = $FxvadPlacedInfSha256; 'oem13.inf' = $FxvadPlacedInfSha256 } @()
    Assert-Equal 'keep' $v.action 'two packages'
}

Test-Case 'B5''s dates as DISM and pnputil give them' {
    Assert-Equal '2021-03-17' (ConvertTo-KitIsoDate ([DateTime]::new(2021, 3, 17))) 'a DateTime'
    Assert-Equal '2021-03-17' (ConvertTo-KitIsoDate '2021-03-17T00:00:00') 'ISO'
    Assert-Equal '2021-03-17' (ConvertTo-KitIsoDate '03/17/2021') 'the invariant form'
    Assert-Equal '' (ConvertTo-KitIsoDate 'not a date') 'not a date'
}

Test-Case 'the defaults: roles on the FxSound endpoint, differences, the record''s DefaultsBefore' {
    $fx = '{0.0.0.00000000}.{aaaaaaaa-0000-0000-0000-000000000001}'
    $real = '{0.0.0.00000000}.{bbbbbbbb-0000-0000-0000-000000000002}'
    $usb = '{0.0.0.00000000}.{cccccccc-0000-0000-0000-000000000003}'
    $d = [ordered]@{ console = $fx; multimedia = $fx.ToUpperInvariant(); communications = $usb }
    Assert-Equal 'console,multimedia' (@(Get-RolesOn $d @($fx)) -join ',') 'the roles on the endpoint'
    Assert-Equal '' (@(Get-RolesOn $d @()) -join ',') 'no endpoint'
    $before = [ordered]@{ console = $real; multimedia = $real; communications = $usb }
    Assert-Equal 'console,multimedia' (@(Compare-KitDefaults $before $d) -join ',') 'the differences'
    Assert-Equal 0 @(Compare-KitDefaults $before $before).Count 'none'
    $lines = @("console=$real", "multimedia=$real", "communications=$usb")
    $map = ConvertFrom-DefaultsBeforeLines $lines
    Assert-Equal $usb $map.communications 'communications='
    Assert-Equal 0 @(Get-Session0Divergence $lines $before).Count 'session 0 read what the user reads'
    Assert-Equal 'communications' (@(Get-Session0Divergence @("console=$real", "multimedia=$real", 'communications=') $before) -join ',') 'a role recorded as none'
    $json = ($before | ConvertTo-Json | ConvertFrom-Json)
    Assert-Equal 0 @(Compare-KitDefaults $json $before).Count 'a read from a step''s JSON'
}

Test-Case 'Phase D imports a .reg only under the original''s own HKCU roots; HKLM DFX is compared only' {
    $text = "Windows Registry Editor Version 5.00`r`n`r`n[HKEY_CURRENT_USER\Software\FxSound]`r`n`"a`"=`"b`"`r`n`r`n[HKEY_CURRENT_USER\Software\FxSound\Presets]`r`n"
    $keys = @(Get-RegFileKeys $text)
    Assert-Equal 2 $keys.Count 'the keys'
    foreach ($key in @('HKEY_CURRENT_USER\Software\FxSound', 'HKEY_CURRENT_USER\Software\FxSoundLLC\X', 'HKEY_CURRENT_USER\Software\DFX')) {
        if (-not (Test-RegKeyRestorable $key)) { throw "$key is refused" }
    }
    foreach ($key in @('HKEY_CURRENT_USER\Software\Microsoft\Windows\CurrentVersion\Run', 'HKEY_LOCAL_MACHINE\SOFTWARE\CrossFX', 'HKEY_LOCAL_MACHINE\SYSTEM\CurrentControlSet\Services\fxvad', 'HKEY_CURRENT_USER\Software\DFXother', 'HKEY_LOCAL_MACHINE\SOFTWARE\Microsoft\DFX', 'HKEY_LOCAL_MACHINE\SOFTWARE\DFX', 'HKEY_LOCAL_MACHINE\SOFTWARE\DFX\23\devices', 'HKEY_LOCAL_MACHINE\SOFTWARE\WOW6432Node\DFX')) {
        if (Test-RegKeyRestorable $key) { throw "$key is taken" }
    }
}

Test-Case 'the backup''s hash list: written, read back, nothing outside its folder' {
    $folder = Join-Path $WorkDir 'backup\20261208-101500'
    [void](New-Item -ItemType Directory -Path (Join-Path $folder 'appdata\FxSound\Presets'))
    [System.IO.File]::WriteAllText((Join-Path $folder 'appdata\FxSound\FxSound.settings'), 'made-up')
    [System.IO.File]::WriteAllText((Join-Path $folder 'appdata\FxSound\Presets\Music.fac'), 'made-up preset')
    $hashes = Get-KitFolderHashes $folder
    $text = Format-KitHashLines $hashes
    if ($text.Contains("`r")) { throw 'CR in the list' }
    $back = ConvertFrom-KitFolderHashList $text
    Assert-Equal 2 $back.Count 'the files'
    Assert-Equal (Get-KitSha256 (Join-Path $folder 'appdata\FxSound\Presets\Music.fac')) $back['appdata/FxSound/Presets/Music.fac'] 'a file''s hash'
    Assert-Throws { ConvertFrom-KitFolderHashList "$('0' * 64)  ../x`n" } 'outside'
    Assert-Throws { ConvertFrom-KitFolderHashList "$('0' * 64)  C:/x`n" } 'outside'
}

Test-Case 'the test tone: 10 s at 48 kHz, 16-bit stereo, -20 dBFS (written, never played)' {
    $bytes = New-KitToneBytes 10 500 -20
    Assert-Equal (44 + 48000 * 10 * 4) $bytes.Length 'the size'
    Assert-Equal 'RIFF' ([System.Text.Encoding]::ASCII.GetString($bytes, 0, 4)) 'RIFF'
    Assert-Equal 'WAVEfmt ' ([System.Text.Encoding]::ASCII.GetString($bytes, 8, 8)) 'WAVE'
    Assert-Equal 1 ([BitConverter]::ToInt16($bytes, 20)) 'PCM'
    Assert-Equal 2 ([BitConverter]::ToInt16($bytes, 22)) 'channels'
    Assert-Equal 48000 ([BitConverter]::ToInt32($bytes, 24)) 'the rate'
    Assert-Equal 16 ([BitConverter]::ToInt16($bytes, 34)) 'the bits'
    $peak = 0
    for ($i = 44; $i -lt $bytes.Length; $i += 400) {
        $s = [Math]::Abs([int][BitConverter]::ToInt16($bytes, $i))
        if ($s -gt $peak) { $peak = $s }
    }
    if ($peak -lt 3000 -or $peak -gt 3300) { throw "the peak is $peak, not about 3277 (-20 dBFS)" }
    Assert-Equal 0 ([BitConverter]::ToInt16($bytes, 44)) 'the fade in'
    $wav = Join-Path $WorkDir 'tone.wav'
    [System.IO.File]::WriteAllBytes($wav, $bytes)
}

# ---- the record's rows ----

$recordId1 = '{11111111-2222-3333-4444-555555555555}'
function New-Output([string]$label, [string]$result, $facts, [string]$time = '2026-12-08T08:00:00Z') {
    $o = [ordered]@{ step = ($label -replace '-(interactive|addlocal|plain)$', ''); label = $label; time_utc = $time; result = $result; reason = ''; checks = @(); facts = $facts }
    return ($o | ConvertTo-Json -Depth 8 | ConvertFrom-Json)
}

function New-SittingOutputs {
    $outputs = [ordered]@{}
    $outputs['00-precheck'] = New-Output '00-precheck' 'ok' (New-GoodPrecheck) '2026-12-08T06:00:00Z'
    foreach ($label in @('A1-setup-install', 'A1-stands-aside', 'A1-setup-uninstall', 'A2-msi-interactive', 'A2-msi-uninstall-interactive', 'A2-msi-silent', 'A2-msi-uninstall-silent')) {
        $outputs[$label] = New-Output $label 'ok' ([ordered]@{}) '2026-12-08T06:30:00Z'
    }
    $outputs['tone'] = New-Output 'tone' 'ok' ([ordered]@{ device = '{0.0.0.00000000}.{fx}'; device_name = 'Speakers (FxSound Audio Enhancer)' })
    $outputs['B6-delete-leftover'] = New-Output 'B6-delete-leftover' 'ok' ([ordered]@{ action = 'delete'; published = 'oem12.inf'; deleted = $true; reason = 'deleted oem12.inf'; leftover_fxsound_package = $false })
    $outputs['C1-setup-install'] = New-Output 'C1-setup-install' 'ok' ([ordered]@{ defaults_moved = @('console', 'multimedia', 'communications'); defaults_restored = $true; e1 = 'driver helper: E1: oem13.inf staged'; record_id = $recordId1 })
    $outputs['C1-start-crossfx'] = New-Output 'C1-start-crossfx' 'ok' ([ordered]@{})
    foreach ($kind in @('interactive', 'addlocal')) {
        $install = if ($kind -eq 'interactive') { 'C4-msi-interactive' } else { 'C4-msi-silent-addlocal' }
        $outputs[$install] = New-Output $install 'ok' ([ordered]@{ kind = $kind; defaults_moved = @('console', 'multimedia', 'communications'); defaults_restore_pending = $true; session0_matches_user = $true; session0_diverged_roles = @() })
        $outputs["C4-first-start-$kind"] = New-Output "C4-first-start-$kind" 'ok' ([ordered]@{ kind = $kind; one_shot_ok = $true })
    }
    foreach ($label in @('C4-msi-silent-plain', 'C3-setup-uninstall', 'C4-msi-uninstall-interactive', 'C4-msi-uninstall-addlocal', 'C4-msi-uninstall-plain')) {
        $outputs[$label] = New-Output $label 'ok' ([ordered]@{}) '2026-12-08T20:30:00Z'
    }
    return $outputs
}

$kitInfo = "run:     https://github.com/blackixxce12/CrossFX/actions/runs/47700000001 (attempt 1)`r`n`r`nthe gate's build (1.1.0):`r`n"
# Claude's verdict on the tone (out\tone-verdict.txt), as it writes it.
$toneMoved = "crossfx_meter_moved = true`r`nscreens = 05-tone-1.png, 05-tone-2.png`r`n"

function Get-RowBlock([string]$text, [string]$id) {
    $at = $text.IndexOf("id = `"$id`"")
    if ($at -lt 0) { throw "no row $id" }
    $end = $text.IndexOf('[[check]]', $at)
    if ($end -lt 0) { $end = $text.Length }
    return $text.Substring($at, $end - $at)
}

Test-Case 'the rows of a sitting where every step was ok: T-M4, T-M1 and T-M6 passed' {
    $rows = New-KitRecordRows (New-SittingOutputs) $kitInfo $null $toneMoved
    foreach ($id in @('T-M4', 'T-M1', 'T-M6')) { Assert-Equal 'passed' $rows.Rows[$id] $id }
    $t1 = Get-RowBlock $rows.Text 'T-M1'
    foreach ($line in @('installer = ["setup", "msi"]', 'crossfx_build = "CI run 47700000001, 1.1.0"', "machine = `"owner's PC: Windows 11 Home x64, build 26300.7000`"", 'apo_step = false', 'memory_integrity = "off"', 'secure_boot = "off"', 'leftover_fxsound_package = false', 'defaults_moved_setup = ["console", "multimedia", "communications"]', 'defaults_restored_setup = true', 'defaults_restored_msi = true', 'msi_session0_matches_user = true', 'msi_session0_diverged_in = []')) {
        if (-not $t1.Contains($line)) { throw "T-M1 has no '$line':`n$t1" }
    }
    # Baku is UTC+4: a step at 20:30 UTC is the next day there.
    if (-not (Get-RowBlock $rows.Text 'T-M6').Contains('date = "2026-12-09"')) { throw "T-M6's date is not Baku's" }
    if (-not (Get-RowBlock $rows.Text 'T-M4').Contains('date = "2026-12-08"')) { throw "T-M4's date" }
    if ((Get-RowBlock $rows.Text 'T-M4').Contains('leftover_fxsound_package')) { throw 'T-M4 says what B6 did, which ran after it' }
    if ($rows.Text.Contains("`r") -or @([System.Text.Encoding]::UTF8.GetBytes($rows.Text) | Where-Object { $_ -gt 127 }).Count -gt 0) { throw 'the rows are not plain ASCII with LF' }
    [System.IO.File]::WriteAllText((Join-Path $WorkDir 'record-rows.toml'), $rows.Text, (New-Object System.Text.UTF8Encoding $false))
}

Test-Case 'a step not run leaves its row pending; a step not ok fails it' {
    $outputs = New-SittingOutputs
    $outputs.Remove('C4-msi-uninstall-plain')
    $outputs['A2-msi-silent'] = New-Output 'A2-msi-silent' 'failed' ([ordered]@{})
    $rows = New-KitRecordRows $outputs $kitInfo $null $toneMoved
    Assert-Equal 'failed' $rows.Rows['T-M4'] 'T-M4'
    Assert-Equal 'passed' $rows.Rows['T-M1'] 'T-M1'
    Assert-Equal 'pending' $rows.Rows['T-M6'] 'T-M6'
    $t6 = Get-RowBlock $rows.Text 'T-M6'
    if ($t6.Contains('installer') -or $t6.Contains('date') -or -not $t6.Contains('C4-msi-uninstall-plain')) { throw "a pending row carries a result's field or does not say what is missing:`n$t6" }
    if (-not (Get-RowBlock $rows.Text 'T-M4').Contains('Not ok: A2-msi-silent.')) { throw 'the failed row does not say why' }
    $outputs = New-SittingOutputs
    $outputs.Remove('B6-delete-leftover')
    $rows = New-KitRecordRows $outputs $kitInfo $null $toneMoved
    Assert-Equal 'pending' $rows.Rows['T-M1'] 'T-M1 without B6'
    Assert-Equal 'passed' $rows.Rows['T-M4'] 'T-M4 without B6'
}

Test-Case 'T-M1 fails on a session-0 divergence, a one-shot left undone or the setup''s restore' {
    $outputs = New-SittingOutputs
    $outputs['C4-msi-silent-addlocal'] = New-Output 'C4-msi-silent-addlocal' 'ok' ([ordered]@{ kind = 'addlocal'; defaults_moved = @('console', 'multimedia', 'communications'); defaults_restore_pending = $true; session0_matches_user = $false; session0_diverged_roles = @('communications') })
    $rows = New-KitRecordRows $outputs $kitInfo $null $toneMoved
    Assert-Equal 'failed' $rows.Rows['T-M1'] 'T-M1'
    $t1 = Get-RowBlock $rows.Text 'T-M1'
    if (-not $t1.Contains('msi_session0_matches_user = false') -or -not $t1.Contains('msi_session0_diverged_in = ["addlocal"]')) { throw "the divergence:`n$t1" }
    $outputs = New-SittingOutputs
    $outputs['C4-first-start-interactive'] = New-Output 'C4-first-start-interactive' 'ok' ([ordered]@{ kind = 'interactive'; one_shot_ok = $false })
    $rows = New-KitRecordRows $outputs $kitInfo $null $toneMoved
    if (-not (Get-RowBlock $rows.Text 'T-M1').Contains('defaults_restored_msi = false')) { throw 'the one-shot' }
    $outputs = New-SittingOutputs
    $outputs['C1-setup-install'] = New-Output 'C1-setup-install' 'ok' ([ordered]@{ defaults_moved = @(); defaults_restored = $false })
    $rows = New-KitRecordRows $outputs $kitInfo $null $toneMoved
    $t1 = Get-RowBlock $rows.Text 'T-M1'
    if (-not $t1.Contains('defaults_restored_setup = false') -or -not $t1.Contains('defaults_moved_setup = []')) { throw "the setup's restore:`n$t1" }
}

Test-Case 'the rows say what B6 did; a local kit and an unread A0 are refused' {
    $outputs = New-SittingOutputs
    $outputs['B6-delete-leftover'] = New-Output 'B6-delete-leftover' 'stopped' ([ordered]@{ action = 'keep'; published = 'oem12.inf'; deleted = $false; reason = 'not deleted: its provider is ''x'''; leftover_fxsound_package = $true })
    $rows = New-KitRecordRows $outputs $kitInfo $null $toneMoved
    $t1 = Get-RowBlock $rows.Text 'T-M1'
    if (-not $t1.Contains('leftover_fxsound_package = true') -or -not $t1.Contains('B6 deleted nothing')) { throw "the leftover:`n$t1" }
    Assert-Throws { New-KitRecordRows (New-SittingOutputs) "run:     a local build (never for the owner's PC)`r`nthe gate's build (1.1.0):`r`n" } 'not built by CI'
    $outputs = New-SittingOutputs
    $outputs.Remove('00-precheck')
    Assert-Throws { New-KitRecordRows $outputs $kitInfo $null $toneMoved } '00-precheck'
    $outputs = New-SittingOutputs
    $outputs['00-precheck'] = New-Output '00-precheck' 'ok' ([ordered]@{ build = 26300; edition_id = 'Core'; secure_boot = 'unsupported'; memory_integrity = 'on' })
    $t4 = Get-RowBlock (New-KitRecordRows $outputs $kitInfo $null $toneMoved).Text 'T-M4'
    if (-not $t4.Contains('secure_boot = "off"') -or -not $t4.Contains('not supported by the firmware') -or -not $t4.Contains('memory_integrity = "on"')) { throw "Secure Boot unsupported:`n$t4" }
}

Test-Case 'T-M1 needs Claude''s tone verdict: missing leaves it pending, a still meter fails it' {
    Assert-Equal 'moved' (ConvertFrom-KitToneVerdict $toneMoved) 'moved'
    Assert-Equal 'still' (ConvertFrom-KitToneVerdict "crossfx_meter_moved = false`n") 'still'
    Assert-Equal 'missing' (ConvertFrom-KitToneVerdict '') 'no file'
    Assert-Equal 'missing' (ConvertFrom-KitToneVerdict "crossfx_meter_moved = yes`n") 'not true or false'
    $rows = New-KitRecordRows (New-SittingOutputs) $kitInfo $null ''
    Assert-Equal 'pending' $rows.Rows['T-M1'] 'no verdict'
    if (-not (Get-RowBlock $rows.Text 'T-M1').Contains('tone-verdict.txt')) { throw 'the pending row does not name the verdict' }
    Assert-Equal 'passed' $rows.Rows['T-M4'] 'T-M4 without a verdict'
    Assert-Equal 'passed' $rows.Rows['T-M6'] 'T-M6 without a verdict'
    $rows = New-KitRecordRows (New-SittingOutputs) $kitInfo $null "crossfx_meter_moved = false`r`n"
    Assert-Equal 'failed' $rows.Rows['T-M1'] 'a still meter'
    if (-not (Get-RowBlock $rows.Text 'T-M1').Contains('did not go through the driver')) { throw 'the failed row does not say why' }
    $outputs = New-SittingOutputs
    $outputs.Remove('tone')
    Assert-Equal 'pending' (New-KitRecordRows $outputs $kitInfo $null $toneMoved).Rows['T-M1'] 'no tone step'
}

Test-Case 'a step''s earlier run that was not ok is named in its row''s notes' {
    $earlier = @{ 'C1-setup-install' = @('failed at 2026-12-08T07:00:00Z: 1 check(s) failed: the defaults after the settle window are the ones before the install') }
    $rows = New-KitRecordRows (New-SittingOutputs) $kitInfo $earlier $toneMoved
    Assert-Equal 'passed' $rows.Rows['T-M1'] 'T-M1'
    $t1 = Get-RowBlock $rows.Text 'T-M1'
    if (-not $t1.Contains('Earlier runs not ok, repeated since: C1-setup-install (failed at 2026-12-08T07:00:00Z: 1 check(s) failed:')) { throw "the earlier run:`n$t1" }
    if ((Get-RowBlock $rows.Text 'T-M4').Contains('Earlier runs')) { throw 'another row names it' }
}

Test-Case 'a native program''s stderr is text, not a terminating error, and its exit code decides' {
    # reg.exe import writes its success message to stderr; under Stop that threw in 5.1 (pb1).
    $ErrorActionPreference = 'Stop'
    $run = Invoke-KitNative (Join-Path $env:SystemRoot 'System32\cmd.exe') @('/d', '/c', 'echo to-stdout & echo to-stderr 1>&2 & exit /b 0')
    Assert-Equal 0 $run.Code 'the exit code'
    if (@($run.Lines | Where-Object { $_.Trim() -eq 'to-stderr' }).Count -ne 1 -or @($run.Lines | Where-Object { $_.Trim() -eq 'to-stdout' }).Count -ne 1) { throw "the lines: $($run.Lines -join ' | ')" }
    $run = Invoke-KitNative (Join-Path $env:SystemRoot 'System32\cmd.exe') @('/d', '/c', 'echo refused 1>&2 & exit /b 3')
    Assert-Equal 3 $run.Code 'a failing exit code'
    if (-not $run.Text.Contains('refused')) { throw "the text: $($run.Text)" }
}

# ---- the steps that touch the user's profile and HKCU (e38-1) ----

function New-FakeProcess([int]$id, [int]$parent, [string]$name, [datetime]$created) {
    return [pscustomobject]@{ Id = $id; Parent = $parent; Name = $name; Created = $created }
}

# The tree of a step started from Claude's shell: claude.exe (the app's own process, with the
# package identity) -> claude.exe (no identity, like the shell's host) -> cmd.exe -> powershell.exe
# (the step); and one started by a double-click: explorer.exe -> cmd.exe -> powershell.exe.
function New-FakeTree {
    $t0 = [datetime]'2026-12-16T08:00:00'
    $table = @{}
    foreach ($p in @(
        (New-FakeProcess 100 4 'claude.exe' $t0),
        (New-FakeProcess 110 100 'claude.exe' $t0.AddMinutes(1)),
        (New-FakeProcess 120 110 'cmd.exe' $t0.AddMinutes(2)),
        (New-FakeProcess 130 120 'powershell.exe' $t0.AddMinutes(3)),
        (New-FakeProcess 200 9999 'explorer.exe' $t0),
        (New-FakeProcess 210 200 'cmd.exe' $t0.AddMinutes(2)),
        (New-FakeProcess 220 210 'powershell.exe' $t0.AddMinutes(3))
    )) { $table[$p.Id] = $p }
    return $table
}
$script:fakePackages = @{ 100 = 'Claude_19.0.0.0_x64__pzs8sxrjxfjjc' }
$script:fakePackageOf = { param([int]$id) if ($script:fakePackages.ContainsKey($id)) { return $script:fakePackages[$id] } else { return '' } }

Test-Case 'a step started from Claude''s shell finds the app package above it, though the shell reports none' {
    $table = New-FakeTree
    # The shell's own processes answer '' (no identity); only claude.exe 100 has one.
    $found = Find-KitPackagedAncestor $table 130 $script:fakePackageOf
    if ($null -eq $found) { throw 'the package above the step was not found' }
    Assert-Equal 100 $found.Id 'the process with the identity'
    Assert-Equal 'claude.exe' $found.Name 'its name'
    Assert-Equal 'Claude_19.0.0.0_x64__pzs8sxrjxfjjc' $found.Package 'its package'
    # A process with an identity of its own counts, too.
    Assert-Equal 100 (Find-KitPackagedAncestor $table 100 $script:fakePackageOf).Id 'the process itself'
}

Test-Case 'a step started by a double-click, explorer.exe or WMI finds no package above it, and its chain ends at a root' {
    $table = New-FakeTree
    if ($null -ne (Find-KitPackagedAncestor $table 220 $script:fakePackageOf)) { throw 'a double-clicked step was taken for one inside the package' }
    # The parent of explorer.exe is gone (its id is not in the table): the walk ends there.
    if ($null -ne (Find-KitPackagedAncestor $table 200 $script:fakePackageOf)) { throw 'explorer.exe' }
    $t0 = [datetime]'2026-12-16T08:00:00'
    # Through WMI: ... -> WmiPrvSE.exe -> svchost.exe -> services.exe -> wininit.exe, whose parent has ended
    # (the chain read on this computer, 2026-12-16).
    $wmi = @{}
    foreach ($p in @(
        (New-FakeProcess 300 9999 'wininit.exe' $t0), (New-FakeProcess 310 300 'services.exe' $t0), (New-FakeProcess 320 310 'svchost.exe' $t0),
        (New-FakeProcess 330 320 'WmiPrvSE.exe' $t0.AddMinutes(1)), (New-FakeProcess 340 330 'cmd.exe' $t0.AddMinutes(2)), (New-FakeProcess 350 340 'powershell.exe' $t0.AddMinutes(3))
    )) { $wmi[$p.Id] = $p }
    if ($null -ne (Find-KitPackagedAncestor $wmi 350 $script:fakePackageOf)) { throw 'a step started through WMI was not taken for one outside the package' }
    # Through explorer.exe "<file>.cmd": a second explorer.exe, the COM factory, hangs under svchost.exe.
    $factory = @{}
    foreach ($p in @(
        (New-FakeProcess 400 9999 'wininit.exe' $t0), (New-FakeProcess 410 400 'services.exe' $t0), (New-FakeProcess 420 410 'svchost.exe' $t0),
        (New-FakeProcess 430 420 'explorer.exe' $t0.AddMinutes(1)), (New-FakeProcess 440 430 'cmd.exe' $t0.AddMinutes(2)), (New-FakeProcess 450 440 'powershell.exe' $t0.AddMinutes(3))
    )) { $factory[$p.Id] = $p }
    if ($null -ne (Find-KitPackagedAncestor $factory 450 $script:fakePackageOf)) { throw 'a step started by explorer.exe "<file>" was not taken for one outside the package' }
    # An explorer.exe whose parent id belongs to a younger process (its real parent has ended) is the root.
    $reused = @{
        100 = (New-FakeProcess 100 4 'claude.exe' ([datetime]'2026-12-16T08:30:00'))
        200 = (New-FakeProcess 200 100 'explorer.exe' $t0)
        210 = (New-FakeProcess 210 200 'cmd.exe' $t0.AddMinutes(2))
        220 = (New-FakeProcess 220 210 'powershell.exe' $t0.AddMinutes(3))
    }
    if ($null -ne (Find-KitPackagedAncestor $reused 220 $script:fakePackageOf)) { throw 'a reused process id was followed up to the package' }
    # A root's package need not be readable: it cannot have one.
    if ($null -ne (Find-KitPackagedAncestor $table 220 { param([int]$id) if ($id -eq 200) { $null } else { '' } })) { throw 'an unreadable explorer.exe stopped the walk' }
}

Test-Case 'a step whose chain of parents breaks short of a root, or cannot be read, is not taken for one outside the package' {
    $t0 = [datetime]'2026-12-16T08:00:00'
    # A launcher inside the package started the step and ended: its child's parent id is not running.
    $orphan = @{ 510 = (New-FakeProcess 510 500 'cmd.exe' $t0); 520 = (New-FakeProcess 520 510 'powershell.exe' $t0.AddMinutes(1)) }
    $found = Find-KitPackagedAncestor $orphan 520 $script:fakePackageOf
    if ($null -eq $found) { throw 'an orphaned step was taken for one outside the package' }
    Assert-Equal 510 $found.Id 'the process the walk stopped at'
    Assert-Equal 'cmd.exe' $found.Name 'its name'
    if ($found.Package) { throw 'an orphan has no package' }
    if (-not ([string]$found.Unknown).Contains('process 500) is not running')) { throw "the reason: $($found.Unknown)" }
    # The parent id went to a younger process: the chain is broken, not followed, and not trusted.
    $table = New-FakeTree
    $table[210] = New-FakeProcess 210 100 'cmd.exe' ([datetime]'2026-12-16T09:00:00')
    $table[220] = New-FakeProcess 220 210 'powershell.exe' ([datetime]'2026-12-16T08:03:00')
    $found = Find-KitPackagedAncestor $table 220 $script:fakePackageOf
    if ($null -eq $found -or $found.Package) { throw 'a reused process id gave no stop, or a package' }
    Assert-Equal 220 $found.Id 'the process the walk stopped at'
    if (-not ([string]$found.Unknown).Contains('started after it')) { throw "the reason: $($found.Unknown)" }
    # A loop in the table.
    $loop = @{ 1 = (New-FakeProcess 1 2 'a.exe' $t0); 2 = (New-FakeProcess 2 1 'b.exe' $t0) }
    $found = Find-KitPackagedAncestor $loop 1 { param([int]$id) '' }
    if ($null -eq $found -or $found.Package -or -not ([string]$found.Unknown).Contains('loops')) { throw 'a loop was trusted' }
    # More than 64 parents, none of them a root.
    $long = @{}
    for ($i = 0; $i -lt 70; $i++) { $long[1000 + $i] = (New-FakeProcess (1000 + $i) (1001 + $i) 'cmd.exe' $t0) }
    $found = Find-KitPackagedAncestor $long 1000 { param([int]$id) '' }
    if ($null -eq $found -or $found.Package -or -not ([string]$found.Unknown).Contains('more than 64')) { throw 'a chain of more than 64 parents was trusted' }
    # A process that is not in the table at all.
    $found = Find-KitPackagedAncestor @{} 7 { param([int]$id) '' }
    if ($null -eq $found -or $found.Package -or -not $found.Unknown) { throw 'a start outside the table was trusted' }
    # A process whose package cannot be read is not guessed at.
    $found = Find-KitPackagedAncestor (New-FakeTree) 220 { param([int]$id) if ($id -eq 210) { $null } else { '' } }
    if ($null -eq $found -or $found.Package) { throw 'an unreadable package was taken for none' }
    Assert-Equal 210 $found.Id 'the process that could not be read'
    if (-not ([string]$found.Unknown).Contains('could not be read')) { throw "the reason: $($found.Unknown)" }
    # A package found above wins over everything else.
    $found = Find-KitPackagedAncestor (New-FakeTree) 130 $script:fakePackageOf
    Assert-Equal 'Claude_19.0.0.0_x64__pzs8sxrjxfjjc' $found.Package 'the package above the shell'
}

Test-Case 'what stops a step inside the package says where, why and how to start it instead' {
    Assert-Equal '' (Get-KitPackageProblem $null) 'no package above'
    $found = Find-KitPackagedAncestor (New-FakeTree) 130 $script:fakePackageOf
    $problem = Get-KitPackageProblem $found
    foreach ($part in @('Claude_19.0.0.0_x64__pzs8sxrjxfjjc', 'claude.exe', 'process 100', 'private copy', 'double-click in Explorer', 'explorer.exe', 'WMI')) {
        if (-not $problem.Contains($part)) { throw "the message lacks '$part': $problem" }
    }
    if ($problem -cmatch '[^\x20-\x7e]') { throw 'the message is not plain ASCII' }
    # A step that cannot tell says so, where the chain broke, and how to start it instead.
    $orphan = Find-KitPackagedAncestor @{ 510 = (New-FakeProcess 510 500 'cmd.exe' ([datetime]'2026-12-16T08:00:00')) } 510 $script:fakePackageOf
    $problem = Get-KitPackageProblem $orphan
    foreach ($part in @('cannot tell', 'cmd.exe', 'process 510', 'process 500) is not running', 'private copy', 'double-click in Explorer', 'explorer.exe', 'WMI')) {
        if (-not $problem.Contains($part)) { throw "the message lacks '$part': $problem" }
    }
    if ($problem.Contains('was started from inside the app package')) { throw 'a step that cannot tell claims to know' }
    if ($problem -cmatch '[^\x20-\x7e]') { throw 'the message is not plain ASCII' }
}

Test-Case 'the walk runs on this computer: this process is readable, and an answer names a package' {
    # Reads only; the answer depends on where the test runs (under the Claude app's shell it is
    # that app's process), so only its form is held.
    $self = Read-KitProcessPackage $PID
    if ($null -eq $self) { throw 'this process''s own package identity could not be read' }
    $found = Get-KitPackagedAncestorOfThisProcess
    if ($null -ne $found) {
        # Either a process with a package, or a chain that breaks where it cannot be told.
        if ($found.Id -le 0 -or -not $found.Name) { throw "an ancestor without an id or a name: $($found | Out-String)" }
        if (-not $found.Package -and -not $found.Unknown) { throw "an answer with neither a package nor a reason: $($found | Out-String)" }
        if (-not (Get-KitPackageProblem $found)) { throw 'an ancestor gave no problem' }
    } elseif (Get-KitPackageProblem $found) {
        throw 'no ancestor, yet a problem'
    }
}

Test-Case 'the profile steps are the kit''s steps, each checked by Assert-KitProtected, and the header says so' {
    # The steps that read or write the profile or HKCU, start CrossFX, or run the setup program's
    # uninstaller (it deletes CrossFX's HKCU values and its files in %LOCALAPPDATA%).
    foreach ($step in @('B3-backup-fxsound', 'D2-restore-fxsound-data', 'D8-check', 'C1-start-crossfx', 'C4-first-start', 'A1-setup-uninstall', 'C3-setup-uninstall')) {
        if ($KitProfileSteps -notcontains $step) { throw "$step reads or writes the profile and is not in `$KitProfileSteps" }
    }
    # The Russian checklist's table starts each of them by a double-click ("dvojnoj schelchok").
    $double = -join ([char[]](0x434, 0x432, 0x43e, 0x439, 0x43d, 0x43e, 0x439, 0x20, 0x449, 0x435, 0x43b, 0x447, 0x43e, 0x43a))
    $checklist = [System.IO.File]::ReadAllText((Join-Path $kitDir 'checklist-ru.md'), [System.Text.Encoding]::UTF8)
    foreach ($step in $KitProfileSteps) {
        $rows = @($checklist -split "`n" | Where-Object { $_.StartsWith('| ') -and $_.Contains("``$step.cmd``") })
        if ($rows.Count -eq 0) { throw "checklist-ru.md's table has no row for $step" }
        foreach ($row in $rows) {
            if (($row -split '\|')[3].Trim() -ne $double) { throw "checklist-ru.md does not start $step by a double-click: $row" }
        }
    }
    $text = [System.IO.File]::ReadAllText((Join-Path $kitDir 'kit-step.ps1'))
    $header = $text.Substring(0, $text.IndexOf('#>'))
    $function = $text.Substring($text.IndexOf('function Assert-KitProtected'))
    $function = $function.Substring(0, $function.IndexOf("`nfunction ", 10))
    if (-not $function.Contains('$KitProfileSteps -contains $Step') -or -not $function.Contains('Get-KitPackageProblem')) { throw 'Assert-KitProtected does not stop a profile step inside a package' }
    foreach ($step in $KitProfileSteps) {
        if (-not $KitSteps.Contains($step)) { throw "$step is no step of the kit" }
        if (-not $header.Contains($step)) { throw "kit-step.ps1's header does not name $step" }
        $line = @($text -split "`n" | Where-Object { $_.TrimStart().StartsWith("'$step'") -and $_.Contains('{ Assert-KitProtected') })
        if ($line.Count -ne 1) { throw "$step is not dispatched through Assert-KitProtected" }
    }
    if (-not $header.Contains('MSIX')) { throw 'the header does not say why' }
}

# ---- kit-step.ps1 outside the protected folder ----

Test-Case 'a step refuses to run outside the protected folder, with its last line and exit code 1' {
    if (Test-Path -LiteralPath $KitChecksRoot) { throw "$KitChecksRoot exists on this computer; this case does not run here" }
    $copy = Join-Path $WorkDir 'not-protected'
    [void](New-Item -ItemType Directory -Path $copy)
    foreach ($name in @('kit-common.ps1', 'kit-step.ps1', '00-precheck.cmd')) { Copy-Item -LiteralPath (Join-Path $kitDir $name) -Destination $copy }
    $powershell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'
    foreach ($step in @('00-precheck', 'B6-delete-leftover', 'not-a-step')) {
        $output = & $powershell -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File (Join-Path $copy 'kit-step.ps1') -Step $step 2>&1 | ForEach-Object { "$_" }
        $code = $LASTEXITCODE
        Assert-Equal 1 $code "$step's exit code"
        $last = @($output)[-1]
        if (-not $last.StartsWith("${step}: STOPPED - ")) { throw "$step's last line: $last" }
        $part = if ($step -eq 'not-a-step') { 'no step is named' } else { 'runs only from' }
        if (-not $last.Contains($part)) { throw "$step's reason: $last" }
        if ($step -ne 'not-a-step') {
            $json = [System.IO.File]::ReadAllText((Join-Path $copy "$step.json")) | ConvertFrom-Json
            Assert-Equal 'stopped' $json.result "$step's result"
        }
    }
    if (Test-Path -LiteralPath $KitChecksRoot) { throw "a refused step made $KitChecksRoot" }
}

Write-Output ''
Write-Output "$($script:passed) passed, $($script:failures.Count) failed"
if ($script:failures.Count -gt 0) { exit 1 }
exit 0
