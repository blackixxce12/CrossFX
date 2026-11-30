<#
.SYNOPSIS
    T-R9, the drift watch: compares what FxSound LLC's repositories hold now with what CrossFX
    pinned, and fails when they differ, so that a person reviews it.

.DESCRIPTION
    Driver design rev 3, section 2.10 (rev 2 section 2.10). Read-only: it reads GitHub's API
    through `gh api` and writes nothing but its report (and, in CI, the job summary). It compares:

      1  every watched folder of fxsound-app at the branch packaging/windows/fxvad/drift.toml names
         (the x64 and ARM64 driver folders): each file there must be a [[file]] of manifest.toml
         or a [[watch]] entry of drift.toml with the same size and git blob, and each of those must
         still be there;
      2  a changed or new INF there: whether its bytes hold CR, which step 2a of fetch-fxvad.ps1
         would refuse (section 2.10, D27); without CR, a bump re-derives placed_size and
         placed_sha256 in the first-pin job;
      3  manifest.toml's [package] tag and [source] tag: each still resolves to its pinned commit
         (the tags are lightweight and can move);
      4  the source repository's moving tag (drift.toml's source_moving_tag, "latest"): still the
         pinned commit;
      5  the source repository's tags: none of a higher version than the pinned one (a new driver
         release, for example the NX-fixed build of fxsound-driver#10, section 2.11).

    Nothing bumps itself and nothing here proves what ships (T-B1, T-B2, T-B9 and T-R7 do). A bump
    is a reviewed change (section 2.10).

    Outside CI it reads the network only with -AllowNetwork, and CROSSFX_FXVAD_NO_NETWORK=1 refuses
    every network read. -ApiFixtureDir answers each API call from a file instead (the fixture
    test, test-check-fxvad-drift.ps1); it is accepted only with a fixture -Manifest and -Watch,
    never with the repository's own files.

    Exit 0: no drift. Exit 1: drift (each finding printed), or any read that failed. Written for
    Windows PowerShell 5.1 (and PowerShell 7). ASCII only.

.EXAMPLE
    powershell -NoProfile -ExecutionPolicy Bypass -File packaging\windows\check-fxvad-drift.ps1
