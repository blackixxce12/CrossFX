<#
.SYNOPSIS
    The payload checks of build-windows.ps1 (driver design rev 3, section 7.3; rev 2, 6.4), as
    functions only: build-windows.ps1 dot-sources this file, and test-payload-checks.ps1 drives
    the same functions over made-up files (crates/crossfx-driver-setup/tests/payload_checks.rs).

.DESCRIPTION
    Each Assert-* function throws on the first failure, with the check's id (T-B2, T-B4, T-B4m,
    T-B5, T-B6, T-B7) at the start of its message, and prints one line when everything holds.
    Nothing here builds, installs or runs anything: the .msi's tables are read through
    WindowsInstaller.Installer's OpenDatabase(path, 0), read-only; images are decoded with
    System.Drawing; PE images and zip files are read as bytes.

    Written for Windows PowerShell 5.1. ASCII only.
#>

function Get-Sha256Hex([byte[]]$bytes) {
    $h = [System.Security.Cryptography.SHA256]::Create()
    try { return (-join ($h.ComputeHash($bytes) | ForEach-Object { $_.ToString('x2') })) } finally { $h.Dispose() }
}

function Get-FileSha256([string]$path) {
    return (Get-FileHash -LiteralPath $path -Algorithm SHA256).Hash.ToLowerInvariant()
}

# ------------------------------------------------- reads of files another process may hold open

# Reads of a file whose writer may still run: CrossFX's crash guard keeps guard.log open for
# appending for as long as it runs, a CrossFX started with its output redirected holds that log,
# and msiexec or a setup program may still hold its log. .NET's File.ReadAllText, ReadAllLines
# and ReadAllBytes open a file sharing it for reading only, which Windows refuses while another
# handle has it open for writing ("being used by another process"; CI run 47718871379, T-C15).
# These share it for reading, writing and deleting (the guard renames guard.log to guard.old.log),
# and decode text as ReadAllText does: UTF-8 unless a byte order mark says otherwise.
# driver-legs.ps1 reads every such file through them; test-payload-checks.ps1 holds a file open
# for appending in another process, as the guard does, and reads it through them.
function Open-SharedRead([string]$path) {
    return [System.IO.File]::Open($path, [System.IO.FileMode]::Open, [System.IO.FileAccess]::Read, [System.IO.FileShare]'ReadWrite, Delete')
}

function Read-SharedText([string]$path) {
    $stream = Open-SharedRead $path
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

function Read-SharedBytes([string]$path) {
    $stream = Open-SharedRead $path
    try {
        $buffer = New-Object System.IO.MemoryStream
        $stream.CopyTo($buffer)
        return , $buffer.ToArray()
    } finally {
        $stream.Dispose()
    }
}

# ---------------------------------------------------------------- the PE images' tables (T-B6)

# The parts of a PE image the checks read: its bytes, whether it is PE32+, its data directories
# and a map from a relative virtual address to a file offset.
function Read-PeImage([string]$path) {
    $bytes = [System.IO.File]::ReadAllBytes($path)
    $pe = [BitConverter]::ToInt32($bytes, 0x3C)
    if ([BitConverter]::ToUInt32($bytes, $pe) -ne 0x00004550) {
        throw "$path is not a Windows executable"
    }
    $coff = $pe + 4
    $sectionCount = [BitConverter]::ToUInt16($bytes, $coff + 2)
    $optionalSize = [BitConverter]::ToUInt16($bytes, $coff + 16)
    $optional = $coff + 20
    $is64 = ([BitConverter]::ToUInt16($bytes, $optional) -eq 0x20B)
    # The data directories follow the optional header's fixed part, 96 bytes for PE32 and 112 for
    # PE32+.
    $directories = $optional + $(if ($is64) { 112 } else { 96 })
    $directoryCount = [BitConverter]::ToUInt32($bytes, $directories - 4)
    $sections = $optional + $optionalSize
    $image = @{
        Path = $path
        Bytes = $bytes
        Is64 = $is64
        Directories = $directories
        DirectoryCount = $directoryCount
        Sections = $sections
        SectionCount = $sectionCount
    }
    return $image
}

# The file offset of a relative virtual address of $image.
function Get-PeOffset($image, [uint32]$rva) {
    $bytes = $image.Bytes
    for ($i = 0; $i -lt $image.SectionCount; $i++) {
        $header = $image.Sections + 40 * $i
        $virtual = [BitConverter]::ToUInt32($bytes, $header + 12)
        $size = [Math]::Max([BitConverter]::ToUInt32($bytes, $header + 8), [BitConverter]::ToUInt32($bytes, $header + 16))
        if ($rva -ge $virtual -and $rva -lt $virtual + $size) {
            return [int]($rva - $virtual + [BitConverter]::ToUInt32($bytes, $header + 20))
        }
    }
    throw "$($image.Path) has an address outside its sections"
}

# Data directory $index of $image as @(rva, size); @(0, 0) where the image has none.
function Get-PeDirectory($image, [int]$index) {
    if ($index -ge $image.DirectoryCount) {
        return @([uint32]0, [uint32]0)
    }
    $at = $image.Directories + 8 * $index
    return @([BitConverter]::ToUInt32($image.Bytes, $at), [BitConverter]::ToUInt32($image.Bytes, $at + 4))
}

function Get-PeString($image, [uint32]$rva) {
    $start = Get-PeOffset $image $rva
    $end = $start
    while ($image.Bytes[$end] -ne 0) {
        $end++
    }
    return [System.Text.Encoding]::ASCII.GetString($image.Bytes, $start, $end - $start)
}

# The DLLs a PE image imports, read from its import directory (directory 1:
# IMAGE_IMPORT_DESCRIPTORs, 20 bytes each, up to the one whose name is zero).
function Get-ImportedDlls([string]$path) {
    $image = Read-PeImage $path
    $names = New-Object System.Collections.Generic.List[string]
    $importRva = (Get-PeDirectory $image 1)[0]
    if ($importRva -eq 0) {
        return @()
    }
    for ($descriptor = Get-PeOffset $image $importRva; ; $descriptor += 20) {
        $nameRva = [BitConverter]::ToUInt32($image.Bytes, $descriptor + 12)
        if ($nameRva -eq 0) {
            break
        }
        $names.Add((Get-PeString $image $nameRva))
    }
    return $names.ToArray()
}

# The DLLs a PE image delay-loads (directory 13: IMAGE_DELAYLOAD_DESCRIPTORs, 32 bytes each, the
# name's address the second field, up to the one whose name is zero).
function Get-DelayLoadedDlls([string]$path) {
    $image = Read-PeImage $path
    $names = New-Object System.Collections.Generic.List[string]
    $delayRva = (Get-PeDirectory $image 13)[0]
    if ($delayRva -eq 0) {
        return @()
    }
    for ($descriptor = Get-PeOffset $image $delayRva; ; $descriptor += 32) {
        $nameRva = [BitConverter]::ToUInt32($image.Bytes, $descriptor + 4)
        if ($nameRva -eq 0) {
            break
        }
        $names.Add((Get-PeString $image $nameRva))
    }
    return $names.ToArray()
}

# The image's DependentLoadFlags, from its load configuration (directory 10): the 16 bits at
# offset 78 of IMAGE_LOAD_CONFIG_DIRECTORY64 (54 of the 32-bit one), what the linker's
# /DEPENDENTLOADFLAG writes; 0 where the structure is too short to hold it or there is none.
function Get-DependentLoadFlags([string]$path) {
    $image = Read-PeImage $path
    $configRva = (Get-PeDirectory $image 10)[0]
    if ($configRva -eq 0) {
        return 0
    }
    $at = Get-PeOffset $image $configRva
    $size = [BitConverter]::ToUInt32($image.Bytes, $at)
    $field = if ($image.Is64) { 78 } else { 54 }
    if ($size -lt $field + 2) {
        return 0
    }
    return [int][BitConverter]::ToUInt16($image.Bytes, $at + $field)
}

# The C runtime DLLs that come with the Visual C++ Redistributable and not with Windows.
function Get-RuntimeImports([string]$path) {
    return @(Get-ImportedDlls $path | Where-Object { $_ -match '^(vcruntime|msvcp|concrt)\d' })
}

# The KnownDLLs of Windows 10 1703 and later (HKLM\SYSTEM\CurrentControlSet\Control\Session
# Manager\KnownDLLs; the WOW64 and ARM64EC entries left out): the loader maps these from its
# own section objects and never searches an image's folder for them. With ntdll.dll, which every
# process has mapped before its first import, and the API sets (api-ms-*, ext-ms-*), which the
# loader resolves through its schema, never by a file search, they are the static imports an
# elevated helper may have (rev 2 section 3.2.1, "DLL loading"; T-B6).
$KnownDlls = @(
    'advapi32.dll', 'clbcatq.dll', 'combase.dll', 'comdlg32.dll', 'coml2.dll', 'difxapi.dll',
    'gdi32.dll', 'gdiplus.dll', 'imagehlp.dll', 'imm32.dll', 'kernel32.dll', 'msctf.dll',
    'msvcrt.dll', 'normaliz.dll', 'nsi.dll', 'ole32.dll', 'oleaut32.dll', 'rpcrt4.dll',
    'sechost.dll', 'setupapi.dll', 'shcore.dll', 'shell32.dll', 'shlwapi.dll', 'user32.dll',
    'wldap32.dll', 'ws2_32.dll'
)
# Beyond the KnownDLLs, the allowed list: ntdll.dll and bcryptprimitives.dll. The latter is the
# Windows system DLL Rust's standard library takes its random seed from (ProcessPrng); it lives
# in System32 only and is loaded there under DependentLoadFlags 0x800 (LOAD_LIBRARY_SEARCH_SYSTEM32).
# A new static import that is neither fails the build: delay-load it (crossfx_hardening::dll::
# DELAY_LOADED and the helper's build script), or, if it has to be static, add it here with the
# reason.
$AllowedStaticImports = @('ntdll.dll', 'bcryptprimitives.dll')

# crossfx_hardening::dll::DELAY_LOADED, read from its source: the one list (a test holds the
# helper's build script to it as well).
function Get-HardeningDelayLoaded([string]$repoRoot) {
    $source = [System.IO.File]::ReadAllText((Join-Path $repoRoot 'crates\crossfx-hardening\src\dll.rs'))
    $m = [regex]::Match($source, 'pub const DELAY_LOADED: \[&str; (\d+)\] = \[([^\]]*)\];')
    if (-not $m.Success) {
        throw 'crates\crossfx-hardening\src\dll.rs has no DELAY_LOADED list'
    }
    $names = @([regex]::Matches($m.Groups[2].Value, '"([^"]+)"') | ForEach-Object { $_.Groups[1].Value })
    if ($names.Count -ne [int]$m.Groups[1].Value -or $names.Count -eq 0) {
        throw "crossfx_hardening::dll::DELAY_LOADED was not read whole"
    }
    return $names
}

# The APO helper's delay-loaded DLLs, read from crates\crossfx-apo-setup\build.rs (its own
# DELAY_LOADED, two DLLs: cfgmgr32.dll and wtsapi32.dll).
function Get-ApoSetupDelayLoaded([string]$repoRoot) {
    $source = [System.IO.File]::ReadAllText((Join-Path $repoRoot 'crates\crossfx-apo-setup\build.rs'))
    $m = [regex]::Match($source, 'const DELAY_LOADED: \[&str; (\d+)\] = \[([^\]]*)\];')
    if (-not $m.Success) {
        throw 'crates\crossfx-apo-setup\build.rs has no DELAY_LOADED list'
    }
    $names = @([regex]::Matches($m.Groups[2].Value, '"([^"]+)"') | ForEach-Object { $_.Groups[1].Value })
    if ($names.Count -ne [int]$m.Groups[1].Value -or $names.Count -eq 0) {
        throw 'the APO helper''s DELAY_LOADED list was not read whole'
    }
    return $names
}

# The APO build constants of crates\crossfx-core\src\apo.rs (R4-D45; SEC-13/TECH-20).
function Get-ApoBuildConstants([string]$repoRoot) {
    $source = [System.IO.File]::ReadAllText((Join-Path $repoRoot 'crates\crossfx-core\src\apo.rs'))
    $result = @{}
    foreach ($name in @('APO_SHIPPED', 'APO_DEFAULT_ON')) {
        $m = [regex]::Match($source, "pub const $name\s*:\s*bool\s*=\s*(true|false)\s*;")
        if (-not $m.Success) {
            throw "crates\crossfx-core\src\apo.rs has no pub const ${name}: bool"
        }
        $result[$name] = ($m.Groups[1].Value -eq 'true')
    }
    $mic = [regex]::Match($source, 'pub const MIC_APO\s*:\s*MicApo\s*=\s*MicApo::(Default|CommunicationsOnly|None)\s*;')
    if (-not $mic.Success) { throw 'crates\crossfx-core\src\apo.rs has no pub const MIC_APO: MicApo' }
    $map = @{ Default = 'default'; CommunicationsOnly = 'communications_only'; None = 'none' }
    $result['MIC_APO'] = $map[$mic.Groups[1].Value]
    $ref = [regex]::Match($source, 'pub const REF_ROLE\s*:\s*RefRole\s*=\s*RefRole::(Console|Communications|Unknown)\s*;')
    if (-not $ref.Success) { throw 'crates\crossfx-core\src\apo.rs has no pub const REF_ROLE: RefRole' }
    $rmap = @{ Console = 'console'; Communications = 'communications'; Unknown = 'unknown' }
    $result['REF_ROLE'] = $rmap[$ref.Groups[1].Value]
    $browser = [regex]::Match($source, 'pub const BROWSER_RAW\s*:\s*BrowserRaw\s*=\s*BrowserRaw::(True|False|Unknown)\s*;')
    if (-not $browser.Success) { throw 'crates\crossfx-core\src\apo.rs has no pub const BROWSER_RAW: BrowserRaw' }
    $bmap = @{ True = 'true'; False = 'false'; Unknown = 'unknown' }
    $result['BROWSER_RAW'] = $bmap[$browser.Groups[1].Value]
    return $result
}

# The APO helper embeds assets\windows\crossfx-apo-setup.exe.manifest with asInvoker (never
# requireAdministrator): read back from the source manifest and from the binary's bytes.
function Assert-ApoHelperManifest([string]$helper, [string]$manifest = '') {
    if (-not $manifest) {
        $root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '..\..')).Path
        $manifest = Join-Path $root 'assets\windows\crossfx-apo-setup.exe.manifest'
    }
    if (-not (Test-Path -LiteralPath $manifest -PathType Leaf)) {
        throw "T-B6: the APO helper manifest $manifest does not exist"
    }
    $text = [System.IO.File]::ReadAllText($manifest)
    if ($text -notmatch '<requestedExecutionLevel\s+level="asInvoker"') {
        throw "T-B6: $manifest does not request asInvoker"
    }
    if ($text -match 'requireAdministrator') {
        throw "T-B6: $manifest requests requireAdministrator"
    }
    $bytes = [System.IO.File]::ReadAllBytes($helper)
    $ascii = [System.Text.Encoding]::ASCII.GetString($bytes)
    if (-not $ascii.Contains('asInvoker')) {
        throw "T-B6: $(Split-Path -Leaf $helper) carries no asInvoker manifest"
    }
    if ($ascii.Contains('requireAdministrator')) {
        throw "T-B6: $(Split-Path -Leaf $helper) carries a requireAdministrator manifest"
    }
    Write-Host "T-B6 $(Split-Path -Leaf $helper): manifest asInvoker"
}

# Why a helper's --version output is not the APO helper's of $treeVersion, or $null:
# "crossfx-apo-setup <version>" (the helper prints its package version; the build script holds
# the same tree version as crossfx).
function Get-ApoHelperVersionProblem([string]$said, [string]$treeVersion) {
    if ($said -cne "crossfx-apo-setup $treeVersion") {
        return "it says '$said', not 'crossfx-apo-setup $treeVersion'"
    }
    return $null
}

