<#
.SYNOPSIS
    T-R9 on local fixtures: runs packaging\windows\check-fxvad-drift.ps1 against made-up answers of
    GitHub's API and checks that it finds what it must and nothing else (driver design rev 3,
    section 2.10; rev 2 sections 2.10 and 6.4).

.DESCRIPTION
    The answers are JSON files this script writes in -WorkDir, one per API call, shaped as GitHub
    answers them (a folder listing, a tag's ref, an annotated tag object, a tag list, a blob). The
    pins they agree with are copies of the repository's manifest.toml and drift.toml, so the files
    as committed are what the "no drift" case reads; the copies make them fixtures, which the
    check accepts with -ApiFixtureDir. The INF "blobs" are made-up text. Every run sets
    CROSSFX_FXVAD_NO_NETWORK=1, so even a broken refusal cannot reach the network.

    crates/crossfx-app/tests/fxvad_drift.rs runs this script in the Windows test suite. Exit code 0
    when every case passed, 1 otherwise. ASCII only (Windows PowerShell 5.1).
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$WorkDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$check = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\check-fxvad-drift.ps1')).Path
$repoManifest = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot 'manifest.toml')).Path
$repoWatch = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot 'drift.toml')).Path
$WorkDir = [System.IO.Path]::GetFullPath($WorkDir)
if (Test-Path -LiteralPath $WorkDir) { Remove-Item -LiteralPath $WorkDir -Recurse -Force }
[void](New-Item -ItemType Directory -Path $WorkDir)
$script:failures = New-Object System.Collections.ArrayList
$script:passed = 0
$powershell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'

$manifest = Join-Path $WorkDir 'manifest.toml'
$watch = Join-Path $WorkDir 'drift.toml'
Copy-Item -LiteralPath $repoManifest -Destination $manifest
Copy-Item -LiteralPath $repoWatch -Destination $watch

# ---- the pins, read from the copies (one key = value per line) ----

function Read-Entries([string]$path, [string]$array) {
    $entries = New-Object System.Collections.ArrayList
    $current = $null
    $tables = @{}
    $table = $null
    foreach ($line in [System.IO.File]::ReadAllLines($path)) {
        $t = $line.Trim()
        if ($t -match '^\[\[([A-Za-z0-9_]+)\]\]') {
            $current = if ($Matches[1] -eq $array) { @{} } else { $null }
            if ($null -ne $current) { [void]$entries.Add($current) }
            $table = $null
        } elseif ($t -match '^\[([A-Za-z0-9_]+)\]') {
            $current = $null
            $table = @{}
            $tables[$Matches[1]] = $table
        } elseif ($t -match '^([A-Za-z0-9_]+)\s*=\s*"([^"]*)"') {
            if ($null -ne $current) { $current[$Matches[1]] = $Matches[2] } elseif ($null -ne $table) { $table[$Matches[1]] = $Matches[2] }
        } elseif ($t -match '^([A-Za-z0-9_]+)\s*=\s*([0-9]+)') {
            if ($null -ne $current) { $current[$Matches[1]] = [long]$Matches[2] }
        }
    }
    return @{ Entries = @($entries); Tables = $tables }
}

$m = Read-Entries $manifest 'file'
$w = Read-Entries $watch 'watch'
$packageCommit = $m.Tables['package']['commit']
$packageTag = $m.Tables['package']['tag']
$sourceCommit = $m.Tables['source']['commit']
$sourceTag = $m.Tables['source']['tag']
$pinned = @($m.Entries | Where-Object { $_['from'] -eq 'package' }) + @($w.Entries)
$x64 = 'Installer/Drivers/Version14/win10/x64'
$arm64 = 'Installer/Drivers/Version14/win10/arm64'

# ---- the API's answers ----

function Get-FixtureName([string]$endpoint) {
    return (($endpoint -replace '[^A-Za-z0-9._-]', '_') + '.json')
}

