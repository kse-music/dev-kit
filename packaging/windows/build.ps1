[CmdletBinding()]
param(
    [string] $Binary,
    [string] $MakeNsis,
    [string] $OutputDirectory = 'dist'
)

$ErrorActionPreference = 'Stop'
$root = (Resolve-Path -LiteralPath (Join-Path $PSScriptRoot '../..')).Path
Push-Location -LiteralPath $root
try {
    if (-not $MakeNsis) {
        $compiler = Get-Command makensis.exe -CommandType Application -ErrorAction SilentlyContinue
        if ($compiler) {
            $MakeNsis = $compiler.Source
        } else {
            foreach ($directory in @(${env:ProgramFiles(x86)}, $env:ProgramFiles)) {
                if ($directory) {
                    $candidate = Join-Path $directory 'NSIS/makensis.exe'
                    if (Test-Path -LiteralPath $candidate -PathType Leaf) {
                        $MakeNsis = $candidate
                        break
                    }
                }
            }
        }
    }
    if (-not $MakeNsis) {
        throw 'Install NSIS 3 or specify the path to makensis.exe with -MakeNsis.'
    }
    $MakeNsis = (Resolve-Path -LiteralPath $MakeNsis).Path

    $metadataJson = cargo metadata --locked --no-deps --format-version 1
    if ($LASTEXITCODE -ne 0) { throw 'Could not read DevKit Cargo metadata.' }
    $metadata = $metadataJson | ConvertFrom-Json
    $version = ($metadata.packages | Where-Object name -eq 'devkit').version
    $fileVersion = ($version -split '[-+]', 2)[0] + '.0'

    if (-not $Binary) {
        cargo build --release --locked --bin devkit
        if ($LASTEXITCODE -ne 0) { throw 'DevKit Release build failed.' }
        $Binary = Join-Path $metadata.target_directory 'release/devkit.exe'
    }
    $binaryInfo = Get-Item -LiteralPath $Binary
    if ($binaryInfo.Name -ne 'devkit.exe' -or $binaryInfo.Length -lt 64) {
        throw 'Expected a built devkit.exe.'
    }
    $reader = [IO.BinaryReader]::new($binaryInfo.OpenRead())
    try {
        $mz = $reader.ReadUInt16()
        $reader.BaseStream.Position = 60
        $peOffset = $reader.ReadUInt32()
        if ($mz -ne 0x5A4D -or $peOffset -gt ($reader.BaseStream.Length - 94)) {
            throw 'devkit.exe is missing a valid PE header.'
        }
        $reader.BaseStream.Position = $peOffset
        if ($reader.ReadUInt32() -ne 0x4550 -or $reader.ReadUInt16() -ne 0x8664) {
            throw 'Expected a Windows x64 devkit.exe. Pass an x86_64-pc-windows-msvc build with -Binary.'
        }
        # The PE optional header follows the 4-byte signature and 20-byte COFF header.
        $reader.BaseStream.Position = $peOffset + 24 + 68
        if ($reader.ReadUInt16() -ne 2) {
            throw 'Expected a Windows GUI Release build of devkit.exe.'
        }
    } finally {
        $reader.Dispose()
    }

    $output = (New-Item -ItemType Directory -Path $OutputDirectory -Force).FullName
    $baseName = "DevKit-v$version-windows-x64"
    $installer = Join-Path $output "$baseName-setup.exe"
    $zip = Join-Path $output "$baseName.zip"
    $checksums = Join-Path $output 'SHA256SUMS'
    if (Test-Path -LiteralPath $checksums -PathType Leaf) {
        Remove-Item -LiteralPath $checksums
    }
    $icon = Join-Path $root 'assets/devkit.ico'
    $license = Join-Path $root 'LICENSE'
    $script = Join-Path $PSScriptRoot 'devkit.nsi'
    & $MakeNsis /V2 /WX /INPUTCHARSET UTF8 "/DAPP_VERSION=$version" "/DFILE_VERSION=$fileVersion" `
        "/DAPP_BINARY=$($binaryInfo.FullName)" "/DAPP_ICON=$icon" "/DAPP_LICENSE=$license" `
        "/DOUTPUT_FILE=$installer" $script
    if ($LASTEXITCODE -ne 0 -or -not (Test-Path -LiteralPath $installer -PathType Leaf) -or
        (Get-Item -LiteralPath $installer).Length -eq 0) {
        throw 'NSIS did not produce a usable DevKit installer.'
    }
    Compress-Archive -LiteralPath $binaryInfo.FullName, $license -DestinationPath $zip -Force

    $checksumLines = foreach ($package in $zip, $installer) {
        $hash = (Get-FileHash -LiteralPath $package -Algorithm SHA256).Hash.ToLowerInvariant()
        "$hash  $([IO.Path]::GetFileName($package))"
    }
    [IO.File]::WriteAllText($checksums, ($checksumLines -join "`n") + "`n", [Text.Encoding]::ASCII)
    Get-Item -LiteralPath $installer, $zip, $checksums
} finally {
    Pop-Location
}
