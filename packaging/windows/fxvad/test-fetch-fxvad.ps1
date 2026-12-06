<#
.SYNOPSIS
    T-B1 on local fixtures: runs packaging\windows\fetch-fxvad.ps1 against a made-up driver
    package and a made-up source repository and checks that every step passes what it must and
    fails what it must (driver design rev 3, sections 2.4 and 7.3, D27).

.DESCRIPTION
    Nothing here is FxSound LLC's: the "INF", the "driver", the "catalog" and the "licences" are
    bytes this script makes up in -WorkDir, in two throw-away git repositories, beside a fixture
    manifest with their sizes, blobs and hashes. The signature checks are replaced through
    -TestHooks (a fake Authenticode result and a fake `signtool verify /c` that holds a file to be
    a member when the fake catalog names its SHA-256), and a few cases run a real child process as
    signtool. Every fetch runs with CROSSFX_FXVAD_NO_NETWORK=1, so even a broken refusal cannot
    reach the network; the cases that use the repository's own manifest only check that it is
    refused before anything is read.

    crates/crossfx-app/tests/fxvad_fetch.rs runs this script in the Windows test suite. Exit code
    0 when every case passed, 1 otherwise. ASCII only (Windows PowerShell 5.1).
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$WorkDir
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$fetch = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\fetch-fxvad.ps1')).Path
$WorkDir = [System.IO.Path]::GetFullPath($WorkDir)
if (Test-Path -LiteralPath $WorkDir) { Remove-Item -LiteralPath $WorkDir -Recurse -Force }
[void](New-Item -ItemType Directory -Path $WorkDir)
$script:failures = New-Object System.Collections.ArrayList
$script:passed = 0
$latin1 = [System.Text.Encoding]::GetEncoding(28591)

function Get-Sha256Hex([byte[]]$bytes) {
    $h = [System.Security.Cryptography.SHA256]::Create()
    try { return (-join ($h.ComputeHash($bytes) | ForEach-Object { $_.ToString('x2') })) } finally { $h.Dispose() }
}

function Get-Sha256Raw([byte[]]$bytes) {
    $h = [System.Security.Cryptography.SHA256]::Create()
    try { return , $h.ComputeHash($bytes) } finally { $h.Dispose() }
}

function Join-Bytes([object[]]$parts) {
    $list = New-Object System.Collections.Generic.List[byte]
    foreach ($p in $parts) {
        if ($p -is [string]) { $list.AddRange([System.Text.Encoding]::ASCII.GetBytes($p)) } else { $list.AddRange([byte[]]$p) }
    }
    return , $list.ToArray()
}

# What `git hash-object --no-filters` prints for these bytes.
function Get-GitBlobIdOf([byte[]]$bytes) {
    $header = [System.Text.Encoding]::ASCII.GetBytes("blob $($bytes.Length)`0")
    $h = [System.Security.Cryptography.SHA1]::Create()
    try { return (-join ($h.ComputeHash((Join-Bytes @($header, $bytes))) | ForEach-Object { $_.ToString('x2') })) } finally { $h.Dispose() }
}

# ---- git, isolated from the user's configuration for the fixtures it makes ----

$gitExe = (Get-Command git -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
$emptyConfig = Join-Path $WorkDir 'empty.gitconfig'
[System.IO.File]::WriteAllText($emptyConfig, '')

function Invoke-FixtureGit([string]$dir, [string[]]$arguments) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $gitExe
    $info.Arguments = (@('-C', $dir) + $arguments | ForEach-Object { if ($_ -match '[\s"]') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }) -join ' '
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.CreateNoWindow = $true
    $vars = @{
        GIT_CONFIG_GLOBAL = $emptyConfig; GIT_CONFIG_NOSYSTEM = '1'
        GIT_AUTHOR_NAME = 'CrossFX fixture'; GIT_AUTHOR_EMAIL = 'fixture@invalid'
        GIT_COMMITTER_NAME = 'CrossFX fixture'; GIT_COMMITTER_EMAIL = 'fixture@invalid'
        GIT_AUTHOR_DATE = '2021-03-17T12:00:00Z'; GIT_COMMITTER_DATE = '2021-03-17T12:00:00Z'
    }
    foreach ($k in $vars.Keys) { $info.EnvironmentVariables[$k] = $vars[$k] }
    $p = [System.Diagnostics.Process]::Start($info)
    $err = $p.StandardError.ReadToEndAsync()
    $out = $p.StandardOutput.ReadToEnd()
    $p.WaitForExit()
    if ($p.ExitCode -ne 0) { throw "git $($arguments -join ' ') in $dir failed: $($err.Result)" }
    return $out.Trim()
}

