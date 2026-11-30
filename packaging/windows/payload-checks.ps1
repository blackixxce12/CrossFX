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
# Beyond the KnownDLLs, the allowed list: ntdll.dll (above) and nothing else. A new static import
# that is neither fails the build: delay-load it (crossfx_hardening::dll::DELAY_LOADED and the
# helper's build script), or, if it has to be static, add it here with the reason.
$AllowedStaticImports = @('ntdll.dll')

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
    $allowed = @($KnownDlls + $AllowedStaticImports + @($AlsoAllowed | ForEach-Object { $_.ToLowerInvariant() }))
    $stray = @($static | Where-Object { $_ -notmatch '^(api|ext)-ms-' -and $allowed -notcontains $_ })
    if ($stray.Count -gt 0) {
        throw "T-B6: $name imports $($stray -join ', ') statically: neither a KnownDLL, an API set nor on the allowed list"
    }
    # Each listed DLL is delay-loaded or not imported at all (the linker drops a /DELAYLOAD whose
    # DLL the image calls nothing of, LNK4199), never statically: nothing of theirs may load before
    # the helper's first call restricts the search. At least one is delay-loaded, or the link flags
    # were lost.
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
        Write-Host "T-B6 ${name}: not imported at all: $($unused -join ', ')"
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
# An APO's file (D25, T-B7): crossfx_apo.dll, crossfx-apo-setup.exe or anything named so.
$ApoPattern = '(^|[-_.])apo([-_.]|$)'