function New-State {
    $listing = @{}
    foreach ($folder in @($x64, $arm64)) { $listing[$folder] = New-Object System.Collections.ArrayList }
    foreach ($p in $pinned) {
        $folder = $p['path'].Substring(0, $p['path'].LastIndexOf('/'))
        [void]$listing[$folder].Add([ordered]@{
                name = $p['path'].Substring($p['path'].LastIndexOf('/') + 1); path = $p['path']
                sha = $p['git_blob']; size = $p['size']; type = 'file'
            })
    }
    return @{
        Listing = $listing
        Refs = [ordered]@{
            "repos/fxsound2/fxsound-app/git/ref/tags/$packageTag" = @{ type = 'commit'; sha = $packageCommit }
            "repos/fxsound2/fxsound-driver/git/ref/tags/$sourceTag" = @{ type = 'commit'; sha = $sourceCommit }
            'repos/fxsound2/fxsound-driver/git/ref/tags/latest' = @{ type = 'commit'; sha = $sourceCommit }
        }
        TagObjects = @{}
        Tags = New-Object System.Collections.ArrayList (, @(
                [ordered]@{ name = 'latest'; commit = @{ sha = $sourceCommit } },
                [ordered]@{ name = $sourceTag; commit = @{ sha = $sourceCommit } },
                [ordered]@{ name = 'v14.0.0.0'; commit = @{ sha = ('1' * 40) } }
            ))
        Blobs = @{}
    }
}

function Write-Json([string]$dir, [string]$endpoint, $value) {
    $text = ConvertTo-Json -InputObject $value -Depth 6
    [System.IO.File]::WriteAllText((Join-Path $dir (Get-FixtureName $endpoint)), $text, (New-Object System.Text.UTF8Encoding $false))
}

function Write-State([string]$name, $state) {
    $dir = Join-Path $WorkDir "api-$name"
    [void](New-Item -ItemType Directory -Path $dir -Force)
    foreach ($folder in $state.Listing.Keys) {
        Write-Json $dir "repos/fxsound2/fxsound-app/contents/${folder}?ref=main" ([object[]]$state.Listing[$folder].ToArray())
    }
    foreach ($endpoint in $state.Refs.Keys) {
        $o = $state.Refs[$endpoint]
        Write-Json $dir $endpoint ([ordered]@{ ref = ($endpoint -replace '^.*/git/ref/', 'refs/'); object = [ordered]@{ sha = $o.sha; type = $o.type } })
    }
    foreach ($sha in $state.TagObjects.Keys) {
        Write-Json $dir "repos/fxsound2/fxsound-driver/git/tags/$sha" ([ordered]@{ sha = $sha; object = $state.TagObjects[$sha] })
    }
    Write-Json $dir 'repos/fxsound2/fxsound-driver/tags?per_page=100' ([object[]]$state.Tags.ToArray())
    foreach ($sha in $state.Blobs.Keys) {
        $b64 = [System.Convert]::ToBase64String([byte[]]$state.Blobs[$sha])
        # GitHub wraps the base64 at 60 columns.
        $wrapped = ($b64 -split '(.{60})' | Where-Object { $_ -ne '' }) -join "`n"
        Write-Json $dir "repos/fxsound2/fxsound-app/git/blobs/$sha" ([ordered]@{ sha = $sha; encoding = 'base64'; content = $wrapped })
    }
    return $dir
}

function Get-Entry($state, [string]$folder, [string]$name) {
    foreach ($e in $state.Listing[$folder]) { if ($e.name -eq $name) { return $e } }
    throw "no $name in $folder"
}

# ---- running the check ----

function Invoke-Check([string[]]$arguments, [hashtable]$vars = @{}) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $powershell
    $all = @('-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', $check) + $arguments
    $info.Arguments = ($all | ForEach-Object { if ($_ -match '[\s"]' -or $_ -eq '') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }) -join ' '
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.CreateNoWindow = $true
    $info.StandardOutputEncoding = [Console]::OutputEncoding
    $info.StandardErrorEncoding = [Console]::OutputEncoding
    foreach ($k in @('GITHUB_ACTIONS', 'GITHUB_STEP_SUMMARY', 'GH_TOKEN', 'GITHUB_TOKEN')) {
        if ($info.EnvironmentVariables.ContainsKey($k)) { $info.EnvironmentVariables.Remove($k) }
    }
    $info.EnvironmentVariables['CROSSFX_FXVAD_NO_NETWORK'] = '1'
    foreach ($k in $vars.Keys) { $info.EnvironmentVariables[$k] = $vars[$k] }
    $p = [System.Diagnostics.Process]::Start($info)
    $err = $p.StandardError.ReadToEndAsync()
    $out = $p.StandardOutput.ReadToEndAsync()
    $p.WaitForExit()
    return @{ Code = $p.ExitCode; Text = ($out.Result + $err.Result) }
}