# The DLLs among an image's static imports (lower case) that an elevated helper may not have:
# neither a KnownDLL, an API set nor on the allowed list.
function Get-StrayImports([string[]]$static, [string[]]$AlsoAllowed = @()) {
    $allowed = @($KnownDlls + $AllowedStaticImports + @($AlsoAllowed | ForEach-Object { $_.ToLowerInvariant() }))
    return @($static | Where-Object { $_ -notmatch '^(api|ext)-ms-' -and $allowed -notcontains $_ })
}

# T-B6 for an image that runs elevated or inside msiexec: no C runtime DLL; DependentLoadFlags
# 0x800 (crossfx_hardening::dll::DEPENDENT_LOAD_FLAG); with -DelayLoaded, those DLLs delay-loaded
# and not imported statically, and every static import a KnownDLL, an API set or on the allowed
# list (with -AlsoAllowed added for that image).
function Assert-HardenedImage([string]$path, [string[]]$DelayLoaded = @(), [string[]]$AlsoAllowed = @()) {
    $name = Split-Path -Leaf $path
    $runtime = @(Get-RuntimeImports $path)
    if ($runtime.Count -gt 0) {
        throw "T-B6: $name needs $($runtime -join ', '); it must link the C runtime statically"
    }
    $flags = Get-DependentLoadFlags $path
    if ($flags -ne 0x800) {
        throw ("T-B6: $name has DependentLoadFlags 0x{0:x}, not 0x800 (/DEPENDENTLOADFLAG:0x800, LOAD_LIBRARY_SEARCH_SYSTEM32)" -f $flags)
    }
    $static = @(Get-ImportedDlls $path | ForEach-Object { $_.ToLowerInvariant() })
    $delayed = @(Get-DelayLoadedDlls $path | ForEach-Object { $_.ToLowerInvariant() })
    $stray = @(Get-StrayImports $static $AlsoAllowed)
    if ($stray.Count -gt 0) {
        throw "T-B6: $name imports $($stray -join ', ') statically: neither a KnownDLL, an API set nor on the allowed list"
    }
    # Each listed DLL is delay-loaded, never imported statically: nothing of theirs may load before
    # the helper's first call restricts the search. A listed DLL the image does not import at all is
    # refused too: the linker dropped its /DELAYLOAD with LNK4199, so the list no longer says what
    # the image does (wave 5 dropped wintrust.dll and crypt32.dll for that reason).
    foreach ($dll in $DelayLoaded) {
        if ($static -contains $dll) {
            throw "T-B6: $name imports $dll statically; crossfx_hardening::dll::DELAY_LOADED has it delay-loaded"
        }
    }
    if ($DelayLoaded.Count -gt 0 -and @($DelayLoaded | Where-Object { $delayed -contains $_ }).Count -eq 0) {
        throw "T-B6: $name delay-loads none of $($DelayLoaded -join ', ')"
    }
    $unused = @($DelayLoaded | Where-Object { $delayed -notcontains $_ })
    if ($unused.Count -gt 0) {
        throw "T-B6: $name does not import $($unused -join ', '): drop it from crossfx_hardening::dll::DELAY_LOADED and the helper's build script (LNK4199)"
    }
    Write-Host ("T-B6 {0}: DependentLoadFlags 0x{1:x}; static: {2}; delay-loaded: {3}" -f $name, $flags, ($static -join ', '), ($delayed -join ', '))
}

# ------------------------------------------------------------------------ the artwork (T-B5)

# FxSound LLC's artwork that this tree once had, by SHA-256 of the file and of each decoded frame
# ("<width>x<height>:" and the SHA-256 of that text and the frame's 32-bit ARGB pixels, row by
# row; Get-ImagePixelHashes). Read from the repository's history: the old icon
# assets/windows/fxsound.ico (dropped in 09231dc), assets/images/fxsound.png and fxsound_large.png
# (82d4223), "FxSound Logo*", "FxSound * Bars*" and logo-* (4e0f1e8), the old tray icons
# com.fxsound.FxSound-*.svg (09231dc). No shipped image may equal any of them (rev 2 T-B5).
$FxSoundArtworkFiles = @(
    '627158237fcd0ff42bed4f1729b82b9a3ca3dd4e553da097c6fe661e7d99305d', # FxSound Black Bars.svg
    '08bd130fe16001fe4a8f98a10845d7da40f89bc4a8ede3b98c4fcd5a167f56a6', # FxSound Logo White.png
    'f1d2481348a038d0c1053672d1b1f8ea372b7dc47fb7568b1cce1fc52c412d13', # FxSound Logo.svg, logo-white.svg
    'b733e889be846984eef09ff65a82bda265a53b719abb78afa817c886597be795', # FxSound White Bars.png
    '7f0e1e878f9d9f1356b49f23452e35720153537baee49817ff2d0201211325cc', # FxSound White Bars.svg
    '1ac91fe2dbe264e1973234a1e6b12464aab42eec57683b6a9bb36697ce6d2c04', # com.fxsound.FxSound-off.svg
    'c167c5c7ccd266d514eb4d879dfa40d979994a35abc6f7c142498618182b0699', # com.fxsound.FxSound-on.svg
    '2bd17b9af48e7087afb967d8fcbc927f21e871b53210f69a599bbdec953a7df4', # com.fxsound.FxSound-processing.svg
    'e46965906259fcd0089ef0ca8ca803e398b0fe096342788c26c2ac2b847da199', # fxsound.ico
    'd77d29f4b45d44bb1372ebe8a5300bd7440c07d0574574d9e8ef74e01ebe9d45', # fxsound.png
    '434580d31ef3274c57d7045799c77378179851ab22ca4b661bd6e89a9eee78cf', # fxsound_large.png
    'c00f511bb9663f094cb2a09f6d8c04e978fa5d4c427aec95f33429319d23a344', # logo-black.svg
    'cb6d3f8cf9a8243c248f1bb1bff4e3e404037664871041c52297b964c017d047', # logo-blue.svg
    '0b0bc9bacd6231d5d8fe214266b3d1a6bd0a33c244555241f06f271908249c16', # logo-red.png
    '380110fc87606d531d9e4856214a8ef44135dba6c64b9ff1cdb5237b220439f7', # logo-red.svg
    '4a624f691ac7c3adf48203de334e19e4121651aff94b9c279ec3a1af0a967608'  # logo-white.png
)
$FxSoundArtworkPixels = @(
    '701x101:392763c8347bf1783f3a4fd4f61c3437237f948bfdb47aadc234fb12b2cc6cda', # FxSound Logo White.png
    '300x220:7e6194e30e5599e495a43d730ec1e2420908575b61bc54ef0bb1562356720789', # FxSound White Bars.png
    '16x16:ae24400475b70aa16699ec41aa72745d21c9518afd922cb7a4ad7ebaf70261d8',   # fxsound.ico
    '24x24:2a285b3256a0cd952bf4a1b22102ea2d595477aaeabf954c0a4834d816e743c1',   # fxsound.ico
    '32x32:2516a068fad92b0c8908c07f2727909a7bcdf83163104b00e734910c5399d5e5',   # fxsound.ico
    '48x48:b6519d66a6fb29e31ca6dd2eaf6fbc3107bfa9021770d4b606010eaf9dbe0696',   # fxsound.ico
    '64x64:7551155947940bce49cf60d4550b6c0a7c860aaa8515b02bdf57645ab72bf5f2',   # fxsound.ico
    '128x128:239153c9a8c471e7c909b237120a081ffa41c77682e3f762c069d3a883874131', # fxsound.ico
    '256x256:3482158ab391fbf09b859171cf581d45515e96abb6eedae3311468c0da0a8623', # fxsound.ico, fxsound_large.png
    '32x32:23ff8f104880595240a8b47c0b33cb2d5cdd998732d1b1c0ce526042ce85d3ac',   # fxsound.png
    '266x40:a68013b72765ac8a0338c235522b654751180353a36ec2752d81243aa9af4089',  # logo-red.png
    '266x40:65077f26da5c54ac80b2dbb8796c72fd447221689cfe36588912b5e02ad75046'   # logo-white.png
)

