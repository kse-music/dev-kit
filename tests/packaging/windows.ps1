[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Installer,
    [Parameter(Mandatory)] [string] $Binary
)

$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path -LiteralPath $Installer).Path
$expectedHash = (Get-FileHash -LiteralPath $Binary).Hash
$installDir = Join-Path $env:LOCALAPPDATA 'Programs\DevKit'
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\DevKit'
$startMenu = [Environment]::GetFolderPath('Programs')
$shortcut = Join-Path $startMenu 'DevKit.lnk'
foreach ($path in @($installDir, $uninstallKey, $shortcut)) {
    if (Test-Path -LiteralPath $path) {
        throw "Run the installer test on a clean Windows account. Already present: $path"
    }
}

function Invoke-Setup([string] $executable, [int] $expectedExit = 0) {
    $process = Start-Process -FilePath $executable -ArgumentList '/S' -Wait -PassThru
    if ($process.ExitCode -ne $expectedExit) {
        throw "$executable exited with $($process.ExitCode); expected $expectedExit."
    }
}

$installed = Join-Path $installDir 'devkit.exe'
$uninstaller = Join-Path $installDir 'uninstall.exe'
$marker = Join-Path $installDir 'unmanaged.txt'

Invoke-Setup $Installer
if ((Get-FileHash -LiteralPath $installed).Hash -ne $expectedHash -or
    -not (Test-Path -LiteralPath $shortcut -PathType Leaf) -or
    (Get-ItemProperty -LiteralPath $uninstallKey).UninstallString -ne ('"' + $uninstaller + '"')) {
    throw 'The installed executable, shortcut or uninstall registration is invalid.'
}

Set-Content -LiteralPath $marker -Value 'Unmanaged file'
Set-Content -LiteralPath $installed -Value 'Previous build'
$oldHash = (Get-FileHash -LiteralPath $installed).Hash
$lock = [IO.File]::Open($installed, 'Open', 'Read', 'Read')
try {
    Invoke-Setup $Installer 1
    if ((Get-FileHash -LiteralPath $installed).Hash -ne $oldHash) {
        throw 'A failed upgrade changed the previous executable.'
    }
} finally {
    $lock.Dispose()
}
Invoke-Setup $Installer
if ((Get-FileHash -LiteralPath $installed).Hash -ne $expectedHash -or
    (Get-Content -LiteralPath $marker) -ne 'Unmanaged file') {
    throw 'Upgrade did not replace the executable or changed an unmanaged file.'
}

Invoke-Setup $uninstaller
foreach ($path in @($installed, $uninstaller, $uninstallKey, $shortcut)) {
    if (Test-Path -LiteralPath $path) { throw "Uninstaller did not remove $path" }
}
if ((Get-Content -LiteralPath $marker) -ne 'Unmanaged file') {
    throw 'Uninstaller changed an unmanaged file.'
}
Remove-Item -LiteralPath $marker
if (@(Get-ChildItem -LiteralPath $installDir -Force).Count -ne 0) {
    throw "Uninstaller left unexpected files in $installDir"
}
Remove-Item -LiteralPath $installDir
Write-Output 'Verified installer, locked upgrade, replacement and uninstall.'