function Invoke-Fixture([string]$name, $state, [hashtable]$vars = @{}) {
    $dir = Write-State $name $state
    return (Invoke-Check @('-Manifest', $manifest, '-Watch', $watch, '-ApiFixtureDir', $dir) $vars)
}

function Test-Case([string]$name, [scriptblock]$body) {
    try {
        & $body
        $script:passed++
        Write-Host "ok   $name"
    } catch {
        [void]$script:failures.Add("$name -- $($_.Exception.Message)")
        Write-Host "FAIL $name -- $($_.Exception.Message)"
    }
}

function Assert-Run($run, [int]$code, [string[]]$contains) {
    if ($run.Code -ne $code) { throw "exit $($run.Code), expected $code; output:`n$($run.Text)" }
    foreach ($c in $contains) {
        if ($run.Text.IndexOf($c, [System.StringComparison]::Ordinal) -lt 0) { throw "the output lacks '$c'; output:`n$($run.Text)" }
    }
}

function Assert-Lacks($run, [string]$text) {
    if ($run.Text.IndexOf($text, [System.StringComparison]::Ordinal) -ge 0) { throw "the output has '$text'; output:`n$($run.Text)" }
}

function Get-DriftCount($run) {
    return ([regex]::Matches($run.Text, '(?m)^DRIFT: ')).Count
}

# ---- the cases ----

Test-Case 'no drift: the API agrees with manifest.toml and drift.toml as committed' {
    $run = Invoke-Fixture 'good' (New-State)
    Assert-Run $run 0 @('no drift')
    Assert-Lacks $run 'DRIFT'
}

Test-Case 'no drift: the job summary gets the report' {
    $summary = Join-Path $WorkDir 'summary.md'
    $run = Invoke-Fixture 'summary' (New-State) @{ GITHUB_STEP_SUMMARY = $summary }
    Assert-Run $run 0 @('no drift')
    $text = [System.IO.File]::ReadAllText($summary)
    if ($text -notmatch 'fxvad drift \(T-R9\)' -or $text -notmatch 'no drift') { throw "summary: $text" }
}

Test-Case 'no drift: an annotated source tag is followed to its commit' {
    $s = New-State
    $tagSha = 'a' * 40
    $s.Refs["repos/fxsound2/fxsound-driver/git/ref/tags/$sourceTag"] = @{ type = 'tag'; sha = $tagSha }
    $s.TagObjects[$tagSha] = [ordered]@{ sha = $sourceCommit; type = 'commit' }
    Assert-Run (Invoke-Fixture 'annotated' $s) 0 @('no drift')
}

Test-Case 'drift: another blob of the bundled fxvad.sys' {
    $s = New-State
    (Get-Entry $s $x64 'fxvad.sys').sha = 'b' * 40
    $run = Invoke-Fixture 'sys' $s
    Assert-Run $run 1 @("DRIFT: $x64 at main: $x64/fxvad.sys is blob $('b' * 40)", 'manifest.toml pins blob 8c44e42b')
    if ((Get-DriftCount $run) -ne 1) { throw "expected one finding:`n$($run.Text)" }
}

Test-Case 'drift: another size of the catalog' {
    $s = New-State
    (Get-Entry $s $x64 'fxvadntamd64.cat').size = 10591
    Assert-Run (Invoke-Fixture 'cat-size' $s) 1 @('fxvadntamd64.cat is blob', 'size 10591')
}

Test-Case 'drift: a new file beside the x64 package' {
    $s = New-State
    [void]$s.Listing[$x64].Add([ordered]@{ name = 'fxvad.pdb'; path = "$x64/fxvad.pdb"; sha = ('c' * 40); size = 1000; type = 'file' })
    Assert-Run (Invoke-Fixture 'new-file' $s) 1 @("$x64/fxvad.pdb (size 1000, blob $('c' * 40)) is new")
}