# T-B2 and T-B7 over a list of relative paths a payload holds.
function Assert-NoForeignFiles([string]$what, [string[]]$paths) {
    foreach ($path in $paths) {
        $leaf = ($path -split '[\\/]')[-1]
        if ($leaf -match $ForeignToolPattern) {
            throw "T-B2: $what holds $path, an FxSound LLC installer tool"
        }
        if ($leaf -match $ApoPattern) {
            throw "T-B7: $what holds $path; no 1.1.0 build carries an APO (D25)"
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

# What T-B2, T-B4m and T-B7 read from a built .msi, read-only: its payload (Get-MsiPayload), its
# features, the names in its Binary table, its custom actions and the FxvadBundled value it writes.
function Read-MsiFacts([string]$msi) {
    return @{
        Payload = (Get-MsiPayload $msi)
        Features = @(Get-MsiColumn $msi 'SELECT `Feature` FROM `Feature`')
        Binaries = @(Get-MsiColumn $msi 'SELECT `Name` FROM `Binary`')
        Actions = @(Get-MsiColumn $msi 'SELECT `Action` FROM `CustomAction`')
        Bundled = @(Get-MsiColumn $msi 'SELECT `Value` FROM `Registry` WHERE `Name` = ''FxvadBundled''')
    }
}

# T-B2, T-B4m and T-B7 over a .msi's facts (Read-MsiFacts, or a test's made-up ones):
#   T-B2   exactly $expected's files, each in its feature; the features CrossFX, and FxvadDriver
#          only in a build with the driver; no FxSound LLC installer tool;
#   T-B4m  crossfx_msi_actions.dll (Binary CrossFxMsiActions) only with the driver, WiX's Util
#          actions once; CI-only actions (Ci*) in CI's server build and nowhere else;
#          FxvadBundled #1 with the driver, #0 without (D18);
#   T-B7   no APO binary, action or file (D25).
function Assert-MsiForm([string]$name, [hashtable]$facts, [hashtable]$expected, [switch]$WithDriver, [switch]$CiServer) {
    Assert-MsiPayload $name $facts.Payload $expected
    Assert-NoForeignFiles $name @($facts.Payload.Keys)
    $features = @($facts.Features | Sort-Object)
    $wantFeatures = @(@('CrossFX') + $(if ($WithDriver) { @('FxvadDriver') } else { @() }) | Sort-Object)
    if (@(Compare-Object $wantFeatures $features).Count -gt 0) {
        throw "T-B2: $name's features are $($features -join ', '), not $($wantFeatures -join ', ')"
    }
    $binaries = @($facts.Binaries)
    $actions = @($facts.Actions)
    foreach ($item in @($binaries + $actions)) {
        # The identifiers are PascalCase: Apo as a word of one (ApoInstall, CrossFxApo), or APO.
        if ($item -cmatch 'Apo([A-Z_0-9]|$)|(^|_)apo|APO') {
            throw "T-B7: $name has $item; no 1.1.0 build carries an APO (D25)"
        }
    }
    $wantDll = [bool]$WithDriver
    if (($binaries -contains 'CrossFxMsiActions') -ne $wantDll) {
        throw "T-B4m: $name $(if ($wantDll) { 'lacks' } else { 'has' }) crossfx_msi_actions.dll (Binary CrossFxMsiActions)"
    }
    if (@($binaries | Where-Object { $_ -like 'Wix4UtilCA_*' }).Count -ne 1) {
        throw "T-B4m: $name does not carry WiX's Util custom actions once: $($binaries -join ', ')"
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
    Write-Host "T-B4m/T-B7 ${name}: features $($features -join ', '); binaries $($binaries -join ', '); $($actions.Count) custom actions, none of them an APO's$(if ($CiServer) { '' } else { ' or CI-only' })"
}

# T-B4: the .zip holds exactly the stage under its one top folder $base and nothing of the
# driver: no drivers\ folder, no fxvad* file, no license.rtf, no helper, no custom-action DLL
# (rev 2 T-B4, section 2.7). Read back from the archive.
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
    $wantEntries = @($stagedRelative | ForEach-Object { "$base/" + $_.Replace('\', '/') })
    $difference = @(Compare-Object ($wantEntries | Sort-Object) ($entries | Sort-Object))
    if ($difference.Count -gt 0) {
        throw "T-B4: $name is not the stage: $(($difference | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" }) -join '; ')"
    }
    Write-Host "T-B4 ${name}: $($entries.Count) files, the stage's"
}

# T-B4 over a built setup program's version information: CI's server build says so, the
# published one never does (crossfx.iss, VersionInfoDescription).
$CiSetupDescription = 'CrossFX Setup (CI-only server test build, never published)'
function Assert-SetupDescription([string]$setup, [switch]$CiServer) {
    $name = Split-Path -Leaf $setup
    $description = Get-FileDescription $setup
    if ($CiServer) {
        if ($description -cne $CiSetupDescription) {
            throw "T-B4: $name is CI's server build but says '$description'"
        }
    } elseif ($description -cne 'CrossFX Setup') {
        throw "T-B4: $name says '$description'; the published setup program is built without CiServerDriverTest"
    }
}

# --------------------------------------------------------------- what a build may be given

# The manifest's top-level bundle = true | false (packaging\windows\fxvad\manifest.toml; the keys
# before its first table).
function Get-ManifestBundle([string]$manifest) {
    foreach ($line in [System.IO.File]::ReadAllLines($manifest)) {
        $t = $line.Trim()
        if ($t.StartsWith('[')) {
            break
        }
        if ($t -match '^bundle\s*=\s*(true|false)\s*(#.*)?$') {
            return ($Matches[1] -eq 'true')
        }
    }
    throw "$manifest has no top-level bundle = true or false"
}

# Why build-windows.ps1 must not build what it was given, or $null (driver design rev 3, sections
# 2.7 and 3.9; rev 2 section 3.9):
#   - the lite edition never sees the driver: no -Driver, -FxvadDir, -CiVariants or fixture;
#   - -Driver and -CiVariants need -FxvadDir, fetch-fxvad.ps1's checked output (nothing is
#     fetched by the build); -FxvadTestHooks only with a fixture -FxvadManifest;
#   - in CI, no fixture; the driver for both installers or neither, as the run and the manifest
#     allow: a tag build carries it exactly when the manifest says bundle = true (which only the
#     release gate permits, T-U1), a workflow_dispatch run may opt in (its input driver: true), and
#     every other build (push, pull request, schedule) never carries it.
function Get-BuildRefusal([string]$Edition, [switch]$Driver, [switch]$CiVariants, [string]$FxvadDir,
    [string]$FxvadManifest, [string]$FxvadTestHooks, [switch]$InCi, [switch]$Bundle, [string]$RefType,
    [string]$EventName) {
    if ($Edition -eq 'lite' -and ($Driver -or $FxvadDir -or $CiVariants -or $FxvadManifest -or $FxvadTestHooks)) {
        return 'the lite edition carries no driver, no driver licence and no helper: -Driver, -FxvadDir, -CiVariants, -FxvadManifest and -FxvadTestHooks are for the installers'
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