#>
[CmdletBinding()]
param(
    [string]$Manifest,
    [string]$Watch,
    [string]$ApiFixtureDir,
    [switch]$AllowNetwork
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'

$here = $PSScriptRoot
$repoManifest = Join-Path $here 'fxvad\manifest.toml'
$repoWatch = Join-Path $here 'fxvad\drift.toml'

function Get-FullPath([string]$path) {
    return [System.IO.Path]::GetFullPath($path).TrimEnd('\')
}

if (-not $Manifest) { $Manifest = $repoManifest }
if (-not $Watch) { $Watch = $repoWatch }
$Manifest = Get-FullPath $Manifest
$Watch = Get-FullPath $Watch
$isRepoFile = ($Manifest -ieq (Get-FullPath $repoManifest)) -or ($Watch -ieq (Get-FullPath $repoWatch))
$inCi = ($env:GITHUB_ACTIONS -eq 'true')

# The refusals come before anything is read.
if ($ApiFixtureDir -and $isRepoFile) {
    throw '-ApiFixtureDir answers the API from files and is accepted only with a fixture -Manifest and -Watch'
}
if (-not $ApiFixtureDir) {
    if ($env:CROSSFX_FXVAD_NO_NETWORK -eq '1') { throw 'CROSSFX_FXVAD_NO_NETWORK=1: no network read' }
    if (-not $inCi -and -not $AllowNetwork) {
        throw 'outside CI the drift check reads GitHub only with -AllowNetwork (the drift job runs it in CI)'
    }
}

# ---- the two files: manifest.toml's subset of TOML ----

function ConvertFrom-SubsetValue([string]$text, [string]$where) {
    if ($text -match '^"([^"\\]*)"\s*(#.*)?$') { return [string]$Matches[1] }
    if ($text -match "^'([^']*)'\s*(#.*)?$") { return [string]$Matches[1] }
    if ($text -match '^(-?[0-9]+)\s*(#.*)?$') { return [long]$Matches[1] }
    if ($text -match '^(true|false)\s*(#.*)?$') { return ($Matches[1] -eq 'true') }
    throw "${where}: a value outside the subset of TOML: $text"
}

function Read-Subset([string]$path, [string[]]$arrays) {
    $top = @{}
    $tables = @{}
    $lists = @{}
    foreach ($a in $arrays) { $lists[$a] = New-Object System.Collections.ArrayList }
    $current = $top
    $number = 0
    foreach ($line in [System.IO.File]::ReadAllLines($path, [System.Text.Encoding]::UTF8)) {
        $number++
        $where = "${path}:$number"
        $t = $line.Trim()
        if ($t -eq '' -or $t.StartsWith('#')) { continue }
        if ($t -match '^\[\[([A-Za-z0-9_]+)\]\]\s*(#.*)?$') {
            if (-not $lists.ContainsKey($Matches[1])) { throw "${where}: unknown array of tables [[$($Matches[1])]]" }
            $current = @{}
            [void]$lists[$Matches[1]].Add($current)
        } elseif ($t -match '^\[([A-Za-z0-9_]+)\]\s*(#.*)?$') {
            $name = $Matches[1]
            if ($tables.ContainsKey($name)) { throw "${where}: table [$name] twice" }
            $current = @{}
            $tables[$name] = $current
        } elseif ($t -match '^([A-Za-z0-9_]+)\s*=\s*(.+)$') {
            $key = $Matches[1]
            $value = ConvertFrom-SubsetValue $Matches[2].Trim() $where
            if ($current.ContainsKey($key)) { throw "${where}: key $key twice" }
            $current[$key] = $value
        } else {
            throw "${where}: a line outside the subset of TOML: $t"
        }
    }
    $result = @{ Top = $top; Tables = $tables }
    foreach ($a in $arrays) { $result[$a] = @($lists[$a]) }
    return $result
}

function Get-Field($table, [string]$key, [string]$what) {
    if (-not $table.ContainsKey($key)) { throw "$what has no $key" }
    return $table[$key]
}

function Assert-Hex([string]$value, [int]$length, [string]$what) {
    if ($value -notmatch "^[0-9a-f]{$length}$") { throw "${what}: '$value' is not $length lower-case hex digits" }
}

function Get-RepoSlug([string]$url) {
    if ($url -notmatch '^https://github\.com/([A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+)$') { throw "not a GitHub repository URL: $url" }
    return $Matches[1]
}

function Get-TagVersion([string]$name) {
    if ($name -match '^v?([0-9]+(\.[0-9]+){1,3})$') { return [version]$Matches[1] }
    return $null
}

$doc = Read-Subset $Manifest @('file')
$watchDoc = Read-Subset $Watch @('folder', 'watch')
if ((Get-Field $doc.Top 'schema' 'the manifest') -ne 1) { throw 'the manifest''s schema is not 1' }
if ((Get-Field $watchDoc.Top 'schema' 'drift.toml') -ne 1) { throw 'drift.toml''s schema is not 1' }
$package = Get-Field $doc.Tables 'package' 'the manifest'
$source = Get-Field $doc.Tables 'source' 'the manifest'
$upstream = Get-Field $watchDoc.Tables 'upstream' 'drift.toml'
$packageRepo = Get-RepoSlug (Get-Field $package 'repository' '[package]')
$sourceRepo = Get-RepoSlug (Get-Field $source 'repository' '[source]')
$packageTag = [string](Get-Field $package 'tag' '[package]')
$packageCommit = [string](Get-Field $package 'commit' '[package]')
$sourceTag = [string](Get-Field $source 'tag' '[source]')
$sourceCommit = [string](Get-Field $source 'commit' '[source]')
$branch = [string](Get-Field $upstream 'package_branch' '[upstream]')
$movingTag = [string](Get-Field $upstream 'source_moving_tag' '[upstream]')
Assert-Hex $packageCommit 40 '[package] commit'
Assert-Hex $sourceCommit 40 '[source] commit'
if ($branch -notmatch '^[A-Za-z0-9_./-]+$') { throw "[upstream] package_branch '$branch'" }
$pinnedVersion = Get-TagVersion $sourceTag
if ($null -eq $pinnedVersion) { throw "[source] tag '$sourceTag' is not a version tag" }

# What each watched path is pinned to: the manifest's package files, then drift.toml's entries.
$expected = @{}
foreach ($f in $doc.file) {
    if ((Get-Field $f 'from' 'a [[file]]') -ne 'package') { continue }
    $path = [string](Get-Field $f 'path' 'a [[file]]')
    Assert-Hex (Get-Field $f 'git_blob' "[[file]] $path") 40 "$path git_blob"
    $expected[$path] = @{ Size = [long](Get-Field $f 'size' "[[file]] $path"); Blob = [string]$f.git_blob; From = 'manifest.toml' }
}
foreach ($w in $watchDoc.watch) {
    $path = [string](Get-Field $w 'path' 'a [[watch]]')
    if ($expected.ContainsKey($path)) { throw "drift.toml watches $path, which manifest.toml pins already" }
    Assert-Hex (Get-Field $w 'git_blob' "[[watch]] $path") 40 "$path git_blob"
    $expected[$path] = @{ Size = [long](Get-Field $w 'size' "[[watch]] $path"); Blob = [string]$w.git_blob; From = 'drift.toml' }
}
$folders = @($watchDoc.folder | ForEach-Object { [string](Get-Field $_ 'path' 'a [[folder]]') })
if ($folders.Count -eq 0) { throw 'drift.toml names no [[folder]]' }
foreach ($path in $expected.Keys) {
    $parent = $path.Substring(0, $path.LastIndexOf('/'))
    if ($folders -notcontains $parent) { throw "$path is pinned, but its folder $parent is not watched" }
}

# ---- the API ----

function Get-FixtureName([string]$endpoint) {
    return (($endpoint -replace '[^A-Za-z0-9._-]', '_') + '.json')
}

function Invoke-Api([string]$endpoint) {
    if ($ApiFixtureDir) {
        $file = Join-Path $ApiFixtureDir (Get-FixtureName $endpoint)
        if (-not (Test-Path -LiteralPath $file)) { throw "gh api $endpoint failed: HTTP 404 (no fixture $(Get-FixtureName $endpoint))" }
        $text = [System.IO.File]::ReadAllText($file, [System.Text.Encoding]::UTF8)
    } else {
        $out = & gh api -H 'Accept: application/vnd.github+json' -H 'X-GitHub-Api-Version: 2022-11-28' $endpoint
        if ($LASTEXITCODE -ne 0) { throw "gh api $endpoint failed (exit $LASTEXITCODE)" }
        $text = ($out -join "`n")
    }
    return ($text | ConvertFrom-Json)
}

# A tag's commit: a lightweight tag names it, an annotated one names a tag object first.
function Resolve-TagCommit([string]$repo, [string]$tag) {
    $ref = Invoke-Api "repos/$repo/git/ref/tags/$tag"
    $object = $ref.object
    $hops = 0
    while ($object.type -eq 'tag') {
        if (++$hops -gt 4) { throw "$repo tag ${tag}: more than four tag objects" }
        $object = (Invoke-Api "repos/$repo/git/tags/$($object.sha)").object
    }
    if ($object.type -ne 'commit') { throw "$repo tag $tag names a $($object.type), not a commit" }
    return [string]$object.sha
}

$findings = New-Object System.Collections.ArrayList
$notes = New-Object System.Collections.ArrayList
function Add-Finding([string]$text) { [void]$findings.Add($text) }

# 1, 2: the watched folders.
foreach ($folder in $folders) {
    $listing = Invoke-Api "repos/$packageRepo/contents/${folder}?ref=$branch"
    $seen = @{}
    foreach ($entry in $listing) {
        $path = [string]$entry.path
        $seen[$path] = $true
        if ($entry.type -ne 'file') {
            Add-Finding "$folder at ${branch}: $path is a $($entry.type), which nothing pins"
            continue
        }
        if (-not $expected.ContainsKey($path)) {
            Add-Finding "$folder at ${branch}: $path (size $($entry.size), blob $($entry.sha)) is new: neither manifest.toml nor drift.toml pins it"
        } else {
            $want = $expected[$path]
            if ([string]$entry.sha -ne $want.Blob -or [long]$entry.size -ne $want.Size) {
                Add-Finding "$folder at ${branch}: $path is blob $($entry.sha), size $($entry.size); $($want.From) pins blob $($want.Blob), size $($want.Size)"
            } else {
                continue
            }
        }
        if ($path -match '\.inf$') {
            $blob = Invoke-Api "repos/$packageRepo/git/blobs/$($entry.sha)"
            if ($blob.encoding -ne 'base64') { throw "the blob of $path came as $($blob.encoding), not base64" }
            $bytes = [System.Convert]::FromBase64String(([string]$blob.content -replace '\s', ''))
            if ([System.Array]::IndexOf($bytes, [byte]13) -ge 0) {
                Add-Finding "$path at $branch holds CR bytes: fetch-fxvad.ps1's step 2a refuses an INF that is not stored with LF only, so the CRLF placement of D27 has to be reviewed before any bump (section 2.10)"
            } else {
                [void]$notes.Add("$path at $branch is stored with LF only ($($bytes.Length) bytes): a bump re-derives placed_size and placed_sha256 (and placed_git_blob) in the first-pin job (D27)")
            }
        }
    }
    foreach ($path in $expected.Keys) {
        if ($path.StartsWith("$folder/") -and -not $seen.ContainsKey($path)) {
            Add-Finding "$folder at ${branch}: $path, which $($expected[$path].From) pins, is gone"
        }
    }
}

# 3: the pinned tags.
foreach ($t in @(@($packageRepo, $packageTag, $packageCommit), @($sourceRepo, $sourceTag, $sourceCommit))) {
    $commit = Resolve-TagCommit $t[0] $t[1]
    if ($commit -ne $t[2]) { Add-Finding "$($t[0]) tag $($t[1]) is commit $commit now, not the pinned $($t[2])" }
}

# 4: the source repository's moving tag.
$moving = Resolve-TagCommit $sourceRepo $movingTag
if ($moving -ne $sourceCommit) {
    Add-Finding "$sourceRepo tag $movingTag is commit $moving now, not the pinned ${sourceCommit}: FxSound LLC may have released a new driver (section 2.11)"
}

# 5: a tag of a higher version in the source repository.
$tags = @(Invoke-Api "repos/$sourceRepo/tags?per_page=100")
$tagList = @(foreach ($t in $tags) { $t })
if ($tagList.Count -ge 100) { Add-Finding "$sourceRepo lists 100 tags or more; this check reads only the first page" }
foreach ($t in $tagList) {
    $v = Get-TagVersion ([string]$t.name)
    if ($null -ne $v -and $v -gt $pinnedVersion) {
        Add-Finding "$sourceRepo has tag $($t.name) (commit $($t.commit.sha)), a higher version than the pinned $sourceTag (section 2.11)"
    }
}

# ---- the report ----

$lines = New-Object System.Collections.ArrayList
[void]$lines.Add("fxvad drift check: $packageRepo at $branch ($($folders -join ', ')); $packageRepo tag $packageTag; $sourceRepo tags $sourceTag and $movingTag")
foreach ($n in $notes) { [void]$lines.Add("note: $n") }
if ($findings.Count -eq 0) {
    [void]$lines.Add('no drift: every watched file, tag and commit is as pinned')
} else {
    foreach ($f in $findings) { [void]$lines.Add("DRIFT: $f") }
    [void]$lines.Add("$($findings.Count) finding(s): review them; a bump is a reviewed change (design section 2.10)")
}
foreach ($l in $lines) { Write-Host $l }
if ($env:GITHUB_STEP_SUMMARY) {
    $summary = @('### fxvad drift (T-R9)', '', '```') + [string[]]$lines + @('```')
    [System.IO.File]::AppendAllLines($env:GITHUB_STEP_SUMMARY, [string[]]$summary)
}
if ($findings.Count -gt 0) { exit 1 }
exit 0