Test-Case 'drift: a sub-folder in a watched folder' {
    $s = New-State
    [void]$s.Listing[$arm64].Add([ordered]@{ name = 'old'; path = "$arm64/old"; sha = ('d' * 40); size = 0; type = 'dir' })
    Assert-Run (Invoke-Fixture 'dir' $s) 1 @("$arm64/old is a dir, which nothing pins")
}

Test-Case 'drift: a pinned ARM64 file is gone' {
    $s = New-State
    $keep = @($s.Listing[$arm64] | Where-Object { $_.name -ne 'fxvadntarm64.cat' })
    $s.Listing[$arm64] = New-Object System.Collections.ArrayList (, $keep)
    Assert-Run (Invoke-Fixture 'gone' $s) 1 @("$arm64/fxvadntarm64.cat, which drift.toml pins, is gone")
}

Test-Case 'drift: FxSound''s device tool beside the package changed' {
    $s = New-State
    (Get-Entry $s $x64 'fxdevcon64.exe').sha = 'e' * 40
    Assert-Run (Invoke-Fixture 'devcon' $s) 1 @('fxdevcon64.exe is blob', 'drift.toml pins blob df5dfb52')
}

Test-Case 'drift: FxSound''s ARM64 device tool beside the ARM64 package changed' {
    $s = New-State
    (Get-Entry $s $arm64 'fxdevcon64.exe').sha = 'e' * 40
    Assert-Run (Invoke-Fixture 'devcon-arm64' $s) 1 @('fxdevcon64.exe is blob', 'drift.toml pins blob edbf2587')
}