function New-FixtureRepo([string]$dir, [hashtable]$files, [string]$tag) {
    [void](New-Item -ItemType Directory -Path $dir -Force)
    [void](Invoke-FixtureGit $dir @('init', '-q'))
    [void](Invoke-FixtureGit $dir @('config', 'core.autocrlf', 'false'))
    foreach ($name in $files.Keys) {
        $path = Join-Path $dir ($name -replace '/', '\')
        [void](New-Item -ItemType Directory -Path (Split-Path -Parent $path) -Force)
        [System.IO.File]::WriteAllBytes($path, [byte[]]$files[$name])
    }
    [void](Invoke-FixtureGit $dir @('add', '-A'))
    [void](Invoke-FixtureGit $dir @('commit', '-q', '-m', 'fixture'))
    if ($tag) { [void](Invoke-FixtureGit $dir @('tag', $tag)) }
    # A checkout here would now convert line ends; the fetch reads blobs, so it must not care.
    [void](Invoke-FixtureGit $dir @('config', 'core.autocrlf', 'true'))
    return (Invoke-FixtureGit $dir @('rev-parse', 'HEAD'))
}

function Get-BlobId([string]$dir, [string]$commit, [string]$path) {
    return (Invoke-FixtureGit $dir @('rev-parse', "$($commit):$path"))
}

# ---- the made-up package ----

$infText = @'
; A made-up INF for CrossFX's fetch-fxvad.ps1 tests. It is not FxSound LLC's file: it only has
; the shape step 5 reads.
[Version]
Signature="$WINDOWS NT$"
Class=MEDIA
ClassGUID={4d36e96c-e325-11ce-bfc1-08002be10318}
Provider=%FXMN%
DriverVer = 03/17/2021,14.1.0.0
CatalogFile.NTAMD64 = fxvadNTAMD64.cat ; the catalog
PnpLockDown=1

[Manufacturer]
%MfgName%=DFX,NTamd64,NTx86

[DFX.NTamd64]
%FXVAD_SA.DeviceDesc%=FXVAD_SA, Root\%DEV_NAME%, *%DEV_NAME%

[DFX.NTx86]
%FXVAD_SA.DeviceDesc%=FXVAD_SA, Root\%DEV_NAME%, *%DEV_NAME%

[Strings]
FXMN="FxSound"
MfgName="FxSound"
DEV_NAME="FXVAD"
FXVAD_SA.DeviceDesc="Fixture device; with a semicolon in quotes"
'@
$infUnix = (($infText -replace "`r`n", "`n") + "`n")
$infLf = [System.Text.Encoding]::ASCII.GetBytes($infUnix)
$infCrlf = [System.Text.Encoding]::ASCII.GetBytes(($infUnix -replace "`n", "`r`n"))
$sys = New-Object byte[] 4096
$sys[0] = 0x4D; $sys[1] = 0x5A
for ($i = 2; $i -lt $sys.Length; $i++) { $sys[$i] = [byte](($i * 7 + 13) % 256) }

function New-Catalog([byte[]]$inf, [byte[]]$sysBytes) {
    # Raw digest (the script's own byte search) and hex text (the fake signtool's membership).
    return (Join-Bytes @('FIXTURE CATALOG, MADE-UP BYTES', [byte[]](0, 1, 2, 3), (Get-Sha256Raw $inf),
            "`n$((Get-Sha256Hex $inf).ToUpperInvariant())`n$((Get-Sha256Hex $sysBytes).ToUpperInvariant())`n", [byte[]](255, 254, 253)))
}
$cat = New-Catalog $infCrlf $sys
$catLfOnly = New-Catalog $infLf $sys
$licence = [System.Text.Encoding]::ASCII.GetBytes("A made-up licence text for the fixture.`nSecond line.`n")
$licenceRtf = [System.Text.Encoding]::ASCII.GetBytes("{\rtf1\ansi A made-up rtf licence for the fixture.}`r`n")

$x64 = 'Installer/Drivers/Version14/win10/x64'
$attributes = [System.Text.Encoding]::ASCII.GetBytes("*.inf text eol=crlf`n* text=auto`n")

$pkgDir = Join-Path $WorkDir 'pkg-repo'
$pkgCommit = New-FixtureRepo $pkgDir @{
    '.gitattributes' = $attributes
    "$x64/fxvad.inf" = $infLf
    "$x64/fxvad.sys" = $sys
    "$x64/fxvadntamd64.cat" = $cat
} $null
$badDir = Join-Path $WorkDir 'pkg-repo-lf-catalog'
$badCommit = New-FixtureRepo $badDir @{
    "$x64/fxvad.inf" = $infLf
    "$x64/fxvad.sys" = $sys
    "$x64/fxvadntamd64.cat" = $catLfOnly
} $null
$crDir = Join-Path $WorkDir 'pkg-repo-cr'
$crCommit = New-FixtureRepo $crDir @{
    "$x64/fxvad.inf" = $infCrlf
    "$x64/fxvad.sys" = $sys
    "$x64/fxvadntamd64.cat" = $cat
} $null

$crlfSource = [System.Text.Encoding]::ASCII.GetBytes("int main(void)`r`n{`r`n    return 0;`r`n}`r`n")
$lfDoc = [System.Text.Encoding]::ASCII.GetBytes("Line one`nLine two`n")
# `text` makes git store a.c with LF; a checkout or `git archive` would give it CRLF back (eol=crlf)
# and would leave docs/ out (export-ignore). The archive must hold neither change: the tag as is.
$srcAttributes = [System.Text.Encoding]::ASCII.GetBytes("*.c text eol=crlf`ndocs/** export-ignore`nsrc/a.c export-subst`n")
$aStored = [System.Text.Encoding]::ASCII.GetBytes("int main(void)`n{`n    return 0;`n}`n")
$srcDir = Join-Path $WorkDir 'src-repo'
$srcCommit = New-FixtureRepo $srcDir @{
    '.gitattributes' = $srcAttributes
    'LICENSE' = $licence
    'license.rtf' = $licenceRtf
    'src/a.c' = $crlfSource
    'docs/b.txt' = $lfDoc
} 'v14.1.0.0'

# Folder sources: the files as the repository stores them.
$folder = Join-Path $WorkDir 'from-dir'
[void](New-Item -ItemType Directory -Path $folder)
[System.IO.File]::WriteAllBytes((Join-Path $folder 'fxvad.inf'), $infLf)
[System.IO.File]::WriteAllBytes((Join-Path $folder 'fxvad.sys'), $sys)
[System.IO.File]::WriteAllBytes((Join-Path $folder 'fxvadntamd64.cat'), $cat)
[System.IO.File]::WriteAllBytes((Join-Path $folder 'LICENSE'), $licence)
[System.IO.File]::WriteAllBytes((Join-Path $folder 'license.rtf'), $licenceRtf)
# Same size as the INF, one byte different: only the blob id can tell.
$folderBad = Join-Path $WorkDir 'from-dir-tampered'
Copy-Item -LiteralPath $folder -Destination $folderBad -Recurse
$tampered = [byte[]]$infLf.Clone()
$tampered[10] = [byte]([int][char]'X')
[System.IO.File]::WriteAllBytes((Join-Path $folderBad 'fxvad.inf'), $tampered)

# ---- the fixture manifests ----

function New-Manifest([string]$name, [hashtable]$over = @{}) {
    $v = @{
        pkgCommit = $pkgCommit; srcCommit = $srcCommit; policy = 'pa'
        infSize = $infLf.Length; infBlob = (Get-BlobId $pkgDir $pkgCommit "$x64/fxvad.inf"); infSha = (Get-Sha256Hex $infLf)
        placedSize = $infCrlf.Length; placedSha = (Get-Sha256Hex $infCrlf); placedBlob = (Get-GitBlobIdOf $infCrlf)
        driverVer = '03/17/2021,14.1.0.0'
        hardwareId = 'Root\FXVAD'; compatibleId = '*FXVAD'
        sysSize = $sys.Length; sysBlob = (Get-BlobId $pkgDir $pkgCommit "$x64/fxvad.sys"); sysSha = (Get-Sha256Hex $sys)
        catSize = $cat.Length; catBlob = (Get-BlobId $pkgDir $pkgCommit "$x64/fxvadntamd64.cat"); catSha = (Get-Sha256Hex $cat)
        licBlob = (Get-BlobId $srcDir $srcCommit 'LICENSE'); licSha = (Get-Sha256Hex $licence)
        rtfBlob = (Get-BlobId $srcDir $srcCommit 'license.rtf'); rtfSha = (Get-Sha256Hex $licenceRtf)
        extra = ''
    }
    foreach ($k in $over.Keys) { $v[$k] = $over[$k] }
    $text = @"
# A fixture manifest (packaging/windows/fxvad/test-fetch-fxvad.ps1): made-up files.
schema = 1
bundle = false
$($v.extra)
[package]
repository = "https://github.com/example/fixture-package"
tag = "v0.0.0"
commit = "$($v.pkgCommit)"

[source]
repository = "https://github.com/example/fixture-source"
tag = "v14.1.0.0"
commit = "$($v.srcCommit)"
fork = ""
archive = "fxsound-driver-v14.1.0.0-source.zip"

[verify]
signer = "Fixture Signer"
signtool_policy = "$($v.policy)"

[[file]]
role = "inf"
arch = "x64"
from = "package"
path = "$x64/fxvad.inf"
install_as = "drivers/fxvad/x64/fxvad.inf"
size = $($v.infSize)
git_blob = "$($v.infBlob)"
sha256 = "$($v.infSha)"
placed_eol = "crlf"
placed_size = $($v.placedSize)
placed_sha256 = "$($v.placedSha)"
placed_git_blob = "$($v.placedBlob)"
driver_ver = "$($v.driverVer)"
catalog = "fxvadntamd64.cat"
provider = "FxSound"
models = "NTamd64"
hardware_id = '$($v.hardwareId)'
compatible_id = '$($v.compatibleId)'

[[file]]
role = "sys"
arch = "x64"
from = "package"
path = "$x64/fxvad.sys"
install_as = "drivers/fxvad/x64/fxvad.sys"
size = $($v.sysSize)
git_blob = "$($v.sysBlob)"
sha256 = "$($v.sysSha)"   # a comment after a value

[[file]]
role = "cat"
arch = "x64"
from = "package"
path = "$x64/fxvadntamd64.cat"
install_as = "drivers/fxvad/x64/fxvadntamd64.cat"
size = $($v.catSize)
git_blob = "$($v.catBlob)"
sha256 = "$($v.catSha)"

[[file]]
role = "licence"
from = "source"
path = "LICENSE"
install_as = "drivers/fxvad/LICENSE"
size = $($licence.Length)
git_blob = "$($v.licBlob)"
sha256 = "$($v.licSha)"

[[file]]
role = "licence"
from = "source"
path = "license.rtf"
install_as = "drivers/fxvad/license.rtf"
size = $($licenceRtf.Length)
git_blob = "$($v.rtfBlob)"
sha256 = "$($v.rtfSha)"
"@
    $path = Join-Path $WorkDir "$name.toml"
    [System.IO.File]::WriteAllText($path, ($text -replace "`r`n", "`n"))
    return $path
}

$good = New-Manifest 'good'
$lfCatalog = New-Manifest 'lf-catalog' @{
    pkgCommit = $badCommit; catSize = $catLfOnly.Length; catSha = (Get-Sha256Hex $catLfOnly)
    catBlob = (Get-BlobId $badDir $badCommit "$x64/fxvadntamd64.cat")
}
$crStored = New-Manifest 'cr-stored' @{
    pkgCommit = $crCommit; infSize = $infCrlf.Length; infSha = (Get-Sha256Hex $infCrlf)
    infBlob = (Get-BlobId $crDir $crCommit "$x64/fxvad.inf")
}
$wrongSize = New-Manifest 'wrong-size' @{ sysSize = $sys.Length + 1 }
$wrongSha = New-Manifest 'wrong-sha' @{ licSha = ('0' * 64) }
$wrongPlaced = New-Manifest 'wrong-placed' @{ placedSha = ('a' * 64) }
$wrongPlacedSize = New-Manifest 'wrong-placed-size' @{ placedSize = $infLf.Length }
$wrongPlacedBlob = New-Manifest 'wrong-placed-blob' @{ placedBlob = ('b' * 40) }
$emptySha = New-Manifest 'empty-sha' @{ sysSha = ''; catSha = '' }
$emptyPlaced = New-Manifest 'empty-placed' @{ placedSha = '' }
$wrongVer = New-Manifest 'wrong-driver-ver' @{ driverVer = '03/17/2021,14.1.0.1' }
$wrongId = New-Manifest 'wrong-hardware-id' @{ hardwareId = 'Root\FXVADX' }
$badPolicy = New-Manifest 'bad-policy' @{ policy = 'everything' }
$kpPolicy = New-Manifest 'kp-policy' @{ policy = 'kp' }
$inline = New-Manifest 'inline-table' @{ extra = 'extra = { a = 1 }' }
$zipWrongCommit = New-Manifest 'zip-wrong-commit' @{ srcCommit = $pkgCommit }
$zipWrongLicence = New-Manifest 'zip-wrong-licence' @{ licBlob = (Get-BlobId $srcDir $srcCommit 'license.rtf') }

# ---- the fakes ----

$hooks = Join-Path $WorkDir 'hooks.ps1'
[System.IO.File]::WriteAllText($hooks, @'
# Fixture replacements for fetch-fxvad.ps1's two signature checks.
function Test-FxvadSignature([string]$path, [string]$signer) {
    $name = [System.IO.Path]::GetFileName($path)
    if ($env:FIXTURE_UNSIGNED -and $name -ieq $env:FIXTURE_UNSIGNED) { return @{ Ok = $false; Detail = 'fixture: not signed' } }
    return @{ Ok = $true; Detail = "fixture: signed by $signer" }
}
function Invoke-FxvadSignTool([string[]]$arguments) {
    if ($env:FIXTURE_SIGNTOOL_LOG) { [System.IO.File]::AppendAllText($env:FIXTURE_SIGNTOOL_LOG, ($arguments -join ' ') + "`n") }
    if ($env:FIXTURE_SIGNTOOL -eq 'accept') { return @{ ExitCode = 0; Output = 'fixture: accepts anything' } }
    if ($env:FIXTURE_SIGNTOOL -eq 'refuse-pa' -and $arguments -contains '/pa') { return @{ ExitCode = 1; Output = 'SignTool Error: fixture: policy pa refuses' } }
    $catalog = $arguments[$arguments.Count - 2]
    $file = $arguments[$arguments.Count - 1]
    $sha = (Get-FileHash -LiteralPath $file -Algorithm SHA256).Hash
    $text = [System.Text.Encoding]::GetEncoding(28591).GetString([System.IO.File]::ReadAllBytes($catalog))
    if ($text.IndexOf($sha, [System.StringComparison]::OrdinalIgnoreCase) -ge 0) { return @{ ExitCode = 0; Output = "fixture: $file is a member" } }
    return @{ ExitCode = 1; Output = "SignTool Error: fixture: the catalog does not hold $file" }
}
'@)
$hooksSignedOnly = Join-Path $WorkDir 'hooks-signature-only.ps1'
[System.IO.File]::WriteAllText($hooksSignedOnly, @'
function Test-FxvadSignature([string]$path, [string]$signer) { return @{ Ok = $true; Detail = 'fixture: signed' } }
'@)
$acceptTool = Join-Path $WorkDir 'fake signtool accept.cmd'
[System.IO.File]::WriteAllText($acceptTool, "@echo fixture signtool: accepts %*`r`n@exit /b 0`r`n")
$refuseTool = Join-Path $WorkDir 'fake-signtool-refuse.cmd'
[System.IO.File]::WriteAllText($refuseTool, "@echo SignTool Error: fixture refuses everything`r`n@exit /b 1`r`n")

# ---- running the fetch ----

$powershell = Join-Path $env:SystemRoot 'System32\WindowsPowerShell\v1.0\powershell.exe'

function Invoke-Fetch([string[]]$arguments, [hashtable]$vars = @{}, [string]$entry = $fetch) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $powershell
    $all = @('-NoProfile', '-NonInteractive', '-ExecutionPolicy', 'Bypass', '-File', $entry) + $arguments
    $info.Arguments = ($all | ForEach-Object { if ($_ -match '[\s"]' -or $_ -eq '') { '"' + ($_ -replace '"', '\"') + '"' } else { $_ } }) -join ' '
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.CreateNoWindow = $true
    # The child writes its console code page; read it back so, or the paths in the log are garbled.
    $info.StandardOutputEncoding = [Console]::OutputEncoding
    $info.StandardErrorEncoding = [Console]::OutputEncoding
    foreach ($k in @('GITHUB_ACTIONS', 'RUNNER_TEMP', 'GITHUB_STEP_SUMMARY', 'CROSSFX_FXVAD_DIR', 'CROSSFX_FXVAD_FIRST_PIN',
            'CROSSFX_RELEASE_BUILD', 'SIGNTOOL', 'FIXTURE_UNSIGNED', 'FIXTURE_SIGNTOOL', 'FIXTURE_SIGNTOOL_LOG')) {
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

function Assert-Run($run, [int]$code, [string]$contains) {
    $ok = if ($code -eq 0) { $run.Code -eq 0 } else { $run.Code -ne 0 }
    if (-not $ok) { throw "exit $($run.Code), expected $(if ($code -eq 0) { '0' } else { 'non-zero' }); output:`n$($run.Text)" }
    if ($contains -and $run.Text.IndexOf($contains, [System.StringComparison]::Ordinal) -lt 0) {
        throw "the output lacks '$contains'; output:`n$($run.Text)"
    }
}

function Assert-Absent([string]$path) {
    foreach ($p in @($path, "$path.partial", "$path.work")) {
        if (Test-Path -LiteralPath $p) { throw "$p exists after a failed fetch" }
    }
}

function Assert-Bytes([string]$path, [byte[]]$expected) {
    $actual = [System.IO.File]::ReadAllBytes($path)
    if ((Get-Sha256Hex $actual) -ne (Get-Sha256Hex $expected)) { throw "$path does not hold the expected bytes" }
}

function Get-Out([string]$name) { return (Join-Path $WorkDir "out-$name") }

$pkgArgs = @('-PackageGitDir', $pkgDir, '-SourceGitDir', $srcDir, '-TestHooks', $hooks)

# ---- the cases ----

Test-Case 'from git blobs: every step passes; the INF placed as CRLF, the rest unchanged' {
    $out = Get-Out 'git'
    $log = Join-Path $WorkDir 'signtool-git.log'
    $run = Invoke-Fetch (@('-Manifest', $good, '-OutDir', $out) + $pkgArgs) @{ FIXTURE_SIGNTOOL_LOG = $log }
    Assert-Run $run 0 'Step 5'
    $d = Join-Path $out 'drivers\fxvad'
    Assert-Bytes (Join-Path $d 'x64\fxvad.inf') $infCrlf
    Assert-Bytes (Join-Path $d 'x64\fxvad.sys') $sys
    Assert-Bytes (Join-Path $d 'x64\fxvadntamd64.cat') $cat
    Assert-Bytes (Join-Path $d 'LICENSE') $licence
    Assert-Bytes (Join-Path $d 'license.rtf') $licenceRtf
    $summary = [System.IO.File]::ReadAllText((Join-Path $out 'fetch-summary.txt'))
    if ($summary.IndexOf("placed_sha256 $(Get-Sha256Hex $infCrlf)", [System.StringComparison]::Ordinal) -lt 0) { throw "the summary lacks the placed SHA-256:`n$summary" }
    foreach ($p in @("$out.partial", "$out.work")) { if (Test-Path -LiteralPath $p) { throw "$p left behind" } }
    $calls = @([System.IO.File]::ReadAllLines($log))
    if ($calls.Count -ne 2) { throw "signtool ran $($calls.Count) times, expected 2: $($calls -join ' | ')" }
    foreach ($c in $calls) { if (-not $c.StartsWith('verify /v /pa /c ')) { throw "signtool was called as '$c'" } }
    if (-not ($calls[0].EndsWith('fxvad.inf') -and $calls[1].EndsWith('fxvad.sys'))) { throw "signtool checked '$($calls -join ' | ')'" }
}

Test-Case 'from a folder of the stored files: the same result' {
    $out = Get-Out 'folder'
    $run = Invoke-Fetch @('-Manifest', $good, '-OutDir', $out, '-FromDir', $folder, '-TestHooks', $hooks)
    Assert-Run $run 0 'Step 5'
    Assert-Bytes (Join-Path $out 'drivers\fxvad\x64\fxvad.inf') $infCrlf
}

Test-Case 'CROSSFX_FXVAD_DIR names the folder as -FromDir does' {
    $out = Get-Out 'env-dir'
    $run = Invoke-Fetch @('-Manifest', $good, '-OutDir', $out, '-TestHooks', $hooks) @{ CROSSFX_FXVAD_DIR = $folder }
    Assert-Run $run 0 'from-dir'
}

Test-Case 'step 4 proved: the LF form fails the same signtool check' {
    $out = Get-Out 'prove'
    $run = Invoke-Fetch (@('-Manifest', $good, '-OutDir', $out, '-ProveLfRejected') + $pkgArgs)
    Assert-Run $run 0 'signtool rejects the LF form'
    $summary = [System.IO.File]::ReadAllText((Join-Path $out 'fetch-summary.txt'))
    if ($summary.IndexOf('step 4 proved: policy pa rejects', [System.StringComparison]::Ordinal) -lt 0) { throw "the summary lacks the proof:`n$summary" }
}

Test-Case 'step 4 proved: a policy that accepts the LF form fails the run' {
    $out = Get-Out 'prove-accept'
    $run = Invoke-Fetch (@('-Manifest', $good, '-OutDir', $out, '-ProveLfRejected') + $pkgArgs) @{ FIXTURE_SIGNTOOL = 'accept' }
    Assert-Run $run 1 'accepts the INF''s LF form'
    Assert-Absent $out
}

Test-Case 'step 4: a catalog that covers only the LF form fails the build' {
    $out = Get-Out 'lf-catalog'
    $run = Invoke-Fetch @('-Manifest', $lfCatalog, '-OutDir', $out, '-PackageGitDir', $badDir, '-SourceGitDir', $srcDir, '-TestHooks', $hooks)
    Assert-Run $run 1 'step 4: signtool verify /pa /c fxvadntamd64.cat rejects'
    Assert-Absent $out
}

Test-Case 'step 4: signtool accepting, the catalog bytes without the placed INF still fail' {
    $out = Get-Out 'lf-catalog-accept'
    $run = Invoke-Fetch @('-Manifest', $lfCatalog, '-OutDir', $out, '-PackageGitDir', $badDir, '-SourceGitDir', $srcDir, '-TestHooks', $hooks) @{ FIXTURE_SIGNTOOL = 'accept' }
    Assert-Run $run 1 'do not hold the digest of the placed INF'
    Assert-Absent $out
}

Test-Case 'step 4 through a real process: a signtool that refuses fails the build' {
    $out = Get-Out 'process-refuse'
    $run = Invoke-Fetch @('-Manifest', $good, '-OutDir', $out, '-PackageGitDir', $pkgDir, '-SourceGitDir', $srcDir, '-TestHooks', $hooksSignedOnly, '-SignTool', $refuseTool)
    Assert-Run $run 1 'fixture refuses everything'
    Assert-Absent $out
}

Test-Case 'step 4 through a real process: a signtool that accepts the LF form fails the proof' {
    $out = Get-Out 'process-accept'
    $run = Invoke-Fetch @('-Manifest', $good, '-OutDir', $out, '-PackageGitDir', $pkgDir, '-SourceGitDir', $srcDir, '-TestHooks', $hooksSignedOnly, '-SignTool', $acceptTool, '-ProveLfRejected')
    Assert-Run $run 1 'accepts the INF''s LF form'
    Assert-Absent $out
}

Test-Case 'the policies probe prints every policy, and kp is passed as /kp' {
    $out = Get-Out 'probe'
    $log = Join-Path $WorkDir 'signtool-probe.log'
    $run = Invoke-Fetch (@('-Manifest', $kpPolicy, '-OutDir', $out, '-ProbePolicies') + $pkgArgs) @{ FIXTURE_SIGNTOOL_LOG = $log }
    Assert-Run $run 0 'policy default'
    $calls = @([System.IO.File]::ReadAllLines($log))
    # The probe runs before step 4 (pa1): the manifest's kp is step 4's two calls, the last ones.
    foreach ($c in @($calls[-2], $calls[-1])) { if (-not $c.StartsWith('verify /v /kp /c ')) { throw "the manifest's kp was passed as '$c'" } }
    if (@($calls | Where-Object { $_.StartsWith('verify /v /c ') }).Count -ne 3) { throw "the default policy was not probed thrice: $($calls -join ' | ')" }
}

Test-Case 'an unknown signtool policy is refused' {
    $run = Invoke-Fetch (@('-Manifest', $badPolicy, '-OutDir', (Get-Out 'bad-policy')) + $pkgArgs)
    Assert-Run $run 1 'expected pa, kp or default'
}

Test-Case 'step 2: a size that differs fails' {
    $out = Get-Out 'size'
    $run = Invoke-Fetch (@('-Manifest', $wrongSize, '-OutDir', $out) + $pkgArgs)
    Assert-Run $run 1 'step 2: Installer/Drivers/Version14/win10/x64/fxvad.sys is 4096 bytes'
    Assert-Absent $out
}

Test-Case 'step 2: a byte that differs at the same size fails on the git blob id' {
    $out = Get-Out 'blob'
    $run = Invoke-Fetch @('-Manifest', $good, '-OutDir', $out, '-FromDir', $folderBad, '-TestHooks', $hooks)
    Assert-Run $run 1 'has git blob'
    Assert-Absent $out
}

Test-Case 'step 1: a local clone without the pinned blob at the pinned path fails' {
    $run = Invoke-Fetch @('-Manifest', $good, '-OutDir', (Get-Out 'wrong-clone'), '-PackageGitDir', $badDir, '-SourceGitDir', $srcDir, '-TestHooks', $hooks)
    Assert-Run $run 1 'step 1:'
}

Test-Case 'step 2: a SHA-256 that differs fails' {
    $run = Invoke-Fetch (@('-Manifest', $wrongSha, '-OutDir', (Get-Out 'sha')) + $pkgArgs)
    Assert-Run $run 1 'step 2: LICENSE has SHA-256'
}

Test-Case 'step 2: an empty SHA-256 needs -FirstPin; with it the run prints the values' {
    $run = Invoke-Fetch (@('-Manifest', $emptySha, '-OutDir', (Get-Out 'empty')) + $pkgArgs)
    Assert-Run $run 1 'only the first-pin job (-FirstPin)'
    $out = Get-Out 'first-pin'
    $run = Invoke-Fetch (@('-Manifest', $emptySha, '-OutDir', $out, '-FirstPin', '-ProveLfRejected') + $pkgArgs)
    Assert-Run $run 0 "sha256 $(Get-Sha256Hex $sys)"
}

Test-Case 'step 2a: an empty placed_sha256 needs -FirstPin too' {
    $run = Invoke-Fetch (@('-Manifest', $emptyPlaced, '-OutDir', (Get-Out 'empty-placed')) + $pkgArgs)
    Assert-Run $run 1 'pins no placed_sha256'
    $run = Invoke-Fetch (@('-Manifest', $emptyPlaced, '-OutDir', (Get-Out 'empty-placed-pin'), '-FirstPin') + $pkgArgs)
    Assert-Run $run 0 "placed_sha256 $(Get-Sha256Hex $infCrlf)"
}

Test-Case 'step 2a: an INF already holding CR is refused' {
    $out = Get-Out 'cr'
    $run = Invoke-Fetch @('-Manifest', $crStored, '-OutDir', $out, '-PackageGitDir', $crDir, '-SourceGitDir', $srcDir, '-TestHooks', $hooks)
    Assert-Run $run 1 'already holds a CR byte'
    Assert-Absent $out
}

Test-Case 'step 2a: a placed SHA-256 or size that differs fails' {
    $run = Invoke-Fetch (@('-Manifest', $wrongPlaced, '-OutDir', (Get-Out 'placed')) + $pkgArgs)
    Assert-Run $run 1 'step 2a: the placed'
    $run = Invoke-Fetch (@('-Manifest', $wrongPlacedSize, '-OutDir', (Get-Out 'placed-size')) + $pkgArgs)
    Assert-Run $run 1 "is $($infCrlf.Length) bytes; the manifest says $($infLf.Length)"
}

Test-Case 'step 3: an unsigned driver fails' {
    $out = Get-Out 'unsigned'
    $run = Invoke-Fetch (@('-Manifest', $good, '-OutDir', $out) + $pkgArgs) @{ FIXTURE_UNSIGNED = 'fxvad.sys' }
    Assert-Run $run 1 'step 3:'
    Assert-Absent $out
}

Test-Case 'step 5: a DriverVer or a hardware id that differs fails' {
    $run = Invoke-Fetch (@('-Manifest', $wrongVer, '-OutDir', (Get-Out 'driver-ver')) + $pkgArgs)
    Assert-Run $run 1 'step 5: DriverVer is ''03/17/2021,14.1.0.0'''
    $run = Invoke-Fetch (@('-Manifest', $wrongId, '-OutDir', (Get-Out 'hardware-id')) + $pkgArgs)
    Assert-Run $run 1 'step 5: no model line of NTamd64'
}

Test-Case 'the licences alone, with an unpinned driver' {
    $out = Get-Out 'licences'
    $run = Invoke-Fetch @('-Manifest', $emptySha, '-OutDir', $out, '-SourceGitDir', $srcDir, '-Only', 'licences')
    Assert-Run $run 0 'LICENSE'
    Assert-Bytes (Join-Path $out 'drivers\fxvad\license.rtf') $licenceRtf
    if (Test-Path -LiteralPath (Join-Path $out 'drivers\fxvad\x64')) { throw 'a package file was placed with -Only licences' }
}

Test-Case 'a manifest outside the TOML subset is refused' {
    $run = Invoke-Fetch (@('-Manifest', $inline, '-OutDir', (Get-Out 'inline')) + $pkgArgs)
    Assert-Run $run 1 'outside the manifest''s TOML subset'
}

Test-Case '-CheckDir passes the placed folder and fails a changed byte' {
    $placed = Get-Out 'git'
    $run = Invoke-Fetch @('-Manifest', $good, '-CheckDir', $placed, '-TestHooks', $hooks)
    Assert-Run $run 0 'All placed files check.'
    $copy = Get-Out 'check-tampered'
    Copy-Item -LiteralPath $placed -Destination $copy -Recurse
    $inf = Join-Path $copy 'drivers\fxvad\x64\fxvad.inf'
    $bytes = [System.IO.File]::ReadAllBytes($inf)
    $bytes[20] = [byte](($bytes[20] + 1) % 256)
    [System.IO.File]::WriteAllBytes($inf, $bytes)
    $run = Invoke-Fetch @('-Manifest', $good, '-CheckDir', $copy, '-TestHooks', $hooks)
    Assert-Run $run 1 'has SHA-256'
    # The LF form placed instead of the CRLF one (#701's mistake) fails on its size.
    [System.IO.File]::WriteAllBytes($inf, $infLf)
    $run = Invoke-Fetch @('-Manifest', $good, '-CheckDir', $copy, '-TestHooks', $hooks)
    Assert-Run $run 1 "is $($infLf.Length) bytes"
}

# ---- fix round 1 of wave 2: pa1, pa2, pa3, pa5 ----

$catBoth = Join-Bytes @($cat, (Get-Sha256Raw $infLf))
$folderBoth = Join-Path $WorkDir 'from-dir-both'
Copy-Item -LiteralPath $folder -Destination $folderBoth -Recurse
[System.IO.File]::WriteAllBytes((Join-Path $folderBoth 'fxvadntamd64.cat'), $catBoth)
$bothCatalog = New-Manifest 'both-catalog' @{ catSize = $catBoth.Length; catSha = (Get-Sha256Hex $catBoth); catBlob = (Get-GitBlobIdOf $catBoth) }

Test-Case 'first pin: the manifest policy refusing still prints the probe and every value, then fails' {
    $out = Get-Out 'first-pin-policy-refused'
    $summaryFile = Join-Path $WorkDir 'step-summary-refused.md'
    $run = Invoke-Fetch (@('-Manifest', $emptySha, '-OutDir', $out, '-FirstPin', '-ProveLfRejected', '-ProbePolicies') + $pkgArgs) @{ FIXTURE_SIGNTOOL = 'refuse-pa'; GITHUB_STEP_SUMMARY = $summaryFile }
    Assert-Run $run 1 'policy pa refuses'
    foreach ($want in @('policy kp ', 'policy default', "sha256 $(Get-Sha256Hex $sys)", "placed_sha256 $(Get-Sha256Hex $infCrlf)", "placed_git_blob $(Get-GitBlobIdOf $infCrlf)")) {
        if ($run.Text.IndexOf($want, [System.StringComparison]::Ordinal) -lt 0) { throw "the log lacks '$want':`n$($run.Text)" }
    }
    $job = [System.IO.File]::ReadAllText($summaryFile)
    if ($job.IndexOf('the run FAILED', [System.StringComparison]::Ordinal) -lt 0 -or $job.IndexOf('policy kp ', [System.StringComparison]::Ordinal) -lt 0) { throw "the job summary lacks the values:`n$job" }
    Assert-Absent $out
}

Test-Case 'step 4, every run: a catalog that also signs the LF form fails without -ProveLfRejected' {
    $out = Get-Out 'both-catalog'
    $run = Invoke-Fetch @('-Manifest', $bothCatalog, '-OutDir', $out, '-FromDir', $folderBoth, '-TestHooks', $hooks)
    Assert-Run $run 1 'hold the LF form''s digest'
    Assert-Absent $out
    # And -CheckDir on a placed folder with that catalog.
    $copy = Get-Out 'both-catalog-check'
    Copy-Item -LiteralPath (Get-Out 'git') -Destination $copy -Recurse
    [System.IO.File]::WriteAllBytes((Join-Path $copy 'drivers\fxvad\x64\fxvadntamd64.cat'), $catBoth)
    $run = Invoke-Fetch @('-Manifest', $bothCatalog, '-CheckDir', $copy, '-TestHooks', $hooks)
    Assert-Run $run 1 'hold the LF form''s digest'
}

Test-Case 'step 2a: a placed git blob that differs fails' {
    $out = Get-Out 'placed-blob'
    $run = Invoke-Fetch (@('-Manifest', $wrongPlacedBlob, '-OutDir', $out) + $pkgArgs)
    Assert-Run $run 1 'step 2a: the placed Installer/Drivers/Version14/win10/x64/fxvad.inf has git blob'
    Assert-Absent $out
}

Test-Case '-OutDir: a folder the script did not make is refused untouched; its own is replaced' {
    $stage = Get-Out 'a-stage'
    [void](New-Item -ItemType Directory -Path $stage)
    [System.IO.File]::WriteAllText((Join-Path $stage 'crossfx.exe'), 'not really an exe')
    $run = Invoke-Fetch (@('-Manifest', $good, '-OutDir', $stage) + $pkgArgs)
    Assert-Run $run 1 'which fetch-fxvad.ps1 did not make'
    if (-not (Test-Path -LiteralPath (Join-Path $stage 'crossfx.exe'))) { throw 'the stage was touched' }
    $own = Get-Out 'own-twice'
    foreach ($i in 1..2) {
        $run = Invoke-Fetch (@('-Manifest', $good, '-OutDir', $own) + $pkgArgs)
        Assert-Run $run 0 'Step 5'
    }
    if (-not (Test-Path -LiteralPath (Join-Path $own 'fetch-fxvad.out'))) { throw 'no marker beside drivers\' }
}

# The repository's own manifest: each refusal must come before anything is read or fetched.
Test-Case 'the repository manifest: CI refuses a local folder' {
    $run = Invoke-Fetch @('-FromDir', $folder, '-OutDir', (Get-Out 'ci-local')) @{ GITHUB_ACTIONS = 'true' }
    Assert-Run $run 1 'CI fetches the repository manifest''s files from GitHub only'
}

Test-Case 'the repository manifest: CI refuses local clones' {
    $run = Invoke-Fetch @('-PackageGitDir', $pkgDir, '-SourceGitDir', $srcDir, '-OutDir', (Get-Out 'ci-clone')) @{ GITHUB_ACTIONS = 'true' }
    Assert-Run $run 1 'CI fetches the repository manifest''s files from GitHub only'
}

Test-Case 'the repository manifest: CI refuses an -OutDir inside the repository' {
    $inside = Join-Path (Split-Path -Parent (Split-Path -Parent $PSScriptRoot)) '..\target\windows-package\fxvad-ci-refused'
    $run = Invoke-Fetch @('-OutDir', $inside) @{ GITHUB_ACTIONS = 'true' }
    Assert-Run $run 1 'CI places driver bytes outside the repository'
}

Test-Case 'the repository manifest: test hooks are refused' {
    $run = Invoke-Fetch @('-FromDir', $folder, '-TestHooks', $hooks, '-OutDir', (Get-Out 'repo-hooks'))
    Assert-Run $run 1 'accepted only with a fixture manifest'
}

Test-Case 'the repository manifest: outside CI nothing is downloaded without -AllowDownload' {
    $run = Invoke-Fetch @('-OutDir', (Get-Out 'repo-download'))
    Assert-Run $run 1 'never downloaded unless -AllowDownload'
}

Test-Case 'the repository manifest: -FirstPin is the first-pin job''s alone' {
    $run = Invoke-Fetch @('-FromDir', $folder, '-FirstPin', '-OutDir', (Get-Out 'repo-first-pin'))
    Assert-Run $run 1 '-FirstPin is the first-pin job''s alone'
    $run = Invoke-Fetch @('-FromDir', $folder, '-FirstPin', '-OutDir', (Get-Out 'repo-first-pin-release')) @{ CROSSFX_FXVAD_FIRST_PIN = '1'; CROSSFX_RELEASE_BUILD = '1' }
    Assert-Run $run 1 '-FirstPin is the first-pin job''s alone'
}

Test-Case 'the network switch: a fixture manifest without a local source reaches no network' {
    $run = Invoke-Fetch @('-Manifest', $good, '-OutDir', (Get-Out 'network'), '-TestHooks', $hooks)
    Assert-Run $run 1 'network fetches are disabled'
}

# ---- the source archive ----

Add-Type -AssemblyName System.IO.Compression
Add-Type -AssemblyName System.IO.Compression.FileSystem

Test-Case 'source zip: the tag as is, every blob untouched, under fxsound-driver-v14.1.0.0/' {
    $out = Get-Out 'zip'
    $run = Invoke-Fetch @('-Manifest', $good, '-SourceZip', '-SourceGitDir', $srcDir, '-OutDir', $out)
    Assert-Run $run 0 '5 files under fxsound-driver-v14.1.0.0/'
    $zip = [System.IO.Compression.ZipFile]::OpenRead((Join-Path $out 'fxsound-driver-v14.1.0.0-source.zip'))
    try {
        $names = @($zip.Entries | ForEach-Object { $_.FullName } | Sort-Object)
        $want = @('fxsound-driver-v14.1.0.0/.gitattributes', 'fxsound-driver-v14.1.0.0/LICENSE', 'fxsound-driver-v14.1.0.0/docs/b.txt',
            'fxsound-driver-v14.1.0.0/license.rtf', 'fxsound-driver-v14.1.0.0/src/a.c') | Sort-Object
        if (($names -join '|') -cne ($want -join '|')) { throw "entries: $($names -join ', ')" }
        $expected = @{ 'LICENSE' = $licence; 'license.rtf' = $licenceRtf; 'src/a.c' = $aStored; 'docs/b.txt' = $lfDoc }
        foreach ($k in $expected.Keys) {
            $s = New-Object System.IO.MemoryStream
            $r = $zip.GetEntry("fxsound-driver-v14.1.0.0/$k").Open()
            try { $r.CopyTo($s) } finally { $r.Dispose() }
            if ((Get-Sha256Hex $s.ToArray()) -ne (Get-Sha256Hex ([byte[]]$expected[$k]))) { throw "$k in the archive differs from its blob" }
        }
    } finally { $zip.Dispose() }
    if (Test-Path -LiteralPath (Join-Path $out 'fxsound-driver-v14.1.0.0-source.zip.partial')) { throw 'the partial archive was left behind' }
}

# GitHub's Windows runner (CI run 47709895686): the console's input code page is UTF-8, and
# .NET Framework's Process.Start writes that encoding's preamble (EF BB BF) into every redirected
# standard input at once, before the script writes a byte. The wrapper sets the same console
# input encoding in the fetch's own process, proves that a redirected standard input now starts
# with the preamble (so the case cannot pass vacuously on a machine that differs), then runs the
# fetch; the archive must be byte for byte the one the case above made.
$preambleWrapper = Join-Path $WorkDir 'fetch-with-input-preamble.ps1'
[System.IO.File]::WriteAllText($preambleWrapper, @'
$ErrorActionPreference = 'Stop'
[Console]::InputEncoding = New-Object System.Text.UTF8Encoding $true
Write-Host "fixture: console input encoding $([Console]::InputEncoding.WebName), preamble $([Console]::InputEncoding.GetPreamble().Length) bytes"
$info = New-Object System.Diagnostics.ProcessStartInfo
$info.FileName = $env:FIXTURE_GIT
$info.Arguments = 'hash-object --no-filters --stdin'
$info.UseShellExecute = $false
$info.RedirectStandardInput = $true
$info.RedirectStandardOutput = $true
$info.CreateNoWindow = $true
$probe = [System.Diagnostics.Process]::Start($info)
$probe.StandardInput.Close()
$probeId = $probe.StandardOutput.ReadToEnd().Trim()
$probe.WaitForExit()
if ($probeId -ne $env:FIXTURE_BOM_BLOB) {
    Write-Host "fixture: a redirected standard input carries no preamble here (blob $probeId); the case would prove nothing"
    exit 3
}
Write-Host 'fixture: a redirected standard input starts with EF BB BF'
& $env:FIXTURE_FETCH -Manifest $env:FIXTURE_MANIFEST -SourceZip -SourceGitDir $env:FIXTURE_SOURCE -OutDir $env:FIXTURE_OUT
exit $LASTEXITCODE
'@, [System.Text.Encoding]::ASCII)

Test-Case 'source zip: the same archive when the console input encoding is UTF-8 with a preamble (GitHub''s runner)' {
    $out = Get-Out 'zip-preamble'
    $vars = @{
        FIXTURE_GIT = $gitExe; FIXTURE_FETCH = $fetch; FIXTURE_MANIFEST = $good; FIXTURE_SOURCE = $srcDir; FIXTURE_OUT = $out
        FIXTURE_BOM_BLOB = (Get-GitBlobIdOf ([byte[]](0xEF, 0xBB, 0xBF)))
    }
    $run = Invoke-Fetch @() $vars $preambleWrapper
    Assert-Run $run 0 'fixture: a redirected standard input starts with EF BB BF'
    Assert-Run $run 0 '5 files under fxsound-driver-v14.1.0.0/'
    Assert-Bytes (Join-Path $out 'fxsound-driver-v14.1.0.0-source.zip') ([System.IO.File]::ReadAllBytes((Join-Path (Get-Out 'zip') 'fxsound-driver-v14.1.0.0-source.zip')))
}

Test-Case 'source zip: a tag that is not the pinned commit fails' {
    $out = Get-Out 'zip-commit'
    $run = Invoke-Fetch @('-Manifest', $zipWrongCommit, '-SourceZip', '-SourceGitDir', $srcDir, '-OutDir', $out)
    Assert-Run $run 1 'the tag v14.1.0.0'
    if (Test-Path -LiteralPath (Join-Path $out 'fxsound-driver-v14.1.0.0-source.zip')) { throw 'an archive was written' }
}

Test-Case 'source zip: a licence blob other than the pinned one fails' {
    $run = Invoke-Fetch @('-Manifest', $zipWrongLicence, '-SourceZip', '-SourceGitDir', $srcDir, '-OutDir', (Get-Out 'zip-licence'))
    Assert-Run $run 1 'has no LICENSE with the blob'
}

Test-Case 'source zip: it needs -SourceGitDir' {
    $run = Invoke-Fetch @('-Manifest', $good, '-SourceZip', '-OutDir', (Get-Out 'zip-none'))
    Assert-Run $run 1 '-SourceZip takes -SourceGitDir'
}

Write-Host ''
Write-Host "$($script:passed) passed, $($script:failures.Count) failed"
if ($script:failures.Count -gt 0) {
    foreach ($f in $script:failures) { Write-Host "FAILED: $f" }
    exit 1
}
exit 0