function Get-BitmapPixelHash([System.Drawing.Bitmap]$bitmap) {
    $w = $bitmap.Width
    $h = $bitmap.Height
    $copy = New-Object System.Drawing.Bitmap $w, $h, ([System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
    try {
        $g = [System.Drawing.Graphics]::FromImage($copy)
        try {
            $g.CompositingMode = [System.Drawing.Drawing2D.CompositingMode]::SourceCopy
            $g.DrawImage($bitmap, 0, 0, $w, $h)
        } finally {
            $g.Dispose()
        }
        $rect = New-Object System.Drawing.Rectangle 0, 0, $w, $h
        $data = $copy.LockBits($rect, [System.Drawing.Imaging.ImageLockMode]::ReadOnly, [System.Drawing.Imaging.PixelFormat]::Format32bppArgb)
        try {
            $pixels = New-Object byte[] ($w * $h * 4)
            for ($y = 0; $y -lt $h; $y++) {
                [System.Runtime.InteropServices.Marshal]::Copy([IntPtr]($data.Scan0.ToInt64() + $y * $data.Stride), $pixels, $y * $w * 4, $w * 4)
            }
        } finally {
            $copy.UnlockBits($data)
        }
        # The SHA-256 of "<w>x<h>:" followed by the pixels, without joining two arrays.
        $head = [System.Text.Encoding]::ASCII.GetBytes("${w}x${h}:")
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try {
            [void]$sha.TransformBlock($head, 0, $head.Length, $null, 0)
            [void]$sha.TransformFinalBlock($pixels, 0, $pixels.Length)
            $digest = -join ($sha.Hash | ForEach-Object { $_.ToString('x2') })
        } finally {
            $sha.Dispose()
        }
        return "${w}x${h}:$digest"
    } finally {
        $copy.Dispose()
    }
}

function Test-PngSignature([byte[]]$bytes) {
    return ($bytes.Length -ge 8 -and $bytes[0] -eq 0x89 -and $bytes[1] -eq 0x50 -and $bytes[2] -eq 0x4E -and $bytes[3] -eq 0x47)
}

function Get-DecodedPixelHash([byte[]]$bytes) {
    $stream = New-Object System.IO.MemoryStream (, $bytes)
    try {
        $bitmap = New-Object System.Drawing.Bitmap $stream
        try { return (Get-BitmapPixelHash $bitmap) } finally { $bitmap.Dispose() }
    } finally {
        $stream.Dispose()
    }
}

# The decoded-pixel hashes of an image: one for a PNG, BMP, GIF or JPEG; one per frame of an
# .ico (each frame a PNG, or a DIB decoded as a one-frame icon). None for an SVG, which T-B5
# compares by its bytes.
function Get-ImagePixelHashes([string]$path) {
    Add-Type -AssemblyName System.Drawing
    $bytes = [System.IO.File]::ReadAllBytes($path)
    $out = New-Object System.Collections.Generic.List[string]
    $extension = [System.IO.Path]::GetExtension($path).ToLowerInvariant()
    if ($extension -eq '.ico' -or $extension -eq '.cur') {
        if ($bytes.Length -lt 6 -or [BitConverter]::ToUInt16($bytes, 0) -ne 0) {
            throw "T-B5: $path is not an icon"
        }
        $count = [BitConverter]::ToUInt16($bytes, 4)
        for ($i = 0; $i -lt $count; $i++) {
            $entry = 6 + 16 * $i
            $size = [BitConverter]::ToInt32($bytes, $entry + 8)
            $offset = [BitConverter]::ToInt32($bytes, $entry + 12)
            $frame = New-Object byte[] $size
            [Array]::Copy($bytes, $offset, $frame, 0, $size)
            if (Test-PngSignature $frame) {
                $out.Add((Get-DecodedPixelHash $frame))
            } else {
                # A one-frame icon of this entry, which System.Drawing.Icon decodes with its mask.
                $one = New-Object byte[] (22 + $size)
                [Array]::Copy($bytes, 0, $one, 0, 4)
                $one[4] = 1
                [Array]::Copy($bytes, $entry, $one, 6, 12)
                [Array]::Copy([BitConverter]::GetBytes([int]22), 0, $one, 18, 4)
                [Array]::Copy($frame, 0, $one, 22, $size)
                $stream = New-Object System.IO.MemoryStream (, $one)
                try {
                    $icon = New-Object System.Drawing.Icon $stream
                    try {
                        $bitmap = $icon.ToBitmap()
                        try { $out.Add((Get-BitmapPixelHash $bitmap)) } finally { $bitmap.Dispose() }
                    } finally {
                        $icon.Dispose()
                    }
                } finally {
                    $stream.Dispose()
                }
            }
        }
    } elseif (@('.png', '.bmp', '.gif', '.jpg', '.jpeg') -contains $extension) {
        $out.Add((Get-DecodedPixelHash $bytes))
    }
    return $out.ToArray()
}

# T-B5 over the images given: none may be FxSound LLC's artwork, by bytes or by pixels. The
# reference lists are FxSound LLC's above unless a test passes its own.
function Assert-NoFxSoundArtwork([string[]]$images, [string]$relativeTo = '', [string[]]$ReferenceFiles = $FxSoundArtworkFiles, [string[]]$ReferencePixels = $FxSoundArtworkPixels) {
    $checked = 0
    foreach ($path in $images) {
        $name = $path
        if ($relativeTo -and $path.StartsWith($relativeTo, [System.StringComparison]::OrdinalIgnoreCase)) {
            $name = $path.Substring($relativeTo.Length).TrimStart('\')
        }
        if ($ReferenceFiles -contains (Get-FileSha256 $path)) {
            throw "T-B5: $name is FxSound LLC's artwork, byte for byte"
        }
        foreach ($pixels in (Get-ImagePixelHashes $path)) {
            if ($ReferencePixels -contains $pixels) {
                throw "T-B5: $name has a frame of FxSound LLC's artwork ($pixels)"
            }
        }
        $checked++
    }
    Write-Host "T-B5: $checked images, none of them FxSound LLC's artwork"
}

# ---------------------------------------------------------------------------- the .msi's tables

# Reads columns of an .msi's table through the Windows Installer automation interface, which
# opens the database read-only and registers nothing: one string per row, or, with -Columns
# above 1, one array of strings per row.
function Get-MsiRows([string]$msi, [string]$query, [int]$Columns = 1) {
    $installer = New-Object -ComObject WindowsInstaller.Installer
    $database = $installer.GetType().InvokeMember('OpenDatabase', 'InvokeMethod', $null, $installer, @($msi, 0))
    $view = $database.GetType().InvokeMember('OpenView', 'InvokeMethod', $null, $database, @($query))
    $view.GetType().InvokeMember('Execute', 'InvokeMethod', $null, $view, $null) | Out-Null
    $rows = New-Object System.Collections.Generic.List[object]
    while ($true) {
        $record = $view.GetType().InvokeMember('Fetch', 'InvokeMethod', $null, $view, $null)
        if ($null -eq $record) {
            break
        }
        $cells = @(for ($c = 1; $c -le $Columns; $c++) {
                [string]$record.GetType().InvokeMember('StringData', 'GetProperty', $null, $record, @($c))
            })
        if ($Columns -eq 1) {
            $rows.Add($cells[0])
        } else {
            # A method's argument is never unrolled: the row goes in as one array.
            $rows.Add([object[]]$cells)
        }
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($record)
    }
    $view.GetType().InvokeMember('Close', 'InvokeMethod', $null, $view, $null) | Out-Null
    foreach ($com in @($view, $database, $installer)) {
        [void][System.Runtime.InteropServices.Marshal]::ReleaseComObject($com)
    }
    return , $rows.ToArray()
}

function Get-MsiColumn([string]$msi, [string]$query) {
    # The rows as strings, one by one (Get-MsiRows hands its array over whole).
    return (Get-MsiRows $msi $query)
}

# The long name of a Directory or File table's name column: "short|long", or "target:source"
# for a directory, whose target half is where it installs.
function Get-MsiLongName([string]$value) {
    $target = ($value -split ':')[0]
    return ($target -split '\|')[-1]
}

# The .msi's files as @{ '<folder>\<name>' (from INSTALLFOLDER down, lower case) = @{ Feature;
# Component; Directory } }: File joined with Component (Directory_) and FeatureComponents, and the
# folder followed up the Directory table to INSTALLFOLDER. A file outside INSTALLFOLDER or in no
# feature, or in two, fails.
function Read-MsiTables([string]$msi) {
    return @{
        Directory = (Get-MsiRows $msi 'SELECT `Directory`, `Directory_Parent`, `DefaultDir` FROM `Directory`' 3)
        Component = (Get-MsiRows $msi 'SELECT `Component`, `Directory_` FROM `Component`' 2)
        FeatureComponents = (Get-MsiRows $msi 'SELECT `Feature_`, `Component_` FROM `FeatureComponents`' 2)
        File = (Get-MsiRows $msi 'SELECT `File`, `Component_`, `FileName` FROM `File`' 3)
    }
}

# The same from the four tables' rows (Read-MsiTables), so that a test can give made-up ones.
function ConvertTo-MsiPayload([hashtable]$tables) {
    $parents = @{}
    foreach ($row in $tables.Directory) {
        $parents[$row[0]] = @{ Parent = $row[1]; Name = (Get-MsiLongName $row[2]) }
    }
    $componentDirectory = @{}
    foreach ($row in $tables.Component) {
        $componentDirectory[$row[0]] = $row[1]
    }
    $componentFeatures = @{}
    foreach ($row in $tables.FeatureComponents) {
        if ($componentFeatures.ContainsKey($row[1])) {
            throw "T-B2: the .msi's component $($row[1]) is in the features $($componentFeatures[$row[1]]) and $($row[0])"
        }
        $componentFeatures[$row[1]] = $row[0]
    }
    $payload = @{}
    foreach ($row in $tables.File) {
        $component = $row[1]
        $directory = $componentDirectory[$component]
        $parts = New-Object System.Collections.Generic.List[string]
        $d = $directory
        while ($d -and $d -ne 'INSTALLFOLDER') {
            if (-not $parents.ContainsKey($d)) {
                throw "T-B2: the .msi's file $($row[0]) is in $directory, outside CrossFX's folder"
            }
            $parts.Insert(0, $parents[$d].Name)
            $d = $parents[$d].Parent
        }
        if ($d -ne 'INSTALLFOLDER') {
            throw "T-B2: the .msi's file $($row[0]) is in $directory, outside CrossFX's folder"
        }
        $parts.Add((Get-MsiLongName $row[2]))
        $relative = (($parts | Where-Object { $_ -and $_ -ne '.' }) -join '\').ToLowerInvariant()
        if (-not $componentFeatures.ContainsKey($component)) {
            throw "T-B2: the .msi's file $relative is in no feature"
        }
        if ($payload.ContainsKey($relative)) {
            throw "T-B2: the .msi installs $relative twice"
        }
        $payload[$relative] = @{ Feature = $componentFeatures[$component]; Component = $component; Directory = $directory; File = $row[0] }
    }
    return $payload
}

function Get-MsiPayload([string]$msi) {
    return (ConvertTo-MsiPayload (Read-MsiTables $msi))
}

# T-B2 over a .msi's payload (Get-MsiPayload; $name for the messages): exactly the expected
# files, each in the expected feature; $expected = @{ '<relative path, lower case>' = '<feature>' }.
function Assert-MsiPayload([string]$name, [hashtable]$payload, [hashtable]$expected) {
    $problems = New-Object System.Collections.Generic.List[string]
    foreach ($path in $expected.Keys) {
        if (-not $payload.ContainsKey($path)) {
            $problems.Add("missing $path")
        } elseif ($payload[$path].Feature -ne $expected[$path]) {
            $problems.Add("$path in the feature $($payload[$path].Feature), not $($expected[$path])")
        }
    }
    foreach ($path in $payload.Keys) {
        if (-not $expected.ContainsKey($path)) {
            $problems.Add("unexpected $path (feature $($payload[$path].Feature))")
        }
    }
    if ($problems.Count -gt 0) {
        throw "T-B2: $name's tables are not the stage's: $($problems -join '; ')"
    }
    $byFeature = $payload.Values | Group-Object { $_.Feature } | ForEach-Object { "$($_.Name) $($_.Count)" }
    Write-Host "T-B2 ${name}: $($payload.Count) files by folder and name ($($byFeature -join ', '))"
}

# ------------------------------------------------------------------------- the payload checks

# The names nothing CrossFX builds may carry (rev 2 T-B2): FxSound LLC's own installer tools.
$ForeignToolPattern = '^(fxdevcon|dfxinstall|dfxsetupdrv)'
# The APO's files (1.2.0, R4-D43): fixed names under Program Files\CrossFX. The .new and .old
# suffixes are the installer staging and the previous copy the helper renames aside.
$ApoPattern = '(^|[-_.])apo([-_.]|$)|^(?i)crossfx_apo\.dll(\.new|\.old)?$|^(?i)crossfx-apo-setup\.exe$'

# T-B2 over a list of relative paths a payload holds: no FxSound LLC installer tool.
function Assert-NoForeignFiles([string]$what, [string[]]$paths) {
    foreach ($path in $paths) {
        $leaf = ($path -split '[\\/]')[-1]
        if ($leaf -match $ForeignToolPattern) {
            throw "T-B2: $what holds $path, an FxSound LLC installer tool"
        }
    }
}

# T-B4/T-B7 over the payloads that never carry the APO: the stage (and so the .zip), the lite
# edition, the gate kit and the Linux packages. In 1.2.0 only the edition installers carry
# crossfx_apo.dll.new and crossfx-apo-setup.exe (R4-D43).
function Assert-NoApoFiles([string]$what, [string[]]$paths) {
    foreach ($path in $paths) {
        $leaf = ($path -split '[\\/]')[-1]
        if ($leaf -match $ApoPattern -or $leaf -match '(?i)^crossfx_apo\.dll') {
            throw "T-B7: $what holds $path; the lite edition and the stage carry no APO files"
        }
    }
}

# The setup program's manifest (Inno's OutputManifestFile): @{ '<source path, lower case>' =
# '<SHA-256>' }.
function Read-InnoManifest([string]$path) {
    $lines = [System.IO.File]::ReadAllLines($path, [System.Text.Encoding]::UTF8)
    if ($lines.Count -lt 1) {
        throw "T-B2: $path is empty"
    }
    $header = $lines[0].Split("`t")
    $sourceColumn = [Array]::IndexOf($header, 'SourceFilename')
    $shaColumn = [Array]::IndexOf($header, 'SHA256Sum')
    if ($sourceColumn -lt 0 -or $shaColumn -lt 0) {
        throw "T-B2: $path has no SourceFilename and SHA256Sum columns: $($lines[0])"
    }
    $files = @{}
    foreach ($line in ($lines | Select-Object -Skip 1)) {
        if (-not $line) {
            continue
        }
        $cells = $line.Split("`t")
        $files[[System.IO.Path]::GetFullPath($cells[$sourceColumn]).ToLowerInvariant()] = $cells[$shaColumn].ToLowerInvariant()
    }
    return $files
}

# T-B2 over the setup program: the files compiled into it are exactly $expected (full paths), each
# with the SHA-256 the file has on disk, which is the stage's.
function Assert-InnoPayload([string]$setup, [string]$manifest, [string[]]$expected) {
    $name = Split-Path -Leaf $setup
    $packed = Read-InnoManifest $manifest
    $want = @{}
    foreach ($file in $expected) {
        $want[[System.IO.Path]::GetFullPath($file).ToLowerInvariant()] = $file
    }
    $problems = New-Object System.Collections.Generic.List[string]
    foreach ($key in $want.Keys) {
        if (-not $packed.ContainsKey($key)) {
            $problems.Add("missing $($want[$key])")
        } elseif ($packed[$key] -ne (Get-FileSha256 $want[$key])) {
            $problems.Add("$($want[$key]) packed with SHA-256 $($packed[$key]), not the staged file's")
        }
    }
    foreach ($key in $packed.Keys) {
        if (-not $want.ContainsKey($key)) {
            $problems.Add("unexpected $key")
        }
    }
    if ($problems.Count -gt 0) {
        throw "T-B2: $name's files are not the stage's: $($problems -join '; ')"
    }
    Assert-NoForeignFiles $name @($packed.Keys)
    Write-Host "T-B2 ${name}: $($packed.Count) files compiled in, each the staged file"
}

# The file's FileDescription, from its version information.
function Get-FileDescription([string]$path) {
    # Trimmed: Inno pads the version strings with spaces.
    return ([string][System.Diagnostics.FileVersionInfo]::GetVersionInfo($path).FileDescription).Trim()
}

# What T-B2, T-B4m, T-B7 and the driver-decline check read from a built .msi, read-only: its
# payload (Get-MsiPayload), its features, the names in its Binary table, its custom actions, the
# action targets, the relevant table rows and the FxvadBundled value it writes.
function Read-MsiFacts([string]$msi) {
    $targets = @{}
    $actionRows = Get-MsiRows $msi 'SELECT `Action`, `Target` FROM `CustomAction`' 2
    foreach ($row in $actionRows) {
        $targets[[string]$row[0]] = [string]$row[1]
    }
    # WiX emits the Condition table only when a feature carries condition rows (a build without
    # the driver feature has none); its absence is an empty table, not an error.
    $tables = @(Get-MsiColumn $msi 'SELECT `Name` FROM `_Tables`')
    $conditions = if ($tables -contains 'Condition') {
        @(Get-MsiRows $msi 'SELECT `Feature_`, `Level`, `Condition` FROM `Condition`' 3)
    } else {
        @()
    }
    return @{
        Payload = (Get-MsiPayload $msi)
        Features = @(Get-MsiColumn $msi 'SELECT `Feature` FROM `Feature`')
        FeatureRows = (Get-MsiRows $msi 'SELECT `Feature`, `Display`, `Level` FROM `Feature`' 3)
        Events = (Get-MsiRows $msi 'SELECT `Dialog_`, `Control_`, `Event`, `Argument`, `Condition`, `Ordering` FROM `ControlEvent`' 6)
        ControlConditions = (Get-MsiRows $msi 'SELECT `Dialog_`, `Control_`, `Action`, `Condition` FROM `ControlCondition`' 4)
        SecureProperties = @(([string]@(Get-MsiColumn $msi 'SELECT `Value` FROM `Property` WHERE `Property` = ''SecureCustomProperties''')[0]) -split ';')
        Binaries = @(Get-MsiColumn $msi 'SELECT `Name` FROM `Binary`')
        Actions = @(Get-MsiColumn $msi 'SELECT `Action` FROM `CustomAction`')
        Bundled = @(Get-MsiColumn $msi 'SELECT `Value` FROM `Registry` WHERE `Name` = ''FxvadBundled''')
        Targets = $targets
        RegLocator = (Get-MsiRows $msi 'SELECT `Signature_`, `Root`, `Key`, `Name`, `Type` FROM `RegLocator`' 5)
        Upgrade = (Get-MsiRows $msi 'SELECT `Attributes`, `ActionProperty` FROM `Upgrade`' 2)
        Conditions = $conditions
        InstallUISequence = (Get-MsiRows $msi 'SELECT `Action`, `Condition`, `Sequence` FROM `InstallUISequence`' 3)
        InstallExecuteSequence = (Get-MsiRows $msi 'SELECT `Action`, `Condition`, `Sequence` FROM `InstallExecuteSequence`' 3)
    }
}

# T-APO: the APO's item (1.3.0) in every .msi: the feature ApoEffect hidden and above the default
# install level, with no condition; APOCHOICE handed to the installation; ApoCommandLine in the
# wizard's sequence and ApoDecide in the installation's after MigrateFeatureStates, the second before
# InstallValidate and every APO step; the page ApoDlg reached from CustomizeDlg and VerifyReadyDlg by
# the event that wins (the highest Ordering of a button's NewDialog events), after the question and
# before the answer; its box enabled by the helper's answer alone; and the steps by ApoStep, never in
# an uninstall. Throws with a T-APO message on any mismatch.
function Assert-MsiApoItem([string]$name, [hashtable]$facts) {
    foreach ($required in @('ApoCommandLine', 'ApoOffer', 'ApoAnswer', 'ApoDecide', 'ApoRemove')) {
        if (@($facts.Actions) -cnotcontains $required) {
            throw "T-APO: $name has no $required custom action"
        }
    }
    $feature = @($facts.FeatureRows | Where-Object { [string]$_[0] -ceq 'ApoEffect' })
    if ($feature.Count -ne 1 -or [string]$feature[0][1] -ne '0' -or [string]$feature[0][2] -ne '101') {
        throw "T-APO: $name's feature ApoEffect is not hidden at level 101"
    }
    if (@($facts.Conditions | Where-Object { [string]$_[0] -ceq 'ApoEffect' }).Count -gt 0) {
        throw "T-APO: $name's feature ApoEffect has a condition of the package's own"
    }
    if (@($facts.SecureProperties) -cnotcontains 'APOCHOICE') {
        throw "T-APO: $name does not hand APOCHOICE to the installation (SecureCustomProperties)"
    }
    $row = {
        param($sequence, [string]$action)
        $rows = @($sequence | Where-Object { [string]$_[0] -ceq $action })
        if ($rows.Count -ne 1) { throw "T-APO: $name schedules $action $($rows.Count) times, not once" }
        return , $rows[0]
    }
    $execute = $facts.InstallExecuteSequence
    if ([int](& $row $facts.InstallUISequence 'ApoCommandLine')[2] -le [int](& $row $facts.InstallUISequence 'MigrateFeatureStates')[2]) {
        throw "T-APO: $name's ApoCommandLine does not follow MigrateFeatureStates"
    }
    $decide = [int](& $row $execute 'ApoDecide')[2]
    if ($decide -le [int](& $row $execute 'MigrateFeatureStates')[2] -or $decide -ge [int](& $row $execute 'InstallValidate')[2]) {
        throw "T-APO: $name's ApoDecide is not between MigrateFeatureStates and InstallValidate"
    }
    foreach ($step in @(@('ApoRunInit', 'register'), @('ApoRegister', 'register'), @('ApoRegisterRollback', 'register'), @('ApoRemove', 'remove'))) {
        $condition = [string](& $row $execute $step[0])[1]
        if (-not $condition.StartsWith("ApoStep = `"$($step[1])`" AND NOT REMOVE~=`"ALL`" AND WIX_NATIVE_MACHINE <> 43620", [System.StringComparison]::Ordinal)) {
            throw "T-APO: $name runs $($step[0]) on: $condition"
        }
    }
    foreach ($line in @(@('SetApoRegister', '[APORUNID][ApoSwitch]'), @('SetApoRemove', 'crossfx-apo-setup.exe" remove --render-only --restart-audio'))) {
        if (-not ([string]$facts.Targets[$line[0]]).EndsWith($line[1], [System.StringComparison]::Ordinal)) {
            throw "T-APO: $name's $($line[0]) does not end with $($line[1]): $($facts.Targets[$line[0]])"
        }
    }
    $change = 'NOT Installed OR WixUI_InstallMode = "Change"'
    foreach ($way in @(@('CustomizeDlg', 'Next', '1', 'ApoDlg'), @('VerifyReadyDlg', 'Back', $change, 'ApoDlg'),
            @('ApoDlg', 'Next', '1', 'VerifyReadyDlg'), @('ApoDlg', 'Back', '1', 'CustomizeDlg'))) {
        $last = @($facts.Events | Where-Object { [string]$_[0] -ceq $way[0] -and [string]$_[1] -ceq $way[1] -and
                [string]$_[2] -ceq 'NewDialog' -and [string]$_[4] -ceq $way[2] } |
                Sort-Object { [int]$_[5] } | Select-Object -Last 1 | ForEach-Object { [string]$_[3] })
        if ($last.Count -ne 1 -or $last[0] -cne $way[3]) {
            throw "T-APO: $name's $($way[0]) $($way[1]) leads to '$last', not $($way[3])"
        }
    }
    foreach ($call in @(@('CustomizeDlg', 'ApoOffer', 'ApoDlg'), @('ApoDlg', 'ApoAnswer', 'VerifyReadyDlg'))) {
        $next = @($facts.Events | Where-Object { [string]$_[0] -ceq $call[0] -and [string]$_[1] -ceq 'Next' })
        $does = @($next | Where-Object { [string]$_[2] -ceq 'DoAction' -and [string]$_[3] -ceq $call[1] } | ForEach-Object { [int]$_[5] })
        $goes = @($next | Where-Object { [string]$_[2] -ceq 'NewDialog' -and [string]$_[3] -ceq $call[2] } | ForEach-Object { [int]$_[5] })
        if ($does.Count -ne 1 -or $goes.Count -ne 1 -or $does[0] -ge $goes[0]) {
            throw "T-APO: $name's $($call[0]) does not run $($call[1]) before it opens $($call[2])"
        }
    }
    foreach ($want in @(@('Enable', 'ApoOffered'), @('Disable', 'NOT ApoOffered'))) {
        $found = @($facts.ControlConditions | Where-Object { [string]$_[0] -ceq 'ApoDlg' -and [string]$_[1] -ceq 'Install' -and
                [string]$_[2] -ceq $want[0] } | ForEach-Object { [string]$_[3] })
        if ($found.Count -ne 1 -or $found[0] -cne $want[1]) {
            throw "T-APO: $name's APO box has no $($want[0]) condition $($want[1])"
        }
    }
}

# The driver-decline fix (1.2.0) in a driver-bearing .msi: the Upgrade row migrates features (bit
# 0x200); the FxvadDeclined value is found as raw 64-bit (type 0x12); the Level conditions test
# FXVADDECLINED = "#1" and never the unquoted integer form; FxvadDeclinedState and FxvadDeclineNote
# exist and are scheduled after MigrateFeatureStates / before InstallFinalize in both sequences;
# the uninstaller's cmd.exe handles exits 0/3/4/15 with delayed expansion; and the forget outcome
# removes the FxvadDeclined marker too. Throws with a T-DRV message on any mismatch.
function Assert-MsiDriverDecline([string]$name, [hashtable]$facts) {
    $upgrade = @($facts.Upgrade | Where-Object { [string]$_[1] -eq 'WIX_UPGRADE_DETECTED' })
    if ($upgrade.Count -lt 1) {
        throw "T-DRV: $name has no Upgrade row for WIX_UPGRADE_DETECTED"
    }
    if ((([int]$upgrade[0][0]) -band 512) -eq 0) {
        throw "T-DRV: $name's Upgrade row for WIX_UPGRADE_DETECTED does not migrate features (attributes $($upgrade[0][0]))"
    }
    $locator = @($facts.RegLocator | Where-Object { [string]$_[0] -eq 'FxvadDeclinedValue' })
    if ($locator.Count -ne 1) {
        throw "T-DRV: $name has $($locator.Count) FxvadDeclinedValue registry searches, not 1"
    }
    $loc = $locator[0]
    if ([string]$loc[1] -ne '2' -or [string]$loc[2] -ne 'SOFTWARE\CrossFX' -or [string]$loc[3] -ne 'FxvadDeclined') {
        throw "T-DRV: $name's FxvadDeclinedValue search is not HKLM\SOFTWARE\CrossFX\FxvadDeclined: $($loc -join ' | ')"
    }
    $type = [int]$loc[4]
    if ((($type -band 16) -eq 0) -or (($type -band 2) -eq 0)) {
        throw "T-DRV: $name's FxvadDeclinedValue search type $type is not raw 64-bit (0x12)"
    }
    foreach ($level in @('0', '101')) {
        $rows = @($facts.Conditions | Where-Object { [string]$_[0] -eq 'FxvadDriver' -and [string]$_[1] -eq $level })
        if ($rows.Count -ne 1) {
            throw "T-DRV: $name has $($rows.Count) FxvadDriver level $level conditions, not 1"
        }
        $condition = [string]$rows[0][2]
        if ($condition.IndexOf('FXVADDECLINED = "#1" AND WIX_UPGRADE_DETECTED', [System.StringComparison]::Ordinal) -lt 0) {
            throw "T-DRV: $name's FxvadDriver level $level condition does not test FXVADDECLINED = `"#1`" on an upgrade: $condition"
        }
        if ($condition.IndexOf('FXVADDECLINED = 1', [System.StringComparison]::Ordinal) -ge 0) {
            throw "T-DRV: $name's FxvadDriver level $level condition still uses the integer form FXVADDECLINED = 1: $condition"
        }
    }
    $actions = @($facts.Actions)
    foreach ($required in @('FxvadDeclineNote', 'FxvadDeclinedState')) {
        if ($actions -cnotcontains $required) {
            throw "T-DRV: $name has no $required custom action"
        }
    }
    if (-not $facts.Targets.ContainsKey('FxvadDeclinedState') -or
        [string]$facts.Targets['FxvadDeclinedState'] -ne 'FxvadDeclinedState') {
        throw "T-DRV: $name's FxvadDeclinedState action is not the FxvadDeclinedState DLL entry"
    }
    if (-not $facts.Targets.ContainsKey('SetFxvadRemove')) {
        throw "T-DRV: $name has no SetFxvadRemove target"
    }
    $remove = [string]$facts.Targets['SetFxvadRemove']
    foreach ($part in @('/v:on', '!e!==15', '!e!==4 (%h forget)')) {
        if ($remove.IndexOf($part, [System.StringComparison]::Ordinal) -lt 0) {
            throw "T-DRV: $name's SetFxvadRemove lacks ${part}: $remove"
        }
    }
    if ($remove.IndexOf('if not errorlevel', [System.StringComparison]::Ordinal) -ge 0) {
        throw "T-DRV: $name's SetFxvadRemove still uses the old errorlevel ladder: $remove"
    }
    if (-not $facts.Targets.ContainsKey('SetFxvadForgetOutcome')) {
        throw "T-DRV: $name has no SetFxvadForgetOutcome target"
    }
    $forget = [string]$facts.Targets['SetFxvadForgetOutcome']
    if ($forget.IndexOf('FxvadDeclined', [System.StringComparison]::Ordinal) -lt 0 -or
        $forget.IndexOf('reg.exe delete', [System.StringComparison]::Ordinal) -lt 0) {
        throw "T-DRV: $name's FxvadForgetOutcome does not remove FxvadDeclined: $forget"
    }
    foreach ($sequence in @(
            @{ Name = 'InstallUISequence'; Rows = $facts.InstallUISequence },
            @{ Name = 'InstallExecuteSequence'; Rows = $facts.InstallExecuteSequence })) {
        $seqName = [string]$sequence.Name
        $rows = @($sequence.Rows)
        $migrate = @($rows | Where-Object { [string]$_[0] -eq 'MigrateFeatureStates' })
        $state = @($rows | Where-Object { [string]$_[0] -eq 'FxvadDeclinedState' })
        if ($migrate.Count -ne 1) {
            throw "T-DRV: $seqName has $($migrate.Count) MigrateFeatureStates rows, not 1"
        }
        if ($state.Count -ne 1) {
            throw "T-DRV: $seqName has $($state.Count) FxvadDeclinedState rows, not 1"
        }
        if ([string]$state[0][1] -ne 'WIX_UPGRADE_DETECTED AND NOT FXVADDECLINEDHANDLED') {
            throw "T-DRV: $seqName's FxvadDeclinedState condition is '$($state[0][1])'"
        }
        if ([int]$state[0][2] -le [int]$migrate[0][2]) {
            throw "T-DRV: $seqName's FxvadDeclinedState does not follow MigrateFeatureStates ($($state[0][2]) vs $($migrate[0][2]))"
        }
        if ($seqName -eq 'InstallExecuteSequence') {
            $note = @($rows | Where-Object { [string]$_[0] -eq 'FxvadDeclineNote' })
            if ($note.Count -ne 1) {
                throw "T-DRV: $seqName has $($note.Count) FxvadDeclineNote rows, not 1"
            }
            $want = '(NOT REMOVE OR (NOT Installed AND NOT REMOVE~="ALL")) AND NOT (&FxvadDriver=3) AND !FxvadDriver=2 AND NOT FXSOUNDINSTALLED AND WIX_NATIVE_MACHINE <> 43620 AND MsiNTProductType = 1'
            if ([string]$note[0][1] -ne $want) {
                throw "T-DRV: $seqName's FxvadDeclineNote condition is '$($note[0][1])'"
            }
        }
    }
    Write-Host "T-DRV ${name}: decline marker raw 64-bit, Level conditions quoted, state CA in both sequences, uninstaller exits 0/3/4/15"
}

# T-B2, T-B4m and T-B7 over a .msi's facts (Read-MsiFacts, or a test's made-up ones):
#   T-B2   exactly $expected's files, each in its feature (the package files in CrossFX since
#          1.2.1); the features CrossFX and ApoEffect (1.3.0), and FxvadDriver only in a build
#          with the driver; no FxSound LLC installer tool;
#   T-B4m  crossfx_msi_actions.dll (Binary CrossFxMsiActions) in every form (the APO actions need
#          it), WiX's Util actions once; CI-only actions (Ci*) in CI's server build and nowhere
#          else; FxvadBundled #1 with the driver, #0 without (D18);
#   T-B7   1.2.0's APO files in every x64 form (crossfx_apo.dll.new and crossfx-apo-setup.exe),
#          carrying the APO custom actions (ApoRunInit, ApoRegister, ApoRegisterRollback,
#          ApoUnhook, ApoRestartCheck) in every form; no old 1.1.0 "no APO" rule (R4-D43).
#   T-APO  the APO's item (Assert-MsiApoItem).
function Assert-MsiForm([string]$name, [hashtable]$facts, [hashtable]$expected, [switch]$WithDriver, [switch]$CiServer) {
    foreach ($required in @('crossfx-apo-setup.exe', 'crossfx_apo.dll.new')) {
        if (-not $expected.ContainsKey($required)) {
            throw "T-B7: $name's expected payload lacks the APO file $required"
        }
    }
    Assert-MsiPayload $name $facts.Payload $expected
    Assert-NoForeignFiles $name @($facts.Payload.Keys)
    $features = @($facts.Features | Sort-Object)
    $wantFeatures = @(@('CrossFX', 'ApoEffect') + $(if ($WithDriver) { @('FxvadDriver') } else { @() }) | Sort-Object)
    if (@(Compare-Object $wantFeatures $features).Count -gt 0) {
        throw "T-B2: $name's features are $($features -join ', '), not $($wantFeatures -join ', ')"
    }
    $binaries = @($facts.Binaries)
    $actions = @($facts.Actions)
    if ($binaries -notcontains 'CrossFxMsiActions') {
        throw "T-B4m: $name lacks crossfx_msi_actions.dll (Binary CrossFxMsiActions); every form carries it for the APO actions"
    }
    if (@($binaries | Where-Object { $_ -like 'Wix4UtilCA_*' }).Count -ne 1) {
        throw "T-B4m: $name does not carry WiX's Util custom actions once: $($binaries -join ', ')"
    }
    foreach ($requiredAction in @('ApoRunInit', 'ApoRegister', 'ApoRegisterRollback', 'ApoUnhook', 'ApoRestartCheck')) {
        if ($actions -cnotcontains $requiredAction) {
            throw "T-B7: $name has no $requiredAction custom action; every 1.2.0 x64 .msi carries the APO actions"
        }
    }
    foreach ($oldAction in @('ApoInstall', 'CrossFxApo', 'FxvadApoStep', 'APOREGISTER')) {
        if ($actions -ccontains $oldAction) {
            throw "T-B7: $name has the unknown old action $oldAction"
        }
    }
    $ciActions = @($actions | Where-Object { $_ -clike 'Ci*' })
    if ($CiServer -and $ciActions.Count -eq 0) {
        throw "T-B4m: $name is CI's server build but has no CI-only action"
    }
    if (-not $CiServer -and $ciActions.Count -gt 0) {
        throw "T-B4m: $name has CI-only actions ($($ciActions -join ', ')); it was built with CiServerDriverTest"
    }
    $bundled = @($facts.Bundled)
    $wantBundled = if ($WithDriver) { '#1' } else { '#0' }
    if ($bundled.Count -ne 1 -or $bundled[0] -ne $wantBundled) {
        throw "T-B4m: $name writes FxvadBundled = $($bundled -join ', '), not $wantBundled"
    }
    Assert-MsiApoItem $name $facts
    if ($WithDriver) {
        Assert-MsiDriverDecline $name $facts
    }
    Write-Host "T-B4m/T-B7 ${name}: features $($features -join ', '); binaries $($binaries -join ', '); $($actions.Count) custom actions, APO actions present$(if ($CiServer) { '' } else { ', no CI-only' })"
}

# T-B4: the .zip holds exactly the stage under its one top folder $base and nothing of the
# driver or the APO: no drivers\ folder, no fxvad* file, no license.rtf, no driver helper, no
# custom-action DLL, no crossfx_apo.dll(.new/.old) and no crossfx-apo-setup.exe (rev 2 T-B4,
# R4-D43). Read back from the archive.
function Assert-LiteZip([string]$zip, [string]$base, [string[]]$stagedRelative) {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $name = Split-Path -Leaf $zip
    $archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
    try {
        $entries = @($archive.Entries | Where-Object { $_.Name } | ForEach-Object { $_.FullName })
    } finally {
        $archive.Dispose()
    }
    foreach ($entry in $entries) {
        $leaf = ($entry -split '/')[-1]
        if ($entry -match '(?i)(^|/)drivers/' -or $leaf -match '(?i)^(fxvad|license\.rtf$|crossfx-driver-setup|crossfx_msi_actions)') {
            throw "T-B4: $name holds $entry; the lite edition carries no driver, no driver licence and no helper"
        }
    }
    Assert-NoForeignFiles $name $entries
    Assert-NoApoFiles $name $entries
    $wantEntries = @($stagedRelative | ForEach-Object { "$base/" + $_.Replace('\', '/') })
    $difference = @(Compare-Object ($wantEntries | Sort-Object) ($entries | Sort-Object))
    if ($difference.Count -gt 0) {
        throw "T-B4: $name is not the stage: $(($difference | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" }) -join '; ')"
    }
    Write-Host "T-B4 ${name}: $($entries.Count) files, the stage's"
}

# T-B4 over a built setup program's version information: CI's server build says so, the
# published one never does (crossfx.iss, VersionInfoDescription); nor does it say what the driver
# gate's second build for T-M10 says (-UpgradeTest), nor what the crash-test build for T-M8a says
# (-CrashTest).
$CiSetupDescription = 'CrossFX Setup (CI-only server test build, never published)'
# Inno keeps at most 60 characters of VersionInfoDescription (it cut a longer text short).
$UpgradeTestSetupDescription = 'CrossFX Setup (gate upgrade test, never published)'
$CrashTestSetupDescription = 'CrossFX Setup (crash-test build, never published)'
function Assert-SetupDescription([string]$setup, [switch]$CiServer, [switch]$UpgradeTest, [switch]$CrashTest) {
    $name = Split-Path -Leaf $setup
    $description = Get-FileDescription $setup
    if ($CiServer) {
        if ($description -cne $CiSetupDescription) {
            throw "T-B4: $name is CI's server build but says '$description'"
        }
    } elseif ($UpgradeTest) {
        if ($description -cne $UpgradeTestSetupDescription) {
            throw "T-B4: $name is the driver gate's upgrade test build but says '$description'"
        }
    } elseif ($CrashTest) {
        if ($description -cne $CrashTestSetupDescription) {
            throw "T-B4: $name is the crash-test build but says '$description'"
        }
    } elseif ($description -cne 'CrossFX Setup') {
        throw "T-B4: $name says '$description'; the published setup program is built without CiServerDriverTest"
    }
}

# --------------------------------------------------------------- the commit a build is of

# The commit a build, its build record and the gate's kit are of: the checked-out tree's HEAD
# (Commit), and GITHUB_SHA apart (DispatchedAt). A workflow_dispatch run with a ref - the gate's kit
# for a T-M8a repeat on a fixed commit (R4-2), packages.yml called by release.yml with ref: <tag> -
# builds the commit it checked out, while GITHUB_SHA names the head of the branch the run was
# started from: never the same thing. When git cannot name the tree's commit it throws in CI
# (-InCi: a build there is always of a checkout, and a record without its commit is worth nothing);
# elsewhere - GitHub's "Source code (zip)" of a release, a `git archive` tarball, which README.md
# documents as a way to build on Windows - the commit is the word 'unknown' (UnknownCommit) with a
# warning, as the staged-files check of build-windows.ps1 goes on without a commit outside CI
# (fix round 2 of wave 3b, v1-1). check-release-assets.sh refuses a release record whose sha= is not
# a full commit, so such a build can never be published.
$UnknownCommit = 'unknown'
function Get-BuildCommit([string]$root, [switch]$InCi) {
    $reason = $null
    $head = ''
    $git = Get-Command git -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $git) {
        $reason = "git is not on PATH: the commit of $root cannot be named"
    } else {
        $previous = $ErrorActionPreference
        $ErrorActionPreference = 'Continue'
        try {
            $head = (& $git.Source -C $root rev-parse --verify --quiet 'HEAD^{commit}' 2>$null | Out-String).Trim()
            $code = $LASTEXITCODE
        } finally {
            $ErrorActionPreference = $previous
        }
        if ($code -ne 0 -or $head -notmatch '^[0-9a-f]{40}([0-9a-f]{24})?$') {
            $reason = "git cannot name the checked-out commit of $root (exit code $code, '$head')"
        }
    }
    if ($reason) {
        if ($InCi) {
            throw $reason
        }
        Write-Warning "$reason; the build record says '$UnknownCommit' (not a git checkout, or no git)."
        $head = $UnknownCommit
    }
    return [pscustomobject]@{
        Commit = $head
        DispatchedAt = [string]$env:GITHUB_SHA
    }
}

# --------------------------------------------------------------- what a build may be given

# The manifest's top-level bundle = true | false (packaging\windows\fxvad\manifest.toml; the keys
# before its first table), a comment after the value allowed. The one rule every reader holds to:
# packages.yml's "Driver or not" step calls this function, and release.yml's "The driver or not"
# runs packaging/manifest-bundle.sh, which reads the same way (fix round 1 of wave 3b, pa3).
function Get-ManifestBundle([string]$manifest) {
    $values = @()
    foreach ($line in [System.IO.File]::ReadAllLines($manifest)) {
        $t = $line.Trim()
        if ($t.StartsWith('[')) {
            break
        }
        if ($t -match '^bundle\s*=') {
            if ($t -notmatch '^bundle\s*=\s*(true|false)\s*(#.*)?$') {
                throw "$manifest has a top-level bundle line that is not bundle = true or false: $t"
            }
            $values += ($Matches[1] -eq 'true')
        }
    }
    if ($values.Count -ne 1) {
        throw "$manifest has no single top-level bundle = true or false ($($values.Count) lines)"
    }
    return $values[0]
}

# ---------------------------------------------------------------- the APO release gate (R4-D45)

# Reads packaging\windows\apo\release-gate.toml strictly (the TOML subset it uses: top-level
# key = value, then [[check]] tables with key = value lines; basic and literal strings without
# escapes, booleans and whole numbers; comments on lines of their own). Returns @{ Schema;
# DefaultOn; EvidenceRoot; Checks = the list of check tables }. Any unknown key, table, row id,
# result value, wrong type or evidence path outside the record's evidence_root throws.
function Read-ApoReleaseGate([string]$path) {
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "the APO release gate record $path does not exist"
    }
    $top = @{}
    $checks = New-Object System.Collections.Generic.List[object]
    $current = $null
    $lineNo = 0
    foreach ($raw in [System.IO.File]::ReadAllLines($path)) {
        $lineNo++
        $t = $raw.Trim()
        if ($t -eq '' -or $t.StartsWith('#')) {
            continue
        }
        if ($t -eq '[[check]]') {
            $current = @{}
            $checks.Add($current)
            continue
        }
        if ($t.StartsWith('[')) {
            throw "release-gate.toml line ${lineNo}: unknown table $t"
        }
        $m = [regex]::Match($t, '^([A-Za-z0-9_]+)\s*=\s*(.*)$')
        if (-not $m.Success) {
            throw "release-gate.toml line ${lineNo}: not 'key = value': $t"
        }
        $key = $m.Groups[1].Value
        $value = $m.Groups[2].Value.Trim()
        if ($null -eq $current) {
            if ($top.ContainsKey($key)) {
                throw "release-gate.toml line ${lineNo}: duplicate key $key"
            }
            if (@('schema', 'default_on', 'evidence_root', 'mic_apo', 'ref_role', 'browser_raw') -notcontains $key) {
                throw "release-gate.toml line ${lineNo}: unknown top-level key $key"
            }
        } else {
            if ($current.ContainsKey($key)) {
                throw "release-gate.toml line ${lineNo}: duplicate key $key in a [[check]]"
            }
            if (@('id', 'result', 'evidence', 'notes', 'attempts', 'credited', 'failures', 'max_attempts') -notcontains $key) {
                throw "release-gate.toml line ${lineNo}: unknown check key $key"
            }
        }
        if ($value -match "^'([^']*)'$") {
            $parsed = $Matches[1]
        } elseif ($value -match '^"([^"\\]*)"$') {
            $parsed = $Matches[1]
        } elseif ($value -eq 'true') {
            $parsed = $true
        } elseif ($value -eq 'false') {
            $parsed = $false
        } elseif ($value -match '^[0-9]+$') {
            $parsed = [int64]$value
        } else {
            throw "release-gate.toml line ${lineNo}: unsupported value $value"
        }
        if ($null -eq $current) {
            $top[$key] = $parsed
        } else {
            $current[$key] = $parsed
        }
    }
    foreach ($key in @('schema', 'default_on', 'evidence_root', 'mic_apo', 'ref_role', 'browser_raw')) {
        if (-not $top.ContainsKey($key)) {
            throw "release-gate.toml has no top-level $key"
        }
    }
    if (-not ($top['schema'] -is [int64]) -or $top['schema'] -ne 1) {
        throw "release-gate.toml schema is not 1"
    }
    if (-not ($top['default_on'] -is [bool])) {
        throw "release-gate.toml default_on is not true or false"
    }
    if (-not ($top['mic_apo'] -is [string]) -or @('default', 'communications_only', 'none') -notcontains $top['mic_apo']) {
        throw "release-gate.toml mic_apo is not default, communications_only or none"
    }
    if (-not ($top['ref_role'] -is [string]) -or @('console', 'communications', 'unknown') -notcontains $top['ref_role']) {
        throw "release-gate.toml ref_role is not console, communications or unknown"
    }
    if (-not ($top['browser_raw'] -is [string]) -or @('true', 'false', 'unknown') -notcontains $top['browser_raw']) {
        throw "release-gate.toml browser_raw is not true, false or unknown"
    }
    $root = [string]$top['evidence_root']
    if ($root -cne 'crossfx-research\v1.2\e1b') {
        throw "release-gate.toml evidence_root '$root' is not the exact crossfx-research\v1.2\e1b"
    }
    if ($checks.Count -ne 12) {
        throw "release-gate.toml has $($checks.Count) [[check]] rows, not the 12 of 1.2.0 (P1', P4', P5', P10', P11', P12', L11, M1, M4, M7, M8, M9)"
    }
    $wantIds = @("P1'", "P4'", "P5'", "P10'", "P11'", "P12'", 'L11', 'M1', 'M4', 'M7', 'M8', 'M9')
    $seen = @{}
    $results = @('pending', 'passed', 'failed', 'not_performed')
    foreach ($check in $checks) {
        foreach ($key in @('id', 'result', 'evidence')) {
            if (-not $check.ContainsKey($key) -or -not ($check[$key] -is [string])) {
                throw "release-gate.toml: a [[check]] row lacks the string $key"
            }
        }
        $id = [string]$check['id']
        if ($wantIds -notcontains $id) {
            throw "release-gate.toml: unknown check id '$id'"
        }
        if ($seen.ContainsKey($id)) {
            throw "release-gate.toml: check $id appears twice"
        }
        $seen[$id] = $true
        if ($results -notcontains [string]$check['result']) {
            throw "release-gate.toml: $id has result '$($check['result'])', not pending, passed, failed or not_performed"
        }
        $evidence = [string]$check['evidence']
        if (-not $evidence.StartsWith($root + '\', [System.StringComparison]::Ordinal)) {
            throw "release-gate.toml: $id evidence '$evidence' is not under $root\"
        }
        $remainder = $evidence.Substring($root.Length + 1)
        if ($remainder.Length -eq 0 -or $remainder.Contains('/') -or $evidence.Contains('/') -or $evidence.Contains(':')) {
            throw "release-gate.toml: $id evidence '$evidence' is not a plain relative path below $root\"
        }
        foreach ($segment in $remainder.Split([char]92)) {
            if ($segment -eq '' -or $segment -eq '.' -or $segment -eq '..') {
                throw "release-gate.toml: $id evidence '$evidence' has an empty, '.' or '..' path segment"
            }
        }
        if ($check.ContainsKey('notes') -and -not ($check['notes'] -is [string])) {
            throw "release-gate.toml: $id notes is not a string"
        }
        if ($id -eq "P10'") {
            foreach ($key in @('attempts', 'credited', 'failures')) {
                if (-not $check.ContainsKey($key) -or -not ($check[$key] -is [int64]) -or $check[$key] -lt 0) {
                    throw "release-gate.toml: P10' $key is not a non-negative whole number"
                }
            }
            if (-not $check.ContainsKey('max_attempts')) {
                throw "release-gate.toml: P10' lacks max_attempts"
            }
            if (-not ($check['max_attempts'] -is [int64]) -or $check['max_attempts'] -ne 3) {
                throw "release-gate.toml: P10' max_attempts is not 3"
            }
        } else {
            foreach ($key in @('attempts', 'credited', 'failures', 'max_attempts')) {
                if ($check.ContainsKey($key)) {
                    throw "release-gate.toml: $id has $key, which only P10' has"
                }
            }
        }
    }
    foreach ($id in $wantIds) {
        if (-not $seen.ContainsKey($id)) {
            throw "release-gate.toml: missing check row $id"
        }
    }
    return @{
        Schema = [int64]1
        DefaultOn = [bool]$top['default_on']
        EvidenceRoot = $root
        MicApo = [string]$top['mic_apo']
        RefRole = [string]$top['ref_role']
        BrowserRaw = [string]$top['browser_raw']
        Checks = $checks.ToArray()
    }
}

# The R4-D45 rule over a parsed record: $null when the record admits a release, else the reason.
# Non-release builds do not call it with -Release: they only validate the schema.
function Get-ApoReleaseGateProblem([hashtable]$gate, [switch]$Release) {
    if (-not $Release) {
        return $null
    }
    $byId = @{}
    foreach ($check in $gate.Checks) {
        $byId[[string]$check['id']] = $check
    }
    $problems = New-Object System.Collections.Generic.List[string]
    foreach ($id in @("P1'", "P4'", "P5'", "P11'", "P12'", "P10'")) {
        if ([string]$byId[$id]['result'] -ne 'passed') {
            $problems.Add("$id is $($byId[$id]['result']), not passed")
        }
    }
    $p10 = $byId["P10'"]
    $attempts = [int64]$p10['attempts']
    $credited = [int64]$p10['credited']
    $failures = [int64]$p10['failures']
    if ($credited -lt 1) {
        $problems.Add("P10' has no credited attempt ($credited credited of $attempts)")
    }
    if ($failures -ne 0) {
        $problems.Add("P10' counted $failures failure(s); none may be counted")
    }
    if ($attempts -lt 1 -or $attempts -gt 3) {
        $problems.Add("P10' has $attempts attempts; it allows 1 to 3")
    }
    if ($credited -gt $attempts) {
        $problems.Add("P10' credits $credited attempts of $attempts")
    }
    if ($gate.MicApo -ne 'none') {
        foreach ($id in @('M1', 'M4', 'M7', 'M8', 'M9')) {
            if ([string]$byId[$id]['result'] -ne 'passed') {
                $problems.Add("$id is $($byId[$id]['result']), not passed (capture APO mic_apo = $($gate.MicApo) requires M1, M4, M7, M8, M9)")
            }
        }
    }
    $l11 = [string]$byId['L11']['result']
    if ($l11 -eq 'passed') {
        if (-not $gate.DefaultOn) {
            $problems.Add("L11 passed but default_on is false")
        }
    } elseif ($l11 -eq 'failed') {
        if ($gate.DefaultOn) {
            $problems.Add("L11 failed but default_on is true; it must be false")
        }
    } else {
        $problems.Add("L11 is $l11, not passed or failed")
    }
    if ($problems.Count -gt 0) {
        return 'the APO release gate record does not admit this release: ' + ($problems -join '; ')
    }
    return $null
}

# What build-windows.ps1 asks before building: the schema always (local and non-release CI), the
# whole R4-D45 rule and the build constants under CROSSFX_RELEASE_BUILD=1: returns $null or why.
function Get-ApoGateRefusal([string]$gatePath, [string]$root, [switch]$ReleaseBuild) {
    try {
        $gate = Read-ApoReleaseGate $gatePath
    } catch {
        return $_.Exception.Message
    }
    if (-not $ReleaseBuild) {
        return $null
    }
    $problem = Get-ApoReleaseGateProblem $gate -Release
    if ($problem) {
        return $problem
    }
    $constants = Get-ApoBuildConstants $root
    if (-not $constants['APO_SHIPPED']) {
        return 'CROSSFX_RELEASE_BUILD=1 refused: APO_SHIPPED is false, but this packaging cannot build a release without the APO files (every x64 installer requires them, R4-D43); a release never omits them silently. Set APO_SHIPPED = true and pass the release gate.'
    }
    if ($constants['APO_DEFAULT_ON'] -ne $gate.DefaultOn) {
        return "APO_DEFAULT_ON is $($constants['APO_DEFAULT_ON'].ToString().ToLowerInvariant()) but release-gate.toml default_on is $($gate.DefaultOn.ToString().ToLowerInvariant())"
    }
    if ($constants['MIC_APO'] -cne $gate.MicApo) {
        return "MIC_APO is $($constants['MIC_APO']) but release-gate.toml mic_apo is $($gate.MicApo)"
    }
    if ($constants['REF_ROLE'] -cne $gate.RefRole) {
        return "REF_ROLE is $($constants['REF_ROLE']) but release-gate.toml ref_role is $($gate.RefRole)"
    }
    if ($constants['BROWSER_RAW'] -cne $gate.BrowserRaw) {
        return "BROWSER_RAW is $($constants['BROWSER_RAW']) but release-gate.toml browser_raw is $($gate.BrowserRaw)"
    }
    return $null
}

# Why build-windows.ps1 must not build what it was given, or $null (driver design rev 3, sections
# 2.7 and 3.9; rev 2 section 3.9):
#   - the lite edition never sees the driver: no -Driver, -FxvadDir, -CiVariants or fixture;
#   - -Driver and -CiVariants need -FxvadDir, fetch-fxvad.ps1's checked output (nothing is
#     fetched by the build); -FxvadTestHooks only with a fixture -FxvadManifest;
#   - in CI, no fixture; the driver for both installers or neither, as the run and the manifest
#     allow: a tag build carries it exactly when the manifest says bundle = true (which only the
#     release gate permits, T-U1), a workflow_dispatch run may opt in (its input driver: true), and
#     every other build (push, pull request, schedule) never carries it;
#   - -UpgradeStamp (T-M10's second build of the same commit, the owner's DR-5 (a)) is the
#     installers' with the driver only, takes no -Version and no -CiVariants, is never a release
#     build's
#     (CROSSFX_RELEASE_BUILD=1) and in CI only a workflow_dispatch run's (the gate's kit);
#   - -AdminImage (T-B3, T-B9: msiexec /a) runs on a GitHub-hosted runner only, for installers
#     built with fetch-fxvad.ps1's output (the .msi carries the driver's licences at least).
#   - -CrashTest (the crash-test setup program for T-M8a, section 4.8; the owner's DR-6 (b)) is
#     never a release build's (CROSSFX_RELEASE_BUILD=1: T-B10's first refusal, crossfx-app's
#     build script the second), is the installers' with the driver (it installs over the gate's
#     driver-bearing build, keeping its tasks), builds its own binary (no -Binary) under its own
#     stamp (no -Version) and only a setup program (no -CiVariants, no -AdminImage), is not also
#     -UpgradeStamp, and in CI is only a workflow_dispatch run's (the gate's kit).
#   - -CiHelper (the helper's CI-only build for the legs T-C0, T-C5, T-C6 and branch A) goes only
#     into the CI-only installers (-CiVariants) and is never a release build's.
function Get-BuildRefusal([string]$Edition, [switch]$Driver, [switch]$CiVariants, [string]$FxvadDir,
    [string]$FxvadManifest, [string]$FxvadTestHooks, [switch]$InCi, [switch]$Bundle, [string]$RefType,
    [string]$EventName, [switch]$UpgradeStamp, [string]$AdminImage, [string]$Version, [switch]$ReleaseBuild,
    [string]$RunnerEnvironment, [switch]$CrashTest, [string]$Binary, [string]$CiHelper) {
    if ($CiHelper) {
        if ($ReleaseBuild) {
            return '-CiHelper packs the helper''s CI-only build (rev 2 section 6.3), which is never released: refused under CROSSFX_RELEASE_BUILD=1 (T-B4)'
        }
        if (-not $CiVariants) {
            return '-CiHelper goes into the CI-only installers only: pass -CiVariants'
        }
    }
    if ($CrashTest) {
        if ($ReleaseBuild) {
            return '-CrashTest makes the crash-test setup program for T-M8a, which is never released: refused under CROSSFX_RELEASE_BUILD=1 (T-B10)'
        }
        if ($Edition -ne 'installers' -or -not $Driver) {
            return '-CrashTest is the gate''s kit''s crash-test setup program, which installs over the gate''s build with the driver: -Edition installers -Driver'
        }
        if ($Binary -or $Version -or $CiVariants -or $AdminImage -or $UpgradeStamp) {
            return '-CrashTest builds its own binary with the cargo feature crash-test, stamps the version itself and makes one setup program only: no -Binary, -Version, -CiVariants, -AdminImage or -UpgradeStamp'
        }
        if ($InCi -and $EventName -ne 'workflow_dispatch') {
            return "-CrashTest is the gate's kit's, built in a workflow_dispatch run only; not in a '$EventName' build"
        }
    }
    if ($Edition -eq 'lite' -and ($Driver -or $FxvadDir -or $CiVariants -or $FxvadManifest -or $FxvadTestHooks -or $UpgradeStamp -or $AdminImage)) {
        return 'the lite edition carries no driver, no driver licence and no helper: -Driver, -FxvadDir, -CiVariants, -FxvadManifest, -FxvadTestHooks, -UpgradeStamp and -AdminImage are for the installers'
    }
    if ($UpgradeStamp) {
        if ($ReleaseBuild) {
            return '-UpgradeStamp makes the driver gate''s second build for T-M10, never a release build''s (CROSSFX_RELEASE_BUILD=1)'
        }
        if ($Edition -ne 'installers' -or -not $Driver) {
            return '-UpgradeStamp is the driver gate''s second build: -Edition installers -Driver'
        }
        if ($CiVariants -or $Version) {
            return '-UpgradeStamp sets the version stamp and the names itself, and builds no CI-only installer: no -Version, no -CiVariants'
        }
        if ($InCi -and $EventName -ne 'workflow_dispatch') {
            return "-UpgradeStamp is the gate's kit's, built in a workflow_dispatch run only; not in a '$EventName' build"
        }
    }
    if ($AdminImage) {
        if (-not $InCi -or $RunnerEnvironment -ne 'github-hosted') {
            return '-AdminImage runs msiexec /a, which only a GitHub-hosted runner does; check an image made elsewhere with check-msi-image.ps1 -FromImage'
        }
        if (-not $FxvadDir) {
            return '-AdminImage checks a .msi that carries the driver''s licences at least: pass -FxvadDir'
        }
    }
    if (($Driver -or $CiVariants) -and -not $FxvadDir) {
        return '-Driver and -CiVariants need -FxvadDir, fetch-fxvad.ps1''s checked output; nothing is fetched here'
    }
    if ($FxvadTestHooks -and -not $FxvadManifest) {
        return '-FxvadTestHooks replaces the signature checks and goes only with a fixture -FxvadManifest'
    }
    if (-not $InCi) {
        return $null
    }
    if ($FxvadManifest -or $FxvadTestHooks) {
        return 'CI builds the installers from the repository manifest''s checked files only: -FxvadManifest and -FxvadTestHooks are a local test build''s'
    }
    if ($Edition -eq 'lite') {
        return $null
    }
    if ($RefType -eq 'tag') {
        if ($Bundle -and -not $Driver) {
            return 'a tag build with bundle = true in the manifest carries the driver in both installers: pass -Driver'
        }
        if (-not $Bundle -and $Driver) {
            return 'a tag build with bundle = false in the manifest carries no driver (the release gate has not passed, section 7.4)'
        }
        return $null
    }
    if ($Driver -and $EventName -ne 'workflow_dispatch') {
        return "a '$EventName' build never carries the driver; only a tag build with bundle = true or a workflow_dispatch run with driver: true"
    }
    return $null
}

# Why -FxvadDir is not what an installer build takes, or $null: fetch-fxvad.ps1's output carries
# its marker fetch-fxvad.out and the licences; with -NeedPackage also the package (x64\).
function Get-FxvadDirRefusal([string]$FxvadDir, [switch]$NeedPackage) {
    if (-not (Test-Path -LiteralPath (Join-Path $FxvadDir 'fetch-fxvad.out') -PathType Leaf)) {
        return "$FxvadDir is not fetch-fxvad.ps1's output (no fetch-fxvad.out): the driver's files come from its checked output only"
    }
    foreach ($name in @('LICENSE', 'license.rtf')) {
        if (-not (Test-Path -LiteralPath (Join-Path $FxvadDir "drivers\fxvad\$name") -PathType Leaf)) {
            return "$FxvadDir lacks drivers\fxvad\$name"
        }
    }
    if ($NeedPackage) {
        foreach ($name in @('fxvad.inf', 'fxvad.sys', 'fxvadntamd64.cat')) {
            if (-not (Test-Path -LiteralPath (Join-Path $FxvadDir "drivers\fxvad\x64\$name") -PathType Leaf)) {
                return "$FxvadDir lacks drivers\fxvad\x64\${name}; -Driver and -CiVariants need the package, not the licences alone (fetch-fxvad.ps1 -Only licences)"
            }
        }
    }
    return $null
}

# ------------------------------------------- the .msi's administrative image (T-B3, T-B9's half)

# The source half of a Directory table's DefaultDir ("target:source", or one name for both), its
# long name ("short|long"). An administrative image (msiexec /a) lays the files out by these.
function Get-MsiSourceName([string]$value) {
    $source = ($value -split ':')[-1]
    return ($source -split '\|')[-1]
}

# Where the .msi's directory $directory (INSTALLFOLDER: CrossFX's folder) is in an administrative
# image, relative to the image's top (TARGETDIR): the source names followed up the Directory
# table ("." adds no folder), so PFiles64\CrossFX for INSTALLFOLDER under ProgramFiles64Folder.
# Below that folder the image keeps the install layout only while no directory there has a source
# name of its own ("target:source"): such a table fails here rather than being guessed at.
function Get-MsiImageFolder([object[]]$directoryRows, [string]$directory = 'INSTALLFOLDER') {
    $rows = @{}
    foreach ($row in $directoryRows) {
        $rows[$row[0]] = @{ Parent = $row[1]; DefaultDir = $row[2] }
    }
    $parts = New-Object System.Collections.Generic.List[string]
    $seen = @{}
    $d = $directory
    while ($d -and $d -ne 'TARGETDIR') {
        if (-not $rows.ContainsKey($d)) {
            throw "T-B3: the .msi's Directory table has no $d"
        }
        if ($seen.ContainsKey($d)) {
            throw "T-B3: the .msi's Directory table loops at $d"
        }
        $seen[$d] = $true
        $name = Get-MsiSourceName $rows[$d].DefaultDir
        if ($name -and $name -ne '.') {
            $parts.Insert(0, $name)
        }
        $d = $rows[$d].Parent
    }
    if ($d -ne 'TARGETDIR') {
        throw "T-B3: $directory is not under TARGETDIR in the .msi's Directory table"
    }
    foreach ($id in @($rows.Keys)) {
        if ($id -eq $directory) {
            continue
        }
        # Is $directory an ancestor of $id?
        $p = $rows[$id].Parent
        $hops = 0
        while ($p -and $p -ne $directory -and $rows.ContainsKey($p) -and $hops -lt 64) {
            $p = $rows[$p].Parent
            $hops++
        }
        if ($p -eq $directory -and $rows[$id].DefaultDir.Contains(':')) {
            throw "T-B3: the .msi's directory $id under $directory has a source name of its own ($($rows[$id].DefaultDir)); the image would not keep the install layout"
        }
    }
    return ($parts -join '\')
}

# Every file under $folder: @{ '<relative path, lower case>' = @{ Name = '<relative path as the
# file system spells it>'; Path = '<full path>' } }. The relative paths are built from the names
# the file system gives, never by cutting a prefix off a full path, so an 8.3 spelling of $folder
# (C:\Users\RUNNER~1\...) changes nothing.
function Get-FolderFiles([string]$folder) {
    $files = @{}
    $pending = New-Object System.Collections.Generic.Queue[object]
    $pending.Enqueue(@($folder, ''))
    while ($pending.Count -gt 0) {
        $item = $pending.Dequeue()
        foreach ($file in [System.IO.Directory]::GetFiles($item[0])) {
            $relative = $item[1] + [System.IO.Path]::GetFileName($file)
            $files[$relative.ToLowerInvariant()] = @{ Name = $relative; Path = $file }
        }
        foreach ($sub in [System.IO.Directory]::GetDirectories($item[0])) {
            $pending.Enqueue(@($sub, ($item[1] + [System.IO.Path]::GetFileName($sub) + '\')))
        }
    }
    return $files
}

# T-B3 over a .msi's administrative image: CrossFX's folder in it ($installRelative,
# Get-MsiImageFolder) holds exactly $expected's files (@{ '<relative path, lower case>' = '<the
# staged file it must equal>' }), each with the staged file's SHA-256; outside that folder the
# image holds nothing but the administrative copy of the package itself ($msiLeaf, at its top);
# no file is an FxSound LLC installer tool (T-B2); the expected set carries the 1.2.0 APO files
# (T-B7, required by Invoke-MsiImageCheck).
function Assert-MsiImage([string]$imageDir, [string]$installRelative, [string]$msiLeaf, [hashtable]$expected) {
    $all = Get-FolderFiles $imageDir
    $prefix = if ($installRelative) { $installRelative.ToLowerInvariant() + '\' } else { '' }
    $problems = New-Object System.Collections.Generic.List[string]
    $inside = @{}
    foreach ($relative in $all.Keys) {
        if (-not $prefix) {
            $inside[$relative] = $all[$relative].Path
        } elseif ($relative.StartsWith($prefix, [System.StringComparison]::Ordinal)) {
            $inside[$relative.Substring($prefix.Length)] = $all[$relative].Path
        } elseif ($relative -ne $msiLeaf.ToLowerInvariant()) {
            $problems.Add("$relative outside CrossFX's folder")
        }
    }
    foreach ($key in $expected.Keys) {
        if (-not $inside.ContainsKey($key)) {
            $problems.Add("missing $key")
        } elseif ((Get-FileSha256 $inside[$key]) -ne (Get-FileSha256 $expected[$key])) {
            $problems.Add("$key is not the staged file's bytes")
        }
    }
    foreach ($key in $inside.Keys) {
        if (-not $expected.ContainsKey($key)) {
            $problems.Add("unexpected $key")
        }
    }
    if ($problems.Count -gt 0) {
        throw "T-B3: the administrative image of $msiLeaf is not the stage: $($problems -join '; ')"
    }
    Assert-NoForeignFiles "the administrative image of $msiLeaf" @($all.Keys)
    Write-Host "T-B3 ${msiLeaf}: its administrative image holds $($inside.Count) files in $installRelative, each the staged file"
}

# T-B3 and T-B9 over one administrative image, from the .msi's tables ($tables, Read-MsiTables,
# or a test's made-up rows): the image's folder from the Directory table; the image's files are
# the tables' (an administrative install unpacks every file of the File table, whatever its
# component's condition) and $expected's, byte for byte (Assert-MsiImage); with the driver's
# files ($Driver 'licences' or 'all'), NOTICE.txt is $noticeSource's bytes, and $CheckPlaced
# (fetch-fxvad.ps1 -CheckDir over CrossFX's folder in the image: the placed sizes and SHA-256
# against the manifest and, with 'all', catalog membership under the manifest's signtool policy)
# runs with that folder and $Driver, and must throw on any mismatch.
function Invoke-MsiImageCheck([string]$imageDir, [string]$msiLeaf, [hashtable]$tables, [hashtable]$expected,
    [ValidateSet('none', 'licences', 'all')][string]$Driver, [string]$noticeSource, [scriptblock]$CheckPlaced) {
    foreach ($required in @('crossfx-apo-setup.exe', 'crossfx_apo.dll.new')) {
        if (-not $expected.ContainsKey($required)) {
            throw "T-B7: $msiLeaf's expected files lack the APO file $required"
        }
    }
    $installRelative = Get-MsiImageFolder $tables.Directory
    $payload = ConvertTo-MsiPayload $tables
    $difference = @(Compare-Object @($payload.Keys | Sort-Object) @($expected.Keys | Sort-Object))
    if ($difference.Count -gt 0) {
        throw "T-B3: $msiLeaf's File table is not the files expected: $(($difference | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" }) -join '; ')"
    }
    $driverFiles = @($expected.Keys | Where-Object { $_.StartsWith('drivers\', [System.StringComparison]::Ordinal) })
    $packageFiles = @($driverFiles | Where-Object { $_.StartsWith('drivers\fxvad\x64\', [System.StringComparison]::Ordinal) })
    $wantDriver = if ($packageFiles.Count -gt 0) { 'all' } elseif ($driverFiles.Count -gt 0) { 'licences' } else { 'none' }
    if ($wantDriver -ne $Driver) {
        throw "T-B3: $msiLeaf carries the driver's files as '$wantDriver', but its check was asked for '$Driver'"
    }
    Assert-MsiImage $imageDir $installRelative $msiLeaf $expected
    if ($Driver -ne 'none') {
        $folder = Join-Path $imageDir $installRelative
        $notice = Join-Path $folder 'drivers\fxvad\NOTICE.txt'
        if ((Get-FileSha256 $notice) -ne (Get-FileSha256 $noticeSource)) {
            throw "T-B3: the administrative image's drivers\fxvad\NOTICE.txt is not $noticeSource"
        }
        & $CheckPlaced $folder $Driver
        $what = if ($Driver -eq 'all') { 'the licences and the package (catalog membership included)' } else { 'the licences' }
        Write-Host "T-B9 ${msiLeaf}: $what in its administrative image check against the manifest"
    }
}

# Why check-msi-image.ps1 must not run as asked, or $null. msiexec /a installs nothing, but it is
# Windows Installer all the same: it runs only on GitHub's hosted runners (never on a developer's
# PC, where a check works on an image already made, -FromImage); CI makes the image itself and
# takes no fixture; a .msi checked in CI carries the driver's licences at least (every CI build
# of the installers has fetch-fxvad.ps1's licences: section 3.5 item 8).
function Get-MsiImageRefusal([switch]$FromImage, [switch]$InCi, [string]$RunnerEnvironment, [switch]$Fixture, [string]$Driver) {
    if (-not $FromImage -and (-not $InCi -or $RunnerEnvironment -ne 'github-hosted')) {
        return 'the administrative image (msiexec /a) is made on a GitHub-hosted runner only; elsewhere check an image already made (-FromImage)'
    }
    if ($InCi -and $FromImage) {
        return 'CI makes the administrative image itself: -FromImage is a local test''s'
    }
    if ($InCi -and $Fixture) {
        return 'CI checks against the repository manifest only: -FxvadManifest and -FxvadTestHooks are a local test''s'
    }
    if ($InCi -and $Driver -eq 'none') {
        return 'a .msi checked in CI carries the driver''s licences at least (-DriverStageDir or -LicenceDir)'
    }
    return $null
}

# ------------------------------------------------------------- the gate's kit (T-B8, T-B7)

$KitHashListName = 'kit-sha256.txt'

# The kit's hash list: one line per file, sha256sum's format ("<SHA-256>  <path>", the path
# relative to the kit with forward slashes, as the file system spells it), sorted by path
# (ordinal), LF line ends, UTF-8 without a byte-order mark; every file of the kit but the list
# itself. Returns the list's own SHA-256 (what the owner compares in the chat, design section 8).
function Write-KitHashList([string]$kitDir) {
    $files = Get-FolderFiles $kitDir
    $names = [string[]]@($files.Keys | Where-Object { $_ -ne $KitHashListName.ToLowerInvariant() } |
            ForEach-Object { $files[$_].Name.Replace('\', '/') })
    [Array]::Sort($names, [System.StringComparer]::Ordinal)
    $lines = foreach ($name in $names) {
        "$(Get-FileSha256 $files[$name.Replace('/', '\').ToLowerInvariant()].Path)  $name"
    }
    $list = Join-Path $kitDir $KitHashListName
    [System.IO.File]::WriteAllText($list, ((@($lines) -join "`n") + "`n"), (New-Object System.Text.UTF8Encoding $false))
    return (Get-FileSha256 $list)
}

# T-B8: the kit's hash list is well formed and covers the kit exactly: every line names one file
# of the kit, once, with its SHA-256, and every file but the list is named. Returns the list's
# SHA-256.
function Assert-KitHashList([string]$kitDir) {
    $list = Join-Path $kitDir $KitHashListName
    if (-not (Test-Path -LiteralPath $list -PathType Leaf)) {
        throw "T-B8: the kit has no $KitHashListName"
    }
    $bytes = [System.IO.File]::ReadAllBytes($list)
    if ($bytes.Length -ge 3 -and $bytes[0] -eq 0xEF -and $bytes[1] -eq 0xBB -and $bytes[2] -eq 0xBF) {
        throw "T-B8: $KitHashListName starts with a byte-order mark"
    }
    if ([Array]::IndexOf($bytes, [byte]13) -ge 0) {
        throw "T-B8: $KitHashListName has CR bytes; its lines end in LF"
    }
    $text = (New-Object System.Text.UTF8Encoding $false, $true).GetString($bytes)
    if ($text.Length -eq 0 -or -not $text.EndsWith("`n")) {
        throw "T-B8: $KitHashListName is empty or does not end with a line end"
    }
    $files = Get-FolderFiles $kitDir
    $listed = @{}
    foreach ($line in $text.Substring(0, $text.Length - 1).Split("`n")) {
        if ($line -cnotmatch '^([0-9a-f]{64})  ([^\\]+)$') {
            throw "T-B8: $KitHashListName has a line not in sha256sum's form: '$line'"
        }
        $hash = $Matches[1]
        $name = $Matches[2]
        if ($name -match '(^|/)\.\.?(/|$)' -or $name.StartsWith('/') -or $name.Contains(':')) {
            throw "T-B8: $KitHashListName names $name, outside the kit"
        }
        $key = $name.Replace('/', '\').ToLowerInvariant()
        if ($key -eq $KitHashListName.ToLowerInvariant()) {
            throw "T-B8: $KitHashListName names itself"
        }
        if ($listed.ContainsKey($key)) {
            throw "T-B8: $KitHashListName names $name twice"
        }
        $listed[$key] = $true
        if (-not $files.ContainsKey($key)) {
            throw "T-B8: $KitHashListName names $name, which the kit does not hold"
        }
        if ((Get-FileSha256 $files[$key].Path) -ne $hash) {
            throw "T-B8: $name is not the file $KitHashListName lists (SHA-256 differs)"
        }
    }
    foreach ($key in $files.Keys) {
        if ($key -ne $KitHashListName.ToLowerInvariant() -and -not $listed.ContainsKey($key)) {
            throw "T-B8: the kit holds $($files[$key].Name), which $KitHashListName does not list"
        }
    }
    $sha = Get-FileSha256 $list
    Write-Host "T-B8: $KitHashListName lists the kit's $($listed.Count) files; its own SHA-256 is $sha"
    return $sha
}

# Why gate-kit.ps1 must not assemble a kit, or $null: the kit is never a release build's
# (CROSSFX_RELEASE_BUILD=1); in CI it carries the crash-test setup program for T-M8a (section 8,
# the owner's DR-6 (b)) and goes outside the repository; -OutDir is a folder of its own.
function Get-KitRefusal([switch]$InCi, [switch]$ReleaseBuild, [string]$CrashTestSetup, [string]$OutDir, [string]$Root) {
    if ($ReleaseBuild) {
        return 'the driver gate''s kit is never assembled in a release build (CROSSFX_RELEASE_BUILD=1)'
    }
    if ($InCi -and -not $CrashTestSetup) {
        return 'the gate''s kit carries the crash-test setup program for T-M8a: pass -CrashTestSetup'
    }
    $full = [System.IO.Path]::GetFullPath($OutDir).TrimEnd('\')
    $repo = [System.IO.Path]::GetFullPath($Root).TrimEnd('\')
    if ($InCi -and ($full -eq $repo -or $full.StartsWith("$repo\", [System.StringComparison]::OrdinalIgnoreCase))) {
        return "CI keeps the kit's driver bytes outside the repository; -OutDir $OutDir is inside $Root"
    }
    if ((Test-Path -LiteralPath $full) -and @(Get-ChildItem -LiteralPath $full -Force).Count -gt 0) {
        return "-OutDir $OutDir is not empty; the kit goes into a folder of its own"
    }
    return $null
}

# The file's SHA-256 is the one its sidecar <file>.sha256 gives, in sha256sum's form for its name
# (what build-windows.ps1 writes beside each artefact).
function Assert-SidecarSha256([string]$file) {
    $sidecar = "$file.sha256"
    $leaf = Split-Path -Leaf $file
    if (-not (Test-Path -LiteralPath $sidecar -PathType Leaf)) {
        throw "$leaf has no $leaf.sha256 beside it"
    }
    $line = ([System.IO.File]::ReadAllText($sidecar)).TrimEnd("`r", "`n")
    if ($line -cne "$(Get-FileSha256 $file)  $leaf") {
        throw "$leaf is not the file its .sha256 names ('$line')"
    }
}

# The manifest's [source] archive (fxsound-driver-<tag>-source.zip).
function Get-ManifestSourceArchive([string]$manifest) {
    $section = ''
    foreach ($line in [System.IO.File]::ReadAllLines($manifest)) {
        $t = $line.Trim()
        if ($t -match '^\[\[?([^\]]+)\]\]?\s*(#.*)?$') {
            $section = $Matches[1]
        } elseif ($section -eq 'source' -and $t -match '^archive\s*=\s*"([^"\\]+)"\s*(#.*)?$') {
            return $Matches[1]
        }
    }
    throw "$manifest has no [source] archive"
}

# The step files for the kit (packaging\windows\gate-kit\, written by W9; Claude runs them): every
# file but FOLDER.txt, which describes the folder; one level, and no program, package, driver or
# archive file among them (the kit's installers come from the builds only, the driver's files only
# inside them), and every .ps1 and .cmd ASCII.
function Get-KitStepFiles([string]$folder) {
    if (-not (Test-Path -LiteralPath $folder -PathType Container)) {
        throw "the step files' folder $folder does not exist"
    }
    if (@(Get-ChildItem -LiteralPath $folder -Directory -Force).Count -gt 0) {
        throw "$folder holds a folder; the kit is flat"
    }
    $files = @(Get-ChildItem -LiteralPath $folder -File -Force | Where-Object { $_.Name -ne 'FOLDER.txt' } | Sort-Object Name)
    foreach ($file in $files) {
        if ($file.Extension -match '^(?i)\.(exe|msi|dll|sys|cat|inf|zip|cab|msix|appx)$' -or $file.Name -match '(?i)crashtest|upgradetest') {
            throw "the step file $($file.Name) is a program, package, driver or archive file, or named like a build; the kit's builds come from CI"
        }
        # Windows PowerShell 5.1 reads a .ps1 without a byte-order mark in the ANSI code page, and
        # cmd.exe a .cmd in the OEM one: the step files are ASCII (W9).
        if ($file.Extension -match '^(?i)\.(ps1|cmd|bat)$' -and @([System.IO.File]::ReadAllBytes($file.FullName) | Where-Object { $_ -gt 127 }).Count -gt 0) {
            throw "the step file $($file.Name) is not ASCII"
        }
    }
    return @($files | ForEach-Object { $_.FullName })
}

# T-B7 and the kit's names: flat; no FxSound LLC installer tool and no APO; "crashtest" only in
# the one crash-test setup program's name, "upgradetest" only in the second build's two files.
function Assert-KitNames([string]$kitDir) {
    if (@(Get-ChildItem -LiteralPath $kitDir -Directory -Force).Count -gt 0) {
        throw "the gate's kit holds a folder; it is flat"
    }
    $names = @(Get-ChildItem -LiteralPath $kitDir -File -Force | ForEach-Object { $_.Name })
    Assert-NoForeignFiles 'the gate''s kit' $names
    Assert-NoApoFiles 'the gate''s kit' $names
    $crash = @($names | Where-Object { $_ -match '(?i)crashtest' })
    if ($crash.Count -gt 1 -or ($crash.Count -eq 1 -and $crash[0] -cnotmatch '^crossfx-.+-crashtest-windows-x64-setup\.exe$')) {
        throw "the gate's kit names $($crash -join ', ') crash-test; only crossfx-<version>-crashtest-windows-x64-setup.exe may"
    }
    foreach ($name in @($names | Where-Object { $_ -match '(?i)upgradetest' })) {
        if ($name -cnotmatch '^crossfx-.+-upgradetest-windows-x64(-setup\.exe|\.msi)$') {
            throw "the gate's kit holds $name; only the second build's installers say upgradetest"
        }
    }
}

# What Assert-UpgradeFacts compares, read from one installer pair (Get-InstallerPair in
# gate-kit.ps1) and its setup program's Inno manifest (Read-InnoManifest).
function Read-InstallerFacts([hashtable]$pair, [hashtable]$innoManifest) {
    return @{
        Version = $pair.Version
        Description = Get-FileDescription $pair.Setup
        FileVersion = [string][System.Diagnostics.FileVersionInfo]::GetVersionInfo($pair.Setup).FileVersion
        ProductVersion = [string]@(Get-MsiColumn $pair.Msi 'SELECT `Value` FROM `Property` WHERE `Property` = ''ProductVersion''')[0]
        Features = @(Get-MsiColumn $pair.Msi 'SELECT `Feature` FROM `Feature`')
        MsiFiles = @((Get-MsiPayload $pair.Msi).Keys | Sort-Object)
        InnoFiles = @($innoManifest.Keys | ForEach-Object { "$(Split-Path -Leaf $_)|$($innoManifest[$_])".ToLowerInvariant() } | Sort-Object)
    }
}

# The second build for T-M10 against the gate's (facts from Read-InstallerFacts): the same commit's
# files, byte for byte (the setup programs compiled in the same files, by name and SHA-256; the
# .msi files install the same paths), both with the driver, the second one's version higher in the
# .msi's ProductVersion and the setup program's FileVersion, each setup program's version
# information as its build says (T-B4).
function Assert-UpgradeFacts([hashtable]$gate, [hashtable]$second) {
    if ($second.Version -notmatch '-upgradetest$') {
        throw "the second build is named $($second.Version), not <version>-upgradetest"
    }
    if ($gate.Description -cne 'CrossFX Setup') {
        throw "T-B4: the gate's setup program says '$($gate.Description)'"
    }
    if ($second.Description -cne $UpgradeTestSetupDescription) {
        throw "T-B4: the second build's setup program says '$($second.Description)'"
    }
    foreach ($facts in @($gate, $second)) {
        if (@($facts.Features) -notcontains 'FxvadDriver' -or -not @($facts.InnoFiles | Where-Object { $_.StartsWith('fxvad.sys|') })) {
            throw "the $($facts.Version) build carries no driver; the gate's kit is built with it"
        }
    }
    if (@(Compare-Object @($gate.InnoFiles) @($second.InnoFiles)).Count -gt 0) {
        throw "the second build's setup program does not carry the gate's files byte for byte; it is not the same commit's build"
    }
    if (@(Compare-Object @($gate.MsiFiles) @($second.MsiFiles)).Count -gt 0) {
        throw "the second build's .msi does not install the gate's files"
    }
    if ([version]$second.ProductVersion -le [version]$gate.ProductVersion) {
        throw "the second build's .msi is version $($second.ProductVersion), not above the gate's $($gate.ProductVersion)"
    }
    if ([version]$second.FileVersion -le [version]$gate.FileVersion) {
        throw "the second build's setup program is version $($second.FileVersion), not above the gate's $($gate.FileVersion)"
    }
    Write-Host "T-M10's second build: $($second.Version) over $($gate.Version), the same $($gate.InnoFiles.Count) files"
}

# ---------------------------------------------------------------- T-B10: the crash-test build

# The crash-test build's marker (driver design rev 3, section 4.8; D30, the owner's DR-6 (b)):
# crossfx-app's cargo feature crash-test compiles it in (crates/crossfx-app/src/crash_test.rs),
# and no other build may hold it. T-B10 scans every Windows payload a release can carry for it -
# the stage the setup program is built from (with the helper and the custom-action DLL), the .msi's
# administrative image and the .zip's entries - and fails the job on a hit; T-R10 repeats the scan
# on what the release publishes. Looked for as ASCII and as UTF-16LE bytes.
$CrashTestMarker = 'CROSSFX_CRASH_TEST_BUILD'

# The marker's byte forms, each as a Latin-1 string (one char per byte), for an ordinal search.
function Get-CrashTestMarkerNeedles {
    $latin1 = [System.Text.Encoding]::GetEncoding(28591)
    $ascii = [System.Text.Encoding]::ASCII.GetBytes($CrashTestMarker)
    $utf16 = [System.Text.Encoding]::Unicode.GetBytes($CrashTestMarker)
    return @($latin1.GetString($ascii), $latin1.GetString($utf16))
}

# Whether $bytes hold the marker in either form.
function Test-CrashTestMarker([byte[]]$bytes) {
    if ($null -eq $bytes -or $bytes.Length -eq 0) {
        return $false
    }
    $text = [System.Text.Encoding]::GetEncoding(28591).GetString($bytes)
    foreach ($needle in (Get-CrashTestMarkerNeedles)) {
        if ($text.IndexOf($needle, [System.StringComparison]::Ordinal) -ge 0) {
            return $true
        }
    }
    return $false
}

# Every file of $paths (files, or folders walked whole) that holds the marker, by full path.
function Get-CrashTestMarkerHits([string[]]$paths) {
    $hits = New-Object System.Collections.Generic.List[string]
    foreach ($path in $paths) {
        if (-not $path) {
            continue
        }
        if (Test-Path -LiteralPath $path -PathType Container) {
            $files = @((Get-FolderFiles $path).Values | ForEach-Object { $_.Path } | Sort-Object)
        } elseif (Test-Path -LiteralPath $path -PathType Leaf) {
            $files = @($path)
        } else {
            throw "T-B10: $path does not exist"
        }
        foreach ($file in $files) {
            if (Test-CrashTestMarker ([System.IO.File]::ReadAllBytes($file))) {
                $hits.Add($file)
            }
        }
    }
    return $hits.ToArray()
}

# T-B10 over files and folders a release can carry: none holds the marker. $what names them in the
# message; the count of files scanned is printed.
function Assert-NoCrashTestMarker([string]$what, [string[]]$paths) {
    $hits = @(Get-CrashTestMarkerHits $paths)
    if ($hits.Count -gt 0) {
        throw "T-B10: $what holds the crash-test build's marker $CrashTestMarker in $($hits -join ', '); the crash-test build is never shipped"
    }
    $count = 0
    foreach ($path in $paths | Where-Object { $_ }) {
        $count += if (Test-Path -LiteralPath $path -PathType Container) { (Get-FolderFiles $path).Count } else { 1 }
    }
    Write-Host "T-B10 ${what}: $count files, none the crash-test build's"
}

# T-B10 over a .zip's entries, read from the archive.
function Assert-NoCrashTestMarkerInZip([string]$zip) {
    Add-Type -AssemblyName System.IO.Compression
    Add-Type -AssemblyName System.IO.Compression.FileSystem
    $name = Split-Path -Leaf $zip
    $hits = New-Object System.Collections.Generic.List[string]
    $count = 0
    $archive = [System.IO.Compression.ZipFile]::OpenRead($zip)
    try {
        foreach ($entry in @($archive.Entries | Where-Object { $_.Name })) {
            $count++
            $stream = $entry.Open()
            try {
                $buffer = New-Object System.IO.MemoryStream
                $stream.CopyTo($buffer)
                if (Test-CrashTestMarker $buffer.ToArray()) {
                    $hits.Add($entry.FullName)
                }
            } finally {
                $stream.Dispose()
            }
        }
    } finally {
        $archive.Dispose()
    }
    if ($hits.Count -gt 0) {
        throw "T-B10: $name holds the crash-test build's marker $CrashTestMarker in $($hits -join ', '); the crash-test build is never shipped"
    }
    Write-Host "T-B10 ${name}: $count entries, none the crash-test build's"
}

# The other side of T-B10, for the crash-test build itself (build-windows.ps1 -CrashTest): its
# crossfx.exe must hold the marker - so the scan is known to find it - and nothing else of its
# stage may.
function Assert-CrashTestBinary([string]$exe, [string[]]$others) {
    if (-not (Test-CrashTestMarker ([System.IO.File]::ReadAllBytes($exe)))) {
        throw "T-B10: $exe was built with the cargo feature crash-test but holds no $CrashTestMarker; the scan would not see it"
    }
    $hits = @(Get-CrashTestMarkerHits $others)
    if ($hits.Count -gt 0) {
        throw "T-B10: only crossfx.exe of the crash-test build holds $CrashTestMarker, not $($hits -join ', ')"
    }
    Write-Host "T-B10 the crash-test build: $(Split-Path -Leaf $exe) holds its marker, and nothing else does"
}

# What Assert-CrashTestFacts compares, read from a setup program and its Inno manifest: the version
# its name says (crossfx-<version>-windows-x64-setup.exe), its version information, and the files
# compiled in as '<name>|<SHA-256>'.
function Read-SetupFacts([string]$setup, [hashtable]$innoManifest) {
    return @{
        Version = (Split-Path -Leaf $setup) -replace '^crossfx-(.+)-windows-x64-setup\.exe$', '$1'
        Description = Get-FileDescription $setup
        InnoFiles = @($innoManifest.Keys | ForEach-Object { "$(Split-Path -Leaf $_)|$($innoManifest[$_])".ToLowerInvariant() } | Sort-Object)
    }
}

# The crash-test setup program for T-M8a against the gate's setup program (gate-kit.ps1; section
# 4.8, R4-2: a repeat runs on the fixed commit's own kit, so the three files are always one
# commit's): named for the gate's version with -crashtest; its version information the crash-test
# build's (T-B4); the driver in both; every file compiled in the gate's byte for byte but
# crossfx.exe, which must differ (the crash-test binary). Facts from Read-SetupFacts.
function Assert-CrashTestFacts([hashtable]$gate, [hashtable]$crash) {
    if ($crash.Version -cne "$($gate.Version)-crashtest") {
        throw "the crash-test setup program is named for $($crash.Version), not the gate's $($gate.Version)-crashtest; the kit's three builds are one commit's"
    }
    if ($crash.Description -cne $CrashTestSetupDescription) {
        throw "T-B4: the crash-test setup program says '$($crash.Description)'"
    }
    foreach ($facts in @($gate, $crash)) {
        if (-not @($facts.InnoFiles | Where-Object { $_.StartsWith('fxvad.sys|') })) {
            throw "the $($facts.Version) setup program carries no driver; T-M8a installs the crash-test build over the gate's driver-bearing install"
        }
    }
    $gateExe = @($gate.InnoFiles | Where-Object { $_.StartsWith('crossfx.exe|') })
    $crashExe = @($crash.InnoFiles | Where-Object { $_.StartsWith('crossfx.exe|') })
    if ($gateExe.Count -ne 1 -or $crashExe.Count -ne 1) {
        throw "the gate's and the crash-test setup programs must carry one crossfx.exe each"
    }
    if ($gateExe[0] -eq $crashExe[0]) {
        throw "the crash-test setup program carries the gate's crossfx.exe; it must carry the crash-test build"
    }
    $gateRest = @($gate.InnoFiles | Where-Object { -not $_.StartsWith('crossfx.exe|') })
    $crashRest = @($crash.InnoFiles | Where-Object { -not $_.StartsWith('crossfx.exe|') })
    if (@(Compare-Object $gateRest $crashRest).Count -gt 0) {
        throw "the crash-test setup program's files other than crossfx.exe are not the gate's byte for byte; it is not the same commit's build"
    }
    Write-Host "T-M8a's crash-test build: $($crash.Version), the gate's $($gateRest.Count) other files and its own crossfx.exe"
}

# -------------------------------------- the helper's CI-only build (T-B4; T-C0, T-C5, T-C6)

# The CI-only build of crossfx-driver-setup.exe (driver design rev 2 section 6.3 and its W2 row;
# crates\crossfx-driver-setup\src\ci.rs): the cargo features ci-faults (T-C5) and
# ci-server-accept (T-C0's probe and branch A), and the foreign-devnode tool's ci-foreign-devnode
# (T-C6). Built by ci.yml's windows-driver-legs job alone, into target-ci, never packed into a
# published installer and never uploaded. Its --version line carries this marker; the packaged
# helper and every file the installers pack must not (T-B4, scanned like T-B10's marker).
$CiOnlyMarker = 'CROSSFX_CI_ONLY_HELPER'

# T-C5's crash points, in install's order (crossfx_driver_setup::ci::FaultPoint::ALL; a test holds
# the two equal).
$CiFaultPoints = @('stage', 'create', 'register', 'tag', 'install')

# The exit code of a run ended by an injected fault (ci::FAULT_EXIT).
$CiFaultExit = 250

# T-B4's lines: each CI-only flag with --dry-run behind it. The packaged helper refuses the flag by
# name ("install does not take <flag>", exit 10); a CI-only build takes the flag and refuses the
# --dry-run instead. Either way the line is refused by the parser before anything runs, so the
# check can never install anything, whichever build it meets.
$CiFlagLines = @(
    @{ Flag = '--ci-fault-after'; Arguments = 'install --ci-fault-after stage --dry-run' },
    @{ Flag = '--ci-probe'; Arguments = 'install --ci-probe --dry-run' }
)

# Why a helper's answer to one of $CiFlagLines is not the packaged helper's refusal of $flag, or
# $null: exit code 10 and its message naming the flag.
function Get-CiFlagProblem([int]$ExitCode, [string]$StdErr, [string]$Flag) {
    if ($ExitCode -ne 10) {
        return "exit code $ExitCode, not 10 (the parser's refusal)"
    }
    if (-not $StdErr.Contains("install does not take $Flag")) {
        return "it did not refuse $Flag by name: '$($StdErr.Trim())'"
    }
    return $null
}

# Whether $bytes hold the CI-only marker, as ASCII or UTF-16LE.
function Test-CiOnlyMarker([byte[]]$bytes) {
    if ($null -eq $bytes -or $bytes.Length -eq 0) {
        return $false
    }
    $latin1 = [System.Text.Encoding]::GetEncoding(28591)
    $text = $latin1.GetString($bytes)
    foreach ($needle in @($latin1.GetString([System.Text.Encoding]::ASCII.GetBytes($CiOnlyMarker)),
            $latin1.GetString([System.Text.Encoding]::Unicode.GetBytes($CiOnlyMarker)))) {
        if ($text.IndexOf($needle, [System.StringComparison]::Ordinal) -ge 0) {
            return $true
        }
    }
    return $false
}

# T-B4 over files and folders a published installer packs: none is the CI-only build.
function Assert-NoCiOnlyMarker([string]$what, [string[]]$paths) {
    $hits = New-Object System.Collections.Generic.List[string]
    $count = 0
    foreach ($path in @($paths | Where-Object { $_ })) {
        if (Test-Path -LiteralPath $path -PathType Container) {
            $files = @((Get-FolderFiles $path).Values | ForEach-Object { $_.Path } | Sort-Object)
        } elseif (Test-Path -LiteralPath $path -PathType Leaf) {
            $files = @($path)
        } else {
            throw "T-B4: $path does not exist"
        }
        foreach ($file in $files) {
            $count++
            if (Test-CiOnlyMarker ([System.IO.File]::ReadAllBytes($file))) {
                $hits.Add($file)
            }
        }
    }
    if ($hits.Count -gt 0) {
        throw "T-B4: $what holds the CI-only helper's marker $CiOnlyMarker in $($hits -join ', '); the CI-only build is never packed into a published installer"
    }
    Write-Host "T-B4 ${what}: $count files, none the CI-only helper's"
}

# Why $said (a helper's --version line) is not the CI-only helper the legs need, or $null: the
# tree's version, the marker and both of the helper's CI-only features (T-C5, T-C0).
function Get-CiHelperProblem([string]$said, [string]$treeVersion) {
    $prefix = "CrossFX $treeVersion (CI-only build, never shipped: $CiOnlyMarker "
    if (-not $said.StartsWith($prefix, [System.StringComparison]::Ordinal) -or -not $said.EndsWith(')')) {
        return "it says '$said', not '$prefix...)'"
    }
    $features = @($said.Substring($prefix.Length).TrimEnd(')').Split(' '))
    foreach ($feature in @('ci-faults', 'ci-server-accept')) {
        if ($features -notcontains $feature) {
            return "it was built without the cargo feature $feature ('$said')"
        }
    }
    return $null
}

# T-C0's probe (rev 2 section 6.3): what the CI-only helper's "install --ci-probe" printed and
# its exit code, read as the point where Windows Server refused and the branch that follows:
#   - staging refused (E1): branch none (B, a test-signed null-driver package, is not built:
#     rev 2 leaves it [open: feasibility], and T-C5 and T-C6 need neither branch);
#   - E4's DiInstallDevice failed: branch none;
#   - bound but not loaded, problem code 52 or 39 after E4: branch A (ci-server-accept takes
#     exactly that as E5's success);
#   - another problem code: branch none;
#   - installed and working (exit 0) or waiting for a restart (exit 30): the driver bound without
#     a refusal; branch A for exit 0 (the success paths run on their own), none for 30. The leg
#     removes what such a run committed.
# Anything else (a refusal before E1, a damaged package, a time limit) is not a probe result: it
# throws, and the leg fails. Refused names the crash point the refusal came at ('stage' for E1,
# 'install' for E4, 'none' otherwise): T-C5 injects faults only before it (Test-FaultFires).
function Get-ProbeBranch([string[]]$Lines, [int]$ExitCode) {
    $text = ($Lines -join "`n")
    if ($ExitCode -eq 0) {
        return @{ Branch = 'A'; Point = 'none: the driver installed and started'; Problem = $null; Committed = $true; Refused = 'none' }
    }
    if ($ExitCode -eq 30) {
        return @{ Branch = 'none'; Point = 'a restart: Windows asked for one after E4'; Problem = $null; Committed = $true; Refused = 'none' }
    }
    if ($ExitCode -ne 20 -and $ExitCode -ne 21) {
        throw "T-C0: the probe ended with exit code $ExitCode, which is not a refusal by Windows Server: $text"
    }
    if ($text -match '(?m)^E1: the package was not staged: (.*)$') {
        return @{ Branch = 'none'; Point = "staging (E1): $($Matches[1])"; Problem = $null; Committed = $false; Refused = 'stage' }
    }
    if ($text -match '(?m)^E4: the driver could not be installed: (.*)$') {
        return @{ Branch = 'none'; Point = "the driver install (E4): $($Matches[1])"; Problem = $null; Committed = $false; Refused = 'install' }
    }
    if ($text -match '(?m)^E5: \S+ did not start \(problem code (\d+)\)') {
        $problem = [int]$Matches[1]
        if ($problem -eq 52 -or $problem -eq 39) {
            return @{ Branch = 'A'; Point = "the load after E4: problem code $problem"; Problem = $problem; Committed = $false; Refused = 'none' }
        }
        return @{ Branch = 'none'; Point = "the load after E4: problem code $problem, not 52 or 39"; Problem = $problem; Committed = $false; Refused = 'none' }
    }
    throw "T-C0: the probe failed (exit code $ExitCode) without a line that says where: $text"
}

# T-C5 in T-C0's branch none: whether a fault injected after $Point can fire, given the crash
# point at which Windows Server refused ($Refused: Get-ProbeBranch's Refused, 'stage' for E1,
# 'install' for E4, 'none' for a refusal after E4 or none). ci::Faulting ends the run only after
# a call that succeeded, so a point at or after the refused one is never reached: that run is a
# plain refusal (exit 20, no record, nothing of the driver left).
function Test-FaultFires([string]$Refused, [string]$Point) {
    $points = @($CiFaultPoints)
    $at = [Array]::IndexOf($points, $Point)
    if ($at -lt 0) {
        throw "T-C5: '$Point' is not a crash point ($($points -join ', '))"
    }
    if ($Refused -eq 'none') {
        return $true
    }
    $refusedAt = [Array]::IndexOf($points, $Refused)
    if ($refusedAt -lt 0) {
        throw "T-C5: T-C0's refusal point '$Refused' is not none or a crash point"
    }
    return ($at -lt $refusedAt)
}

# The leftover rev 2 section 3.2.4 accepts after a fault right after staging (E1): "An
# interruption between the staging and that write leaves one unused staged package. CrossFX
# never deletes it". T-C5's leg deletes it on the runner (pnputil /delete-driver, never /force)
# only when it is exactly one fxvad.inf package and no FXVAD devnode is left; anything more is a
# failure of the leg. Returns the published name to delete, or $null when nothing is left.
function Get-StageFaultLeftover([string]$Point, [string[]]$Packages, [string[]]$Devnodes) {
    $packages = @($Packages | Where-Object { $_ })
    $devnodes = @($Devnodes | Where-Object { $_ })
    if ($devnodes.Count -gt 0) {
        throw "T-C5 after the fault at ${Point}: a devnode is left: $($devnodes -join ', ')"
    }
    if ($packages.Count -eq 0) {
        return $null
    }
    if ($Point -ne 'stage') {
        throw "T-C5 after the fault at ${Point}: an fxvad.inf package is left: $($packages -join ', ')"
    }
    if ($packages.Count -gt 1) {
        throw "T-C5 after the fault at stage: $($packages.Count) fxvad.inf packages are left, not at most one: $($packages -join ', ')"
    }
    if ($packages[0] -notmatch '^(?i)oem\d+\.inf$') {
        throw "T-C5 after the fault at stage: '$($packages[0])' is not a published oemNN.inf name"
    }
    return $packages[0]
}

# T-C15: whether the crossfx.exe $Process is Windows Error Reporting's reflection of the instance
# $Crashed, which panicked at $CrashedAt: a clone the dying process makes of itself for the dump, so
# a child of it that started no earlier than the panic (a second is left for the clocks). Its
# command line and image are the instance's, or cannot be read: Windows gives a process that is
# being made or taken down neither. The instance starts nothing of its own once it has panicked; a
# process of any other parent, a guard's child above all, is a start, readable or not. Both records
# are driver-legs.ps1's: Id, Parent, Line, Image, Started.
function Test-CrashReflection($Process, $Crashed, [datetime]$CrashedAt) {
    return ($Process.Parent -eq $Crashed.Id -and $Process.Started -ge $CrashedAt.AddSeconds(-1) -and
        (-not $Process.Line -or $Process.Line -ceq $Crashed.Line) -and
        (-not $Process.Image -or $Process.Image -ieq $Crashed.Image))
}