Test-Case 'drift: a new x64 INF stored with CR is flagged (section 2.10)' {
    $s = New-State
    $sha = 'f' * 40
    (Get-Entry $s $x64 'fxvad.inf').sha = $sha
    $s.Blobs[$sha] = [System.Text.Encoding]::ASCII.GetBytes("[Version]`r`nSignature=`"`$WINDOWS NT`$`"`r`n")
    $run = Invoke-Fixture 'inf-cr' $s
    Assert-Run $run 1 @("$x64/fxvad.inf is blob $sha", "$x64/fxvad.inf at main holds CR bytes")
    if ((Get-DriftCount $run) -ne 2) { throw "expected two findings:`n$($run.Text)" }
}

Test-Case 'drift: a new x64 INF with LF only gets the first-pin note' {
    $s = New-State
    $sha = '9' * 40
    (Get-Entry $s $x64 'fxvad.inf').sha = $sha
    $s.Blobs[$sha] = [System.Text.Encoding]::ASCII.GetBytes("[Version]`nSignature=`"`$WINDOWS NT`$`"`n")
    $run = Invoke-Fixture 'inf-lf' $s
    Assert-Run $run 1 @("$x64/fxvad.inf is blob $sha", 'stored with LF only', 're-derives placed_size and placed_sha256')
    Assert-Lacks $run 'holds CR'
}

Test-Case 'drift: the package tag moved' {
    $s = New-State
    $s.Refs["repos/fxsound2/fxsound-app/git/ref/tags/$packageTag"] = @{ type = 'commit'; sha = ('2' * 40) }
    Assert-Run (Invoke-Fixture 'package-tag' $s) 1 @("fxsound2/fxsound-app tag $packageTag is commit $('2' * 40) now, not the pinned $packageCommit")
}

Test-Case 'drift: the source tag moved' {
    $s = New-State
    $s.Refs["repos/fxsound2/fxsound-driver/git/ref/tags/$sourceTag"] = @{ type = 'commit'; sha = ('3' * 40) }
    Assert-Run (Invoke-Fixture 'source-tag' $s) 1 @("fxsound2/fxsound-driver tag $sourceTag is commit $('3' * 40) now")
}

Test-Case 'drift: the moving tag left the pinned commit' {
    $s = New-State
    $s.Refs['repos/fxsound2/fxsound-driver/git/ref/tags/latest'] = @{ type = 'commit'; sha = ('4' * 40) }
    Assert-Run (Invoke-Fixture 'latest' $s) 1 @("fxsound2/fxsound-driver tag latest is commit $('4' * 40) now", 'section 2.11')
}

Test-Case 'drift: a tag of a higher version in the source repository' {
    $s = New-State
    [void]$s.Tags.Add([ordered]@{ name = 'v14.2.0.0'; commit = @{ sha = ('5' * 40) } })
    Assert-Run (Invoke-Fixture 'newer' $s) 1 @("fxsound2/fxsound-driver has tag v14.2.0.0 (commit $('5' * 40)), a higher version than the pinned $sourceTag")
}

Test-Case 'no drift: older and non-version tags are not findings' {
    $s = New-State
    [void]$s.Tags.Add([ordered]@{ name = 'v13.9'; commit = @{ sha = ('6' * 40) } })
    [void]$s.Tags.Add([ordered]@{ name = 'arm64-preview'; commit = @{ sha = ('7' * 40) } })
    Assert-Run (Invoke-Fixture 'older' $s) 0 @('no drift')
}

Test-Case 'a read that fails fails the check' {
    $s = New-State
    $s.Refs.Remove('repos/fxsound2/fxsound-driver/git/ref/tags/latest')
    $run = Invoke-Fixture 'missing' $s
    if ($run.Code -eq 0) { throw "exit 0:`n$($run.Text)" }
    if ($run.Text -notmatch 'git/ref/tags/latest failed') { throw "no error named the read:`n$($run.Text)" }
}

Test-Case 'refused: the API from files with the repository''s own manifest' {
    $dir = Write-State 'refuse' (New-State)
    $run = Invoke-Check @('-ApiFixtureDir', $dir)
    Assert-Run $run 1 @('only with a fixture -Manifest')
    $run = Invoke-Check @('-Manifest', $manifest, '-ApiFixtureDir', $dir)
    Assert-Run $run 1 @('only with a fixture -Manifest')
}

Test-Case 'refused: the network outside CI without -AllowNetwork' {
    $run = Invoke-Check @() @{ CROSSFX_FXVAD_NO_NETWORK = '0' }
    Assert-Run $run 1 @('reads GitHub only with -AllowNetwork')
}

Test-Case 'refused: the network with CROSSFX_FXVAD_NO_NETWORK=1, in CI too' {
    $run = Invoke-Check @('-AllowNetwork')
    Assert-Run $run 1 @('CROSSFX_FXVAD_NO_NETWORK=1: no network read')
    $run = Invoke-Check @() @{ GITHUB_ACTIONS = 'true' }
    Assert-Run $run 1 @('CROSSFX_FXVAD_NO_NETWORK=1: no network read')
}

Test-Case 'refused: drift.toml may not repeat a manifest pin' {
    $bad = Join-Path $WorkDir 'drift-dup.toml'
    $text = [System.IO.File]::ReadAllText($watch) + "`n[[watch]]`npath = `"$x64/fxvad.sys`"`nsize = 1`ngit_blob = `"$('0' * 40)`"`n"
    [System.IO.File]::WriteAllText($bad, $text)
    $dir = Write-State 'dup' (New-State)
    $run = Invoke-Check @('-Manifest', $manifest, '-Watch', $bad, '-ApiFixtureDir', $dir)
    Assert-Run $run 1 @('which manifest.toml pins already')
}

Test-Case 'refused: a pinned file whose folder is not watched' {
    $bad = Join-Path $WorkDir 'drift-folder.toml'
    $text = [System.IO.File]::ReadAllText($watch) -replace '(?m)^\[\[folder\]\]\r?\npath = "Installer/Drivers/Version14/win10/arm64"\r?\n', ''
    [System.IO.File]::WriteAllText($bad, $text)
    $dir = Write-State 'folder' (New-State)
    $run = Invoke-Check @('-Manifest', $manifest, '-Watch', $bad, '-ApiFixtureDir', $dir)
    Assert-Run $run 1 @('is pinned, but its folder')
}

Write-Host ''
Write-Host "$($script:passed) passed, $($script:failures.Count) failed"
if ($script:failures.Count -gt 0) {
    foreach ($f in $script:failures) { Write-Host "FAILED: $f" }
    exit 1
}
exit 0
