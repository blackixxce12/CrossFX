<#
.SYNOPSIS
    Fetches FxSound LLC's driver package (fxvad) and its licences by the blobs
    packaging/windows/fxvad/manifest.toml pins, checks every byte, and places them as the
    installers carry them.

.DESCRIPTION
    Driver design rev 3, section 2.4 (rev 2 section 2.4 with the steps the 1.1.0 form changed,
    D27). Every step fails closed, and nothing is left in -OutDir unless every step passed:

      1   Fetch the bytes as the repository stores them, by blob: `gh api
          repos/<repo>/git/blobs/<git_blob>`, else raw.githubusercontent.com at the pinned
          commit. Never a git checkout, whose core.autocrlf and .gitattributes would decide the
          line ends. A local build may name a folder of files (-FromDir, CROSSFX_FXVAD_DIR) or
          local clones (-PackageGitDir, -SourceGitDir; read with `git cat-file blob`, which
          applies no filter) instead; CI refuses both for the repository's manifest.
      2   Size, git blob id (computed here) and SHA-256 of the stored bytes, against the
          manifest. An empty sha256 passes only with -FirstPin.
      2a  The INF (placed_eol = "crlf"): any CR already present is refused, every LF becomes
          CR LF, and the result is checked against placed_size, placed_sha256 and
          placed_git_blob. The binaries are never converted.
      3   Authenticode: the .cat and the .sys signed, valid, by the manifest's [verify] signer.
      4   Catalog membership, which decides (it is no longer defence in depth): `signtool
          verify /v /<policy> /c <cat> <file>` for the placed INF and for the .sys, the policy
          the manifest's [verify] signtool_policy names; and, independent of signtool, in every
          run that reaches step 4 (-CheckDir included), the catalog's bytes must hold the placed
          INF's digest and must not hold the digest of its LF form (the placed bytes with each
          CR before an LF removed: the form GitHub stores).
      5   The INF's facts, read with a strict parser: DriverVer, CatalogFile.<models>, the
          Provider string, and a model line of <models> with the hardware and compatible ids.

    -ProveLfRejected (the first-pin job) also feeds the INF's LF form to step 4 once, which must
    fail: that proves the signtool policy rejects a file the catalog does not hold (D27,
    fxsound-app#701). -ProbePolicies prints how each policy (pa, kp, none) treats the placed
    INF, the .sys and the LF form, for the review of the first pin (OA2). The probe runs BEFORE
    step 4 decides, and a run with -FirstPin or -ProbePolicies that fails anywhere after step 2
    still prints every value it got (sizes, blob ids, SHA-256, the probe's table) to the log and
    the job summary before it fails: so a manifest policy that turns out wrong still tells the
    first-pin review which policy works and what the pins are (pa1).

    -CheckDir runs steps 2/2a (on the placed bytes: placed_sha256 for the INF, sha256 for the
    rest) and 4 on a folder already laid out like -OutDir: the stage and the .msi's
    administrative image (T-B9, package W4).

    -SourceZip writes the Corresponding Source archive, [source] archive (for example
    fxsound-driver-v14.1.0.0-source.zip), into -OutDir from a clone of the source repository
    (-SourceGitDir): the pinned tag must resolve to the pinned commit, and every blob of that
    commit's tree goes in as git stores it (no filter, no export attribute, no line-end
    conversion: the tag as is), under the top folder fxsound-driver-<tag>/, each entry dated at
    the commit's time. The archive must hold LICENSE and license.rtf at its top with the blobs
    the manifest pins (design section 2.8, D10; T-R8 checks the release side).

    CROSSFX_FXVAD_NO_NETWORK=1 makes any network fetch fail at once (the fixture test sets it).

    Local builds on the owner's PC fetch nothing (design OD17): outside CI, with the repository's
    manifest, a network fetch needs -AllowDownload, which no local build script passes. The
    build with the driver is CI's only (OD4).

    Output: <OutDir>\drivers\fxvad\... as each file's install_as names it, and, at <OutDir>'s
    top beside drivers\, fetch-summary.txt and the marker fetch-fxvad.out. Locally -OutDir
    defaults to target\windows-package\fxvad; in CI to $env:RUNNER_TEMP\fxvad, outside every
    cached path (driver bytes never go into a cache), and CI refuses an -OutDir inside the
    repository.

    -OutDir is REPLACED by every run: it must be a folder of this script's own, never a stage. An
    existing -OutDir that is not empty and holds anything but drivers\, fetch-summary.txt and the
    marker is refused untouched (pa5). An installer build copies <OutDir>\drivers\ into its
    stage; the summary and the marker stay out of the installers.

    Written for Windows PowerShell 5.1, like build-windows.ps1. ASCII only.

.PARAMETER Manifest
    The manifest; packaging\windows\fxvad\manifest.toml when omitted. Another manifest is a test
    fixture: the CI refusals and -AllowDownload apply to the repository's own manifest only, and
    -TestHooks is accepted only with another manifest.

.PARAMETER Only
    "all" (the default) or "licences": only the files of role "licence" (no package, so steps 2a
    to 5 do not run).

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File packaging\windows\fetch-fxvad.ps1 -OutDir $env:RUNNER_TEMP\fxvad
#>
[CmdletBinding()]
param(
    [string]$Manifest,
    [string]$OutDir,
    [string]$FromDir,
    [string]$PackageGitDir,
    [string]$SourceGitDir,
    [string]$SignTool,
    [string]$CheckDir,
    [string]$TestHooks,
    [ValidateSet('all', 'licences')]
    [string]$Only = 'all',
    [switch]$FirstPin,
    [switch]$ProveLfRejected,
    [switch]$ProbePolicies,
    [switch]$SourceZip,
    [switch]$AllowDownload
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$root = (Resolve-Path -LiteralPath (Join-Path $here '..\..')).Path
$repoManifest = Join-Path $here 'fxvad\manifest.toml'

function Write-Step([string]$text) {
    Write-Host ''
    Write-Host "==> $text"
}

function Get-FullPath([string]$path) {
    return [System.IO.Path]::GetFullPath($path).TrimEnd('\')
}

function Test-Inside([string]$path, [string]$folder) {
    $p = (Get-FullPath $path) + '\'
    $f = (Get-FullPath $folder) + '\'
    return $p.StartsWith($f, [System.StringComparison]::OrdinalIgnoreCase)
}

# ---- the manifest: the subset of TOML the file keeps to (its header; T-U1 holds it to it) ----

function ConvertFrom-ManifestValue([string]$text, [string]$where) {
    if ($text -match '^"([^"\\]*)"\s*(#.*)?$') { return [string]$Matches[1] }
    if ($text -match "^'([^']*)'\s*(#.*)?$") { return [string]$Matches[1] }
    if ($text -match '^(-?[0-9]+)\s*(#.*)?$') { return [long]$Matches[1] }
    if ($text -match '^(true|false)\s*(#.*)?$') { return ($Matches[1] -eq 'true') }
    throw "${where}: a value outside the manifest's TOML subset: $text"
}

function Read-Manifest([string]$path) {
    $top = @{}
    $tables = @{}
    $files = New-Object System.Collections.ArrayList
    $current = $top
    $number = 0
    foreach ($line in [System.IO.File]::ReadAllLines($path, [System.Text.Encoding]::UTF8)) {
        $number++
        $where = "${path}:$number"
        $t = $line.Trim()
        if ($t -eq '' -or $t.StartsWith('#')) { continue }
        if ($t -match '^\[\[([A-Za-z0-9_]+)\]\]\s*(#.*)?$') {
            if ($Matches[1] -ne 'file') { throw "${where}: unknown array of tables [[$($Matches[1])]]" }
            $current = @{}
            [void]$files.Add($current)
        } elseif ($t -match '^\[([A-Za-z0-9_]+)\]\s*(#.*)?$') {
            $name = $Matches[1]
            if ($tables.ContainsKey($name)) { throw "${where}: table [$name] twice" }
            $current = @{}
            $tables[$name] = $current
        } elseif ($t -match '^([A-Za-z0-9_]+)\s*=\s*(.+)$') {
            $key = $Matches[1]
            $value = ConvertFrom-ManifestValue $Matches[2].Trim() $where
            if ($current.ContainsKey($key)) { throw "${where}: key $key twice" }
            $current[$key] = $value
        } else {
            throw "${where}: a line outside the manifest's TOML subset: $t"
        }
    }
    return @{ Top = $top; Tables = $tables; Files = @($files) }
}

function Get-Field($table, [string]$key, [string]$what) {
    if (-not $table.ContainsKey($key)) { throw "the manifest's $what has no $key" }
    return $table[$key]
}

function Get-OptionalField($table, [string]$key) {
    if ($table.ContainsKey($key)) { return $table[$key] }
    return $null
}

function Assert-Hex([string]$value, [int]$length, [string]$what, [switch]$AllowEmpty) {
    if ($AllowEmpty -and $value -eq '') { return }
    if ($value -notmatch "^[0-9a-f]{$length}$") {
        throw "$what is not $length lower-case hex digits: '$value'"
    }
}

function Get-RepoSlug([string]$url) {
    if ($url -notmatch '^https://github\.com/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)$') {
        throw "not a github.com repository URL: $url"
    }
    return $Matches[1]
}

# ---- bytes ----

function Get-Sha256Hex([byte[]]$bytes) {
    $h = [System.Security.Cryptography.SHA256]::Create()
    try { return (-join ($h.ComputeHash($bytes) | ForEach-Object { $_.ToString('x2') })) } finally { $h.Dispose() }
}

function Get-Sha256Raw([byte[]]$bytes) {
    $h = [System.Security.Cryptography.SHA256]::Create()
    try { return , $h.ComputeHash($bytes) } finally { $h.Dispose() }
}

function Get-Sha1Raw([byte[]]$bytes) {
    $h = [System.Security.Cryptography.SHA1]::Create()
    try { return , $h.ComputeHash($bytes) } finally { $h.Dispose() }
}

# What `git hash-object --no-filters` prints: SHA-1 over "blob <size>\0" and the bytes.
function Get-GitBlobId([byte[]]$bytes) {
    $header = [System.Text.Encoding]::ASCII.GetBytes("blob $($bytes.Length)`0")
    $all = New-Object byte[] ($header.Length + $bytes.Length)
    [System.Buffer]::BlockCopy($header, 0, $all, 0, $header.Length)
    [System.Buffer]::BlockCopy($bytes, 0, $all, $header.Length, $bytes.Length)
    return (-join ((Get-Sha1Raw $all) | ForEach-Object { $_.ToString('x2') }))
}

function ConvertTo-Crlf([byte[]]$bytes, [string]$what) {
    $lf = 0
    foreach ($b in $bytes) {
        if ($b -eq 13) { throw "step 2a: $what already holds a CR byte; the manifest pins an LF-only blob, so the conversion refuses it" }
        if ($b -eq 10) { $lf++ }
    }
    $out = New-Object byte[] ($bytes.Length + $lf)
    $j = 0
    foreach ($b in $bytes) {
        if ($b -eq 10) { $out[$j] = 13; $j++ }
        $out[$j] = $b
        $j++
    }
    return , $out
}

# The forms a digest can take inside a catalog: its raw bytes (the indirect data's DigestInfo) and
# its hex text, as ASCII or UTF-16LE, either case (the member's tag).
function Get-DigestForms([byte[]]$digest) {
    $latin1 = [System.Text.Encoding]::GetEncoding(28591)
    $hex = -join ($digest | ForEach-Object { $_.ToString('X2') })
    $forms = @($latin1.GetString($digest))
    foreach ($h in @($hex, $hex.ToLowerInvariant())) {
        $forms += $h
        $forms += $latin1.GetString([System.Text.Encoding]::Unicode.GetBytes($h))
    }
    return $forms
}

function Test-CatalogHolds([byte[]]$catalog, [byte[]]$file) {
    $text = [System.Text.Encoding]::GetEncoding(28591).GetString($catalog)
    foreach ($digest in @((Get-Sha256Raw $file), (Get-Sha1Raw $file))) {
        foreach ($form in (Get-DigestForms $digest)) {
            if ($text.IndexOf($form, [System.StringComparison]::Ordinal) -ge 0) { return $true }
        }
    }
    return $false
}

# ---- processes ----

# One argument as CommandLineToArgvW and the C runtime read it back (as build-windows.ps1).
function ConvertTo-Argument([string]$value) {
    if ($value.Length -gt 0 -and $value -notmatch '[\s"]') { return $value }
    $escaped = [regex]::Replace($value, '(\\*)"', { param($m) ($m.Groups[1].Value * 2) + '\"' })
    $escaped = [regex]::Replace($escaped, '(\\+)$', { param($m) $m.Groups[1].Value * 2 })
    return '"' + $escaped + '"'
}

# Runs a program and returns its exit code, its standard output as bytes (untouched: a blob's bytes
# must not pass through a text decoder) and its error output as text.
function Invoke-Captured([string]$file, [string[]]$arguments) {
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $file
    $info.Arguments = ($arguments | ForEach-Object { ConvertTo-Argument $_ }) -join ' '
    $info.UseShellExecute = $false
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.CreateNoWindow = $true
    $process = [System.Diagnostics.Process]::Start($info)
    $errorText = $process.StandardError.ReadToEndAsync()
    $buffer = New-Object System.IO.MemoryStream
    $process.StandardOutput.BaseStream.CopyTo($buffer)
    $process.WaitForExit()
    return @{ ExitCode = $process.ExitCode; Stdout = $buffer.ToArray(); Stderr = $errorText.Result }
}

# ---- step 1: the sources ----

function Get-FromFolder([string]$folder, $entry) {
    $name = [System.IO.Path]::GetFileName($entry.path)
    $file = Join-Path $folder $name
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) { throw "step 1: $file does not exist" }
    return @{ Bytes = [System.IO.File]::ReadAllBytes($file); From = $file }
}

function Get-FromGitDir([string]$gitDir, [string]$commit, $entry) {
    $git = (Get-Command git -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source
    # The pinned commit must name this blob at this path: the clone is the pinned tree.
    $resolved = Invoke-Captured $git @('-C', $gitDir, 'rev-parse', '--verify', '--quiet', "$($commit):$($entry.path)")
    $id = [System.Text.Encoding]::ASCII.GetString($resolved.Stdout).Trim()
    if ($resolved.ExitCode -ne 0 -or $id -ne $entry.git_blob) {
        throw "step 1: $gitDir has no blob $($entry.git_blob) at $($commit):$($entry.path) (found '$id')"
    }
    $blob = Invoke-Captured $git @('-C', $gitDir, 'cat-file', 'blob', $entry.git_blob)
    if ($blob.ExitCode -ne 0) { throw "step 1: git cat-file blob $($entry.git_blob) failed: $($blob.Stderr)" }
    return @{ Bytes = $blob.Stdout; From = "$gitDir (git cat-file blob $($entry.git_blob))" }
}

function Get-FromGitHub([string]$repository, [string]$commit, $entry) {
    $slug = Get-RepoSlug $repository
    if ($env:CROSSFX_FXVAD_NO_NETWORK -eq '1') { throw "step 1: network fetches are disabled (CROSSFX_FXVAD_NO_NETWORK=1): $slug $($entry.path)" }
    $gh = Get-Command gh -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($gh) {
        $answer = Invoke-Captured $gh.Source @('api', "repos/$slug/git/blobs/$($entry.git_blob)")
        if ($answer.ExitCode -eq 0) {
            $json = [System.Text.Encoding]::UTF8.GetString($answer.Stdout) | ConvertFrom-Json
            if ($json.encoding -ne 'base64') { throw "step 1: the blob API answered with encoding '$($json.encoding)'" }
            $bytes = [System.Convert]::FromBase64String(($json.content -replace '\s', ''))
            return @{ Bytes = $bytes; From = "gh api repos/$slug/git/blobs/$($entry.git_blob)" }
        }
        Write-Host "    gh api failed ($($answer.Stderr.Trim())); trying raw.githubusercontent.com"
    }
    [System.Net.ServicePointManager]::SecurityProtocol = [System.Net.SecurityProtocolType]::Tls12
    $url = "https://raw.githubusercontent.com/$slug/$commit/$($entry.path)"
    $tmp = Join-Path $script:work ('raw-' + [guid]::NewGuid().ToString('n'))
    Invoke-WebRequest -UseBasicParsing -Uri $url -OutFile $tmp
    $bytes = [System.IO.File]::ReadAllBytes($tmp)
    Remove-Item -LiteralPath $tmp -Force
    return @{ Bytes = $bytes; From = $url }
}

# ---- step 3 and step 4: the signature checks (a test fixture may replace these two) ----

function Test-FxvadSignature([string]$path, [string]$signer) {
    $signature = Get-AuthenticodeSignature -LiteralPath $path
    $subject = ''
    if ($signature.SignerCertificate) { $subject = $signature.SignerCertificate.Subject }
    $ok = ($signature.Status -eq 'Valid') -and ($subject -like "*$signer*")
    return @{ Ok = $ok; Detail = "status $($signature.Status), signer '$subject'" }
}

function Invoke-FxvadSignTool([string[]]$arguments) {
    $result = Invoke-Captured $script:signTool $arguments
    $text = [System.Text.Encoding]::Default.GetString($result.Stdout) + $result.Stderr
    return @{ ExitCode = $result.ExitCode; Output = $text }
}

function Find-SignTool {
    if ($SignTool) {
        if (-not (Test-Path -LiteralPath $SignTool -PathType Leaf)) { throw "-SignTool $SignTool does not exist" }
        return (Get-FullPath $SignTool)
    }
    if ($env:SIGNTOOL -and (Test-Path -LiteralPath $env:SIGNTOOL -PathType Leaf)) { return $env:SIGNTOOL }
    $onPath = Get-Command signtool.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($onPath) { return $onPath.Source }
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    if (Test-Path -LiteralPath $kits) {
        $found = Get-ChildItem -LiteralPath $kits -Directory |
            Where-Object { Test-Path -LiteralPath (Join-Path $_.FullName 'x64\signtool.exe') } |
            Sort-Object { try { [version]$_.Name } catch { [version]'0.0' } } -Descending |
            Select-Object -First 1
        if ($found) { return (Join-Path $found.FullName 'x64\signtool.exe') }
    }
    throw 'step 4: no signtool.exe (pass -SignTool, set SIGNTOOL, or install the Windows SDK)'
}

function Get-PolicySwitches([string]$policy) {
    switch ($policy) {
        'pa' { return @('/pa') }
        'kp' { return @('/kp') }
        'default' { return @() }
        default { throw "the manifest's signtool_policy is '$policy'; expected pa, kp or default" }
    }
}

function Test-SignToolMember([string]$policy, [string]$catalog, [string]$file) {
    $arguments = @('verify', '/v') + (Get-PolicySwitches $policy) + @('/c', $catalog, $file)
    $result = Invoke-FxvadSignTool $arguments
    return @{ Ok = ($result.ExitCode -eq 0); ExitCode = $result.ExitCode; Output = $result.Output }
}

# ---- step 5: the INF ----

function ConvertFrom-InfBytes([byte[]]$bytes) {
    if ($bytes.Length -ge 2 -and $bytes[0] -eq 0xFF -and $bytes[1] -eq 0xFE) {
        return [System.Text.Encoding]::Unicode.GetString($bytes, 2, $bytes.Length - 2)
    }
    if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) {
        return [System.Text.Encoding]::UTF8.GetString($bytes, 3, $bytes.Length - 3)
    }
    return [System.Text.Encoding]::GetEncoding(28591).GetString($bytes)
}

# An INF as sections (lower-case names) of entries @{ Key; Value } (Key '' for a line without '=').
# Comments start at a ';' outside double quotes; a line ending in '\' continues on the next.
function Read-Inf([byte[]]$bytes) {
    $sections = @{}
    $current = $null
    $pending = ''
    foreach ($raw in ((ConvertFrom-InfBytes $bytes) -split "`r?`n")) {
        $line = ''
        $quoted = $false
        foreach ($c in $raw.ToCharArray()) {
            if ($c -eq '"') { $quoted = -not $quoted }
            if ($c -eq ';' -and -not $quoted) { break }
            $line += $c
        }
        $line = $line.TrimEnd()
        if ($line.EndsWith('\') -and -not $line.EndsWith('\\')) {
            $pending += $line.Substring(0, $line.Length - 1)
            continue
        }
        $line = ($pending + $line).Trim()
        $pending = ''
        if ($line -eq '') { continue }
        if ($line -match '^\[([^\]]+)\]$') {
            $name = $Matches[1].Trim().ToLowerInvariant()
            if (-not $sections.ContainsKey($name)) { $sections[$name] = New-Object System.Collections.ArrayList }
            $current = $sections[$name]
            continue
        }
        if ($null -eq $current) { throw "step 5: the INF has a line before its first section: $line" }
        $equals = $line.IndexOf('=')
        if ($equals -ge 0) {
            [void]$current.Add(@{ Key = $line.Substring(0, $equals).Trim(); Value = $line.Substring($equals + 1).Trim() })
        } else {
            [void]$current.Add(@{ Key = ''; Value = $line })
        }
    }
    return $sections
}

function Get-InfValues($sections, [string]$section, [string]$key) {
    $name = $section.ToLowerInvariant()
    if (-not $sections.ContainsKey($name)) { return @() }
    return @($sections[$name] | Where-Object { $_.Key -ieq $key } | ForEach-Object { $_.Value })
}

function ConvertFrom-InfQuoted([string]$value) {
    $v = $value.Trim()
    if ($v.Length -ge 2 -and $v.StartsWith('"') -and $v.EndsWith('"')) { $v = $v.Substring(1, $v.Length - 2) }
    return $v
}

# Substitutes the [Strings] tokens: %name% by its value, %% by %.
function Resolve-InfText($sections, [string]$value) {
    $strings = @{}
    if ($sections.ContainsKey('strings')) {
        foreach ($e in $sections['strings']) { if ($e.Key) { $strings[$e.Key.ToLowerInvariant()] = ConvertFrom-InfQuoted $e.Value } }
    }
    $resolved = [regex]::Replace($value, '%([^%]*)%', {
            param($m)
            $token = $m.Groups[1].Value
            if ($token -eq '') { return '%' }
            $lookup = $token.ToLowerInvariant()
            if ($strings.ContainsKey($lookup)) { return $strings[$lookup] }
            return $m.Value
        })
    return (ConvertFrom-InfQuoted $resolved)
}

function Assert-InfFacts([byte[]]$bytes, $entry) {
    $inf = Read-Inf $bytes
    $models = [string](Get-Field $entry 'models' 'INF entry')
    $one = {
        param($section, $key)
        $values = @(Get-InfValues $inf $section $key)
        if ($values.Count -ne 1) { throw "step 5: the INF's [$section] has $($values.Count) $key lines; expected exactly one" }
        return $values[0]
    }
    $driverVer = (& $one 'Version' 'DriverVer') -replace '\s', ''
    if ($driverVer -ne $entry.driver_ver) { throw "step 5: DriverVer is '$driverVer'; the manifest says '$($entry.driver_ver)'" }
    $catalog = (& $one 'Version' "CatalogFile.$models").Trim()
    if ($catalog -ine $entry.catalog) { throw "step 5: CatalogFile.$models is '$catalog'; the manifest says '$($entry.catalog)'" }
    $provider = Resolve-InfText $inf (& $one 'Version' 'Provider')
    if ($provider -cne $entry.provider) { throw "step 5: Provider is '$provider'; the manifest says '$($entry.provider)'" }
    if (-not $inf.ContainsKey('manufacturer')) { throw 'step 5: the INF has no [Manufacturer] section' }
    $found = $false
    foreach ($m in $inf['manufacturer']) {
        $fields = @($m.Value -split ',' | ForEach-Object { $_.Trim() })
        $decorations = @($fields | Select-Object -Skip 1)
        if (-not ($decorations | Where-Object { $_ -ieq $models })) { continue }
        $section = "$($fields[0]).$models"
        if (-not $inf.ContainsKey($section.ToLowerInvariant())) { throw "step 5: [Manufacturer] names [$section], which the INF lacks" }
        foreach ($line in $inf[$section.ToLowerInvariant()]) {
            $ids = @($line.Value -split ',' | ForEach-Object { Resolve-InfText $inf $_.Trim() })
            if ($ids.Count -ge 2 -and $ids[1] -ieq $entry.hardware_id -and
                @($ids | Select-Object -Skip 2 | Where-Object { $_ -ieq $entry.compatible_id }).Count -ge 1) {
                $found = $true
            }
        }
    }
    if (-not $found) {
        throw "step 5: no model line of $models has the hardware id $($entry.hardware_id) and the compatible id $($entry.compatible_id)"
    }
}

# ---- the run ----

$Manifest = if ($Manifest) { Get-FullPath $Manifest } else { Get-FullPath $repoManifest }
if (-not (Test-Path -LiteralPath $Manifest -PathType Leaf)) { throw "no manifest at $Manifest" }
$isRepoManifest = ($Manifest -ieq (Get-FullPath $repoManifest))
$inCi = ($env:GITHUB_ACTIONS -eq 'true')
if (-not $FromDir -and $env:CROSSFX_FXVAD_DIR) { $FromDir = $env:CROSSFX_FXVAD_DIR }
$local = [bool]($FromDir -or $PackageGitDir -or $SourceGitDir)

# The refusals come before anything is read or fetched.
if ($isRepoManifest -and $TestHooks) { throw '-TestHooks replaces the signature checks and is accepted only with a fixture manifest' }
if ($SourceZip -and (-not $SourceGitDir -or $FromDir -or $PackageGitDir -or $CheckDir -or $FirstPin -or $ProveLfRejected -or $ProbePolicies)) {
    throw '-SourceZip takes -SourceGitDir (a clone of the source repository) and -OutDir only'
}
if ($isRepoManifest -and $inCi -and $local -and -not $SourceZip) {
    throw 'CI fetches the repository manifest''s files from GitHub only: -FromDir, CROSSFX_FXVAD_DIR, -PackageGitDir and -SourceGitDir are refused (design section 2.4)'
}
if ($FirstPin -and $isRepoManifest -and ($env:CROSSFX_FXVAD_FIRST_PIN -ne '1' -or $env:CROSSFX_RELEASE_BUILD -eq '1')) {
    throw '-FirstPin is the first-pin job''s alone (CROSSFX_FXVAD_FIRST_PIN=1, never in a release build)'
}
if ($CheckDir -and ($FromDir -or $PackageGitDir -or $SourceGitDir -or $FirstPin -or $ProveLfRejected -or $ProbePolicies)) {
    throw '-CheckDir checks a folder already placed; it takes no source and no first-pin switch'
}
if ($isRepoManifest -and -not $inCi -and -not $local -and -not $CheckDir -and -not $AllowDownload) {
    throw 'outside CI the repository manifest''s files are never downloaded unless -AllowDownload is given; local builds on the owner''s PC fetch nothing (design OD17)'
}

if ($TestHooks) {
    # A fixture's own versions of Test-FxvadSignature and Invoke-FxvadSignTool.
    . (Get-FullPath $TestHooks)
}

$doc = Read-Manifest $Manifest
if ((Get-Field $doc.Top 'schema' 'top level') -ne 1) { throw 'the manifest''s schema is not 1' }
$package = Get-Field $doc.Tables 'package' 'top level'
$source = Get-Field $doc.Tables 'source' 'top level'
$verify = Get-Field $doc.Tables 'verify' 'top level'
$signer = [string](Get-Field $verify 'signer' '[verify]')
$policy = [string](Get-Field $verify 'signtool_policy' '[verify]')
[void](Get-PolicySwitches $policy)
Assert-Hex (Get-Field $package 'commit' '[package]') 40 '[package] commit'
Assert-Hex (Get-Field $source 'commit' '[source]') 40 '[source] commit'

$entries = @($doc.Files | Where-Object { $Only -eq 'all' -or $_.role -eq 'licence' })
if ($entries.Count -eq 0) { throw 'the manifest lists no file to fetch' }
foreach ($e in $entries) {
    foreach ($k in @('role', 'from', 'path', 'install_as', 'size', 'git_blob', 'sha256')) { [void](Get-Field $e $k "file $($e['path'])") }
    Assert-Hex $e.git_blob 40 "$($e.path) git_blob"
    Assert-Hex $e.sha256 64 "$($e.path) sha256" -AllowEmpty
    if ($e.from -ne 'package' -and $e.from -ne 'source') { throw "$($e.path): from is '$($e.from)'; expected package or source" }
    if ($e.install_as -notmatch '^drivers/fxvad/[A-Za-z0-9_./-]+$' -or $e.install_as -match '\.\.') {
        throw "$($e.path): install_as '$($e.install_as)' is not under drivers/fxvad/"
    }
    $eol = Get-OptionalField $e 'placed_eol'
    if ($null -ne $eol) {
        if ($eol -ne 'crlf' -or $e.role -ne 'inf') { throw "$($e.path): placed_eol '$eol' (only an INF is placed, as crlf)" }
        [void](Get-Field $e 'placed_size' "file $($e.path)")
        Assert-Hex (Get-Field $e 'placed_sha256' "file $($e.path)") 64 "$($e.path) placed_sha256" -AllowEmpty
        Assert-Hex (Get-Field $e 'placed_git_blob' "file $($e.path)") 40 "$($e.path) placed_git_blob" -AllowEmpty
    } elseif ($e.role -eq 'inf') {
        throw "$($e.path): the INF entry has no placed_eol"
    }
}
$byRole = @{}
foreach ($e in $entries) { if ($e.role -ne 'licence') { $byRole[$e.role] = $e } }
if ($Only -eq 'all') {
    foreach ($r in @('inf', 'sys', 'cat')) { if (-not $byRole.ContainsKey($r)) { throw "the manifest has no $r file" } }
}

function Get-PlacedExpectation($e) {
    if ($e.ContainsKey('placed_eol')) { return @{ Size = [long]$e.placed_size; Sha256 = [string]$e.placed_sha256 } }
    return @{ Size = [long]$e.size; Sha256 = [string]$e.sha256 }
}

# The LF form of placed CRLF bytes: each CR that comes right before an LF removed (what GitHub
# stores, and what #701 shipped by mistake).
function ConvertTo-Lf([byte[]]$bytes) {
    $out = [System.Collections.Generic.List[byte]]::new($bytes.Length)
    for ($i = 0; $i -lt $bytes.Length; $i++) {
        if ($bytes[$i] -eq 13 -and $i + 1 -lt $bytes.Length -and $bytes[$i + 1] -eq 10) { continue }
        $out.Add($bytes[$i])
    }
    return , $out.ToArray()
}

function Assert-Catalog([string]$catalogPath, [string]$infPath, [string]$sysPath) {
    $catalog = [System.IO.File]::ReadAllBytes($catalogPath)
    $infBytes = [System.IO.File]::ReadAllBytes($infPath)
    foreach ($file in @($infPath, $sysPath)) {
        $r = Test-SignToolMember $policy $catalogPath $file
        if (-not $r.Ok) {
            throw "step 4: signtool verify /$policy /c $([System.IO.Path]::GetFileName($catalogPath)) rejects $file (exit $($r.ExitCode)): $($r.Output.Trim())"
        }
        Write-Host "    catalog holds $([System.IO.Path]::GetFileName($file)) (signtool, policy $policy)"
    }
    if (-not (Test-CatalogHolds $catalog $infBytes)) {
        throw "step 4: the catalog's bytes do not hold the digest of the placed INF $infPath"
    }
    Write-Host '    catalog bytes hold the placed INF''s digest'
    # Every run, without signtool: the LF form must not be what the catalog signs (pa2).
    if (Test-CatalogHolds $catalog (ConvertTo-Lf $infBytes)) {
        throw 'step 4: the catalog''s bytes hold the LF form''s digest; the pins are not what the design measured (section 2.1a)'
    }
    Write-Host '    catalog bytes do not hold the LF form''s digest'
}

# ---- -CheckDir: a placed folder ----

if ($CheckDir) {
    Write-Step "Checking the placed files in $CheckDir"
    foreach ($e in $entries) {
        $path = Join-Path $CheckDir ($e.install_as -replace '/', '\')
        if (-not (Test-Path -LiteralPath $path -PathType Leaf)) { throw "$path is missing" }
        $bytes = [System.IO.File]::ReadAllBytes($path)
        $want = Get-PlacedExpectation $e
        if ($want.Sha256 -eq '') { throw "$($e.install_as): the manifest pins no SHA-256 for the placed bytes" }
        if ($bytes.Length -ne $want.Size) { throw "$path is $($bytes.Length) bytes; the manifest says $($want.Size)" }
        $sha = Get-Sha256Hex $bytes
        if ($sha -ne $want.Sha256) { throw "$path has SHA-256 $sha; the manifest says $($want.Sha256)" }
        Write-Host "    $($e.install_as): $($bytes.Length) bytes, SHA-256 ok"
    }
    if ($Only -eq 'all') {
        $script:signTool = if ($TestHooks -and -not $SignTool) { 'fixture' } else { Find-SignTool }
        $p = { param($role) Join-Path $CheckDir ($byRole[$role].install_as -replace '/', '\') }
        Assert-Catalog (& $p 'cat') (& $p 'inf') (& $p 'sys')
    }
    Write-Host 'All placed files check.'
    exit 0
}

# ---- -SourceZip: the Corresponding Source archive, the tag as is ----

function Read-GitBatch([string]$git, [string]$gitDir, [string[]]$ids) {
    # `git cat-file --batch`: "<id> blob <size>\n<bytes>\n" per id, untouched by any filter.
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $git
    $info.Arguments = (@('-C', $gitDir, 'cat-file', '--batch') | ForEach-Object { ConvertTo-Argument $_ }) -join ' '
    $info.UseShellExecute = $false
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    $info.CreateNoWindow = $true
    $process = [System.Diagnostics.Process]::Start($info)
    $errorText = $process.StandardError.ReadToEndAsync()
    # The raw stream: a StreamWriter could put an encoding preamble before the first id.
    $writer = $process.StandardInput.BaseStream
    $out = $process.StandardOutput.BaseStream
    $blobs = @{}
    # One id at a time: without --buffer, git flushes each answer, so neither pipe can fill up.
    foreach ($id in $ids) {
        $line = [System.Text.Encoding]::ASCII.GetBytes("$id`n")
        $writer.Write($line, 0, $line.Length)
        $writer.Flush()
        $header = New-Object System.Collections.Generic.List[byte]
        while ($true) {
            $b = $out.ReadByte()
            if ($b -lt 0) { throw "git cat-file --batch ended early: $($errorText.Result)" }
            if ($b -eq 10) { break }
            $header.Add([byte]$b)
        }
        $fields = [System.Text.Encoding]::ASCII.GetString($header.ToArray()) -split ' '
        if ($fields.Count -ne 3 -or $fields[0] -ne $id -or $fields[1] -ne 'blob') { throw "git cat-file --batch answered '$($fields -join ' ')' for $id" }
        $size = [int]$fields[2]
        $bytes = New-Object byte[] $size
        $read = 0
        while ($read -lt $size) {
            $n = $out.Read($bytes, $read, $size - $read)
            if ($n -le 0) { throw "git cat-file --batch ended inside blob $id" }
            $read += $n
        }
        if ($out.ReadByte() -ne 10) { throw "git cat-file --batch: no newline after blob $id" }
        $blobs[$id] = $bytes
    }
    $writer.Close()
    $process.WaitForExit()
    if ($process.ExitCode -ne 0) { throw "git cat-file --batch failed: $($errorText.Result)" }
    return $blobs
}

if ($SourceZip) {
    $tag = [string](Get-Field $source 'tag' '[source]')
    $commit = [string]$source.commit
    $archive = [string](Get-Field $source 'archive' '[source]')
    if ($archive -ne "fxsound-driver-$tag-source.zip") { throw "[source] archive '$archive' is not fxsound-driver-$tag-source.zip" }
    $prefix = "fxsound-driver-$tag/"
    if (-not $OutDir) { $OutDir = Join-Path $root 'target\windows-package' }
    $OutDir = Get-FullPath $OutDir
    $git = (Get-Command git -CommandType Application -ErrorAction Stop | Select-Object -First 1).Source

    Write-Step "Source archive $archive from $SourceGitDir"
    $resolved = Invoke-Captured $git @('-C', $SourceGitDir, 'rev-parse', '--verify', '--quiet', "refs/tags/$tag^{commit}")
    $tagCommit = [System.Text.Encoding]::ASCII.GetString($resolved.Stdout).Trim()
    if ($resolved.ExitCode -ne 0 -or $tagCommit -ne $commit) {
        throw "the tag $tag in $SourceGitDir is '$tagCommit'; the manifest pins $commit"
    }
    $time = Invoke-Captured $git @('-C', $SourceGitDir, 'show', '-s', '--format=%ct', $commit)
    if ($time.ExitCode -ne 0) { throw "git show $commit failed: $($time.Stderr)" }
    $when = [System.DateTimeOffset]::FromUnixTimeSeconds([long]([System.Text.Encoding]::ASCII.GetString($time.Stdout).Trim()))
    $tree = Invoke-Captured $git @('-C', $SourceGitDir, 'ls-tree', '-r', '-z', '--full-tree', $commit)
    if ($tree.ExitCode -ne 0) { throw "git ls-tree $commit failed: $($tree.Stderr)" }
    $items = New-Object System.Collections.ArrayList
    foreach ($record in ([System.Text.Encoding]::UTF8.GetString($tree.Stdout) -split "`0")) {
        if ($record -eq '') { continue }
        if ($record -notmatch '^([0-7]{6}) (blob|tree|commit) ([0-9a-f]{40})\t(.+)$') { throw "git ls-tree printed '$record'" }
        if ($Matches[2] -ne 'blob') { throw "the source tree holds a $($Matches[2]) at $($Matches[4]) (a submodule cannot be archived as is)" }
        if ($Matches[1] -eq '120000') { Write-Host "    $($Matches[4]) is a symbolic link; archived as its target text, as git stores it" }
        [void]$items.Add(@{ Mode = $Matches[1]; Id = $Matches[3]; Path = $Matches[4] })
    }
    if ($items.Count -eq 0) { throw "the tree of $commit is empty" }
    foreach ($licence in @($doc.Files | Where-Object { $_.role -eq 'licence' })) {
        $hit = @($items | Where-Object { $_.Path -ceq $licence.path })
        if ($hit.Count -ne 1 -or $hit[0].Id -ne $licence.git_blob) {
            throw "the source tree has no $($licence.path) with the blob $($licence.git_blob) the manifest pins"
        }
    }
    $blobs = Read-GitBatch $git $SourceGitDir @($items | ForEach-Object { $_.Id } | Select-Object -Unique)

    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    [void](New-Item -ItemType Directory -Path $OutDir -Force)
    $target = Join-Path $OutDir $archive
    $partialZip = "$target.partial"
    if (Test-Path -LiteralPath $partialZip) { Remove-Item -LiteralPath $partialZip -Force }
    $stream = [System.IO.File]::Open($partialZip, [System.IO.FileMode]::CreateNew)
    try {
        $zip = New-Object System.IO.Compression.ZipArchive($stream, [System.IO.Compression.ZipArchiveMode]::Create, $true)
        try {
            foreach ($item in $items) {
                $entry = $zip.CreateEntry($prefix + $item.Path, [System.IO.Compression.CompressionLevel]::Optimal)
                $entry.LastWriteTime = $when
                $writer = $entry.Open()
                try { $bytes = [byte[]]$blobs[$item.Id]; $writer.Write($bytes, 0, $bytes.Length) } finally { $writer.Dispose() }
            }
        } finally { $zip.Dispose() }
    } finally { $stream.Dispose() }

    # Read back: every entry, its bytes the blob's, the two licences at the top.
    $check = [System.IO.Compression.ZipFile]::OpenRead($partialZip)
    try {
        if ($check.Entries.Count -ne $items.Count) { throw "the archive has $($check.Entries.Count) entries; the tree $($items.Count)" }
        foreach ($item in $items) {
            $entry = $check.GetEntry($prefix + $item.Path)
            if ($null -eq $entry) { throw "the archive lacks $prefix$($item.Path)" }
            $buffer = New-Object System.IO.MemoryStream
            $reader = $entry.Open()
            try { $reader.CopyTo($buffer) } finally { $reader.Dispose() }
            if ((Get-GitBlobId $buffer.ToArray()) -ne $item.Id) { throw "the archive's $prefix$($item.Path) is not blob $($item.Id)" }
        }
    } finally { $check.Dispose() }
    if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Force }
    Move-Item -LiteralPath $partialZip -Destination $target
    $zipSha = Get-Sha256Hex ([System.IO.File]::ReadAllBytes($target))
    Write-Host "    $target"
    Write-Host "    $($items.Count) files under $prefix, tag $tag = commit $commit, SHA-256 $zipSha"
    exit 0
}

# ---- the fetch ----

if (-not $OutDir) {
    $OutDir = if ($inCi -and $env:RUNNER_TEMP) { Join-Path $env:RUNNER_TEMP 'fxvad' } else { Join-Path $root 'target\windows-package\fxvad' }
}
$OutDir = Get-FullPath $OutDir
if ($isRepoManifest -and $inCi -and (Test-Inside $OutDir $root)) {
    throw "CI places driver bytes outside the repository and every cached path; -OutDir $OutDir is inside $root"
}
$marker = 'fetch-fxvad.out'
# -OutDir is replaced by every run: refuse one that holds anything but this script's own output
# (a stage passed by mistake would be deleted with crossfx.exe in it; pa5).
if (Test-Path -LiteralPath $OutDir) {
    $foreign = @(Get-ChildItem -LiteralPath $OutDir -Force | Where-Object { @('drivers', 'fetch-summary.txt', $marker) -notcontains $_.Name })
    if ($foreign.Count -gt 0) {
        throw "-OutDir $OutDir holds $($foreign[0].Name), which fetch-fxvad.ps1 did not make; every run replaces -OutDir, so name a folder of its own (never a stage) and copy its drivers\ into the stage"
    }
}
$partial = "$OutDir.partial"
$script:work = "$OutDir.work"
foreach ($d in @($OutDir, $partial, $script:work)) {
    if (Test-Path -LiteralPath $d) { Remove-Item -LiteralPath $d -Recurse -Force }
}
[void](New-Item -ItemType Directory -Path $partial)
[void](New-Item -ItemType Directory -Path $script:work)

# What a first-pin review needs even when a later step fails (pa1).
function Write-FetchSummary([string]$heading, $lines) {
    foreach ($line in $lines) { Write-Host "    $line" }
    if ($env:GITHUB_STEP_SUMMARY) {
        $all = @("### $heading", '', '```') + [string[]]$lines + @('```')
        [System.IO.File]::AppendAllLines($env:GITHUB_STEP_SUMMARY, [string[]]$all)
    }
}

$summary = New-Object System.Collections.ArrayList
$lfInf = $null
try {
    Write-Step "Fetching $($entries.Count) files pinned by $Manifest"
    foreach ($e in $entries) {
        $repository = if ($e.from -eq 'package') { $package.repository } else { $source.repository }
        $commit = if ($e.from -eq 'package') { $package.commit } else { $source.commit }
        $gitDir = if ($e.from -eq 'package') { $PackageGitDir } else { $SourceGitDir }
        # Step 1.
        $got = if ($FromDir) { Get-FromFolder $FromDir $e } elseif ($gitDir) { Get-FromGitDir $gitDir $commit $e } elseif ($local) {
            throw "step 1: no local source for $($e.from) files (-PackageGitDir / -SourceGitDir)"
        } else { Get-FromGitHub $repository $commit $e }
        $bytes = [byte[]]$got.Bytes
        Write-Host "    $($e.path) <- $($got.From)"

        # Step 2: size, then the git blob id, then the SHA-256 of the stored bytes.
        if ($bytes.Length -ne $e.size) { throw "step 2: $($e.path) is $($bytes.Length) bytes; the manifest says $($e.size)" }
        $blob = Get-GitBlobId $bytes
        if ($blob -ne $e.git_blob) { throw "step 2: $($e.path) has git blob $blob; the manifest says $($e.git_blob)" }
        $sha = Get-Sha256Hex $bytes
        if ($e.sha256 -eq '') {
            if (-not $FirstPin) { throw "step 2: the manifest pins no SHA-256 for $($e.path); only the first-pin job (-FirstPin) fetches it so" }
        } elseif ($sha -ne $e.sha256) {
            throw "step 2: $($e.path) has SHA-256 $sha; the manifest says $($e.sha256)"
        }

        # Step 2a: the INF placed as CRLF.
        $placed = $bytes
        if ($e.ContainsKey('placed_eol')) {
            $lfInf = $bytes
            $placed = ConvertTo-Crlf $bytes $e.path
            $placedSha = Get-Sha256Hex $placed
            $placedBlob = Get-GitBlobId $placed
            if ($placed.Length -ne $e.placed_size) { throw "step 2a: the placed $($e.path) is $($placed.Length) bytes; the manifest says $($e.placed_size)" }
            if ($e.placed_sha256 -eq '') {
                if (-not $FirstPin) { throw "step 2a: the manifest pins no placed_sha256 for $($e.path); only the first-pin job fetches it so" }
            } elseif ($placedSha -ne $e.placed_sha256) {
                throw "step 2a: the placed $($e.path) has SHA-256 $placedSha; the manifest says $($e.placed_sha256)"
            }
            if ($e.placed_git_blob -eq '') {
                if (-not $FirstPin) { throw "step 2a: the manifest pins no placed_git_blob for $($e.path); only the first-pin job fetches it so" }
            } elseif ($placedBlob -ne $e.placed_git_blob) {
                throw "step 2a: the placed $($e.path) has git blob $placedBlob; the manifest says $($e.placed_git_blob)"
            }
        }
        $target = Join-Path $partial ($e.install_as -replace '/', '\')
        [void](New-Item -ItemType Directory -Path (Split-Path -Parent $target) -Force)
        [System.IO.File]::WriteAllBytes($target, $placed)
        $line = "$($e.install_as)  stored: size $($bytes.Length), git_blob $blob, sha256 $sha"
        if ($e.ContainsKey('placed_eol')) { $line += "  placed (crlf): placed_size $($placed.Length), placed_sha256 $(Get-Sha256Hex $placed), placed_git_blob $(Get-GitBlobId $placed)" }
        [void]$summary.Add($line)
    }

    if ($Only -eq 'all') {
        $p = { param($role) Join-Path $partial ($byRole[$role].install_as -replace '/', '\') }
        $infPath = & $p 'inf'
        $sysPath = & $p 'sys'
        $catPath = & $p 'cat'

        # Step 3.
        Write-Step 'Step 3: Authenticode of the catalog and the driver'
        foreach ($file in @($catPath, $sysPath)) {
            $s = Test-FxvadSignature $file $signer
            if (-not $s.Ok) { throw "step 3: $file is not validly signed by '$signer': $($s.Detail)" }
            Write-Host "    $([System.IO.Path]::GetFileName($file)): $($s.Detail)"
        }

        # Step 4.
        $script:signTool = if ($TestHooks -and -not $SignTool) { 'fixture' } else { Find-SignTool }
        $probe = Join-Path $script:work 'lf-probe'
        if ($ProveLfRejected -or $ProbePolicies) {
            [void](New-Item -ItemType Directory -Path $probe -Force)
            [System.IO.File]::WriteAllBytes((Join-Path $probe ([System.IO.Path]::GetFileName($infPath))), $lfInf)
        }
        $lfPath = Join-Path $probe ([System.IO.Path]::GetFileName($infPath))
        # The probe first: it only reports, and its table is what a first-pin review needs when the
        # manifest's policy then fails step 4 (pa1).
        if ($ProbePolicies) {
            Write-Step 'Every signtool policy against the placed INF, the .sys and the LF form'
            foreach ($candidate in @('pa', 'kp', 'default')) {
                $cells = foreach ($file in @($infPath, $sysPath, $lfPath)) {
                    $r = Test-SignToolMember $candidate $catPath $file
                    "exit $($r.ExitCode)"
                }
                $row = "policy $($candidate.PadRight(7)) placed INF: $($cells[0]); .sys: $($cells[1]); LF INF: $($cells[2])"
                Write-Host "    $row"
                [void]$summary.Add($row)
            }
        }
        Write-Step "Step 4: catalog membership (signtool policy $policy)"
        Assert-Catalog $catPath $infPath $sysPath
        if ($ProveLfRejected) {
            Write-Step 'Step 4, proved: the INF''s LF form must fail the same check'
            $r = Test-SignToolMember $policy $catPath $lfPath
            if ($r.Ok) { throw "step 4: signtool verify /$policy accepts the INF's LF form, which the catalog does not cover; this policy cannot tell a mismatching file (D27)" }
            Write-Host "    signtool rejects the LF form (exit $($r.ExitCode))"
            [void]$summary.Add("step 4 proved: policy $policy rejects the INF's LF form (exit $($r.ExitCode))")
        }

        # Step 5.
        Write-Step 'Step 5: the INF''s facts'
        Assert-InfFacts ([System.IO.File]::ReadAllBytes($infPath)) $byRole['inf']
        Write-Host "    DriverVer $($byRole['inf'].driver_ver), CatalogFile.$($byRole['inf'].models) $($byRole['inf'].catalog), Provider $($byRole['inf'].provider), $($byRole['inf'].hardware_id) / $($byRole['inf'].compatible_id)"
    }

    [System.IO.File]::WriteAllLines((Join-Path $partial 'fetch-summary.txt'), [string[]]$summary)
    [System.IO.File]::WriteAllLines((Join-Path $partial $marker), [string[]]@(
            'Made by packaging/windows/fetch-fxvad.ps1, which replaces this folder on every run.',
            'An installer build copies drivers\ into its stage; this file and fetch-summary.txt stay here.'))
    Move-Item -LiteralPath $partial -Destination $OutDir
} catch {
    if (Test-Path -LiteralPath $partial) { Remove-Item -LiteralPath $partial -Recurse -Force }
    if (($FirstPin -or $ProbePolicies) -and $summary.Count -gt 0) {
        Write-Step "The values this run got before it failed ($($_.Exception.Message))"
        Write-FetchSummary 'fxvad package: the run FAILED; the values it got' $summary
    }
    throw
} finally {
    if (Test-Path -LiteralPath $script:work) { Remove-Item -LiteralPath $script:work -Recurse -Force }
}

Write-Step "Placed in $OutDir"
Write-FetchSummary 'fxvad package' $summary
