[CmdletBinding()]
param(
    [Parameter(Mandatory)] [string] $Installer,
    [Parameter(Mandatory)] [string] $Binary
)

$ErrorActionPreference = 'Stop'
$Installer = (Resolve-Path -LiteralPath $Installer).Path
$Binary = (Resolve-Path -LiteralPath $Binary).Path
$expectedHash = (Get-FileHash -LiteralPath $Binary).Hash
$licenseHash = (Get-FileHash -LiteralPath (Join-Path $PSScriptRoot '../../LICENSE')).Hash
$defaultInstallDir = Join-Path $env:LOCALAPPDATA 'Programs\DevKit'
$installDir = Join-Path ([IO.Path]::GetTempPath()) ('DevKit Install Test ' + [Guid]::NewGuid().ToString('N'))
$uninstallKey = 'HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall\DevKit'
$startMenu = [Environment]::GetFolderPath('Programs')
$shortcut = Join-Path $startMenu 'DevKit.lnk'
$desktopShortcut = Join-Path ([Environment]::GetFolderPath('DesktopDirectory')) 'DevKit.lnk'
foreach ($path in @($defaultInstallDir, $installDir, $uninstallKey, $shortcut, $desktopShortcut)) {
    if (Test-Path -LiteralPath $path) {
        throw "Run the installer test on a clean Windows account. Already present: $path"
    }
}

function Invoke-Setup([string] $executable, [int] $expectedExit = 0, [string] $installDirectory, [switch] $Update) {
    $arguments = if ($Update) { '/UPDATE' } else { '/S' }
    if ($installDirectory) { $arguments += " /D=$installDirectory" }
    if ($Update) {
        $process = Start-Process -FilePath $executable -ArgumentList $arguments -PassThru
        if (-not $process.WaitForExit(60000)) {
            throw 'The update installer did not finish without user interaction.'
        }
    } else {
        $process = Start-Process -FilePath $executable -ArgumentList $arguments -Wait -PassThru
    }
    if ($process.ExitCode -ne $expectedExit) {
        throw "$executable exited with $($process.ExitCode); expected $expectedExit."
    }
}

$installed = Join-Path $installDir 'devkit.exe'
$license = Join-Path $installDir 'DevKit-LICENSE.txt'
$uninstaller = Join-Path $installDir 'uninstall.exe'
$marker = Join-Path $installDir 'unmanaged.txt'

Invoke-Setup $Installer -InstallDirectory $installDir
$registration = Get-ItemProperty -LiteralPath $uninstallKey
if ((Get-FileHash -LiteralPath $installed).Hash -ne $expectedHash -or
    (Get-FileHash -LiteralPath $license).Hash -ne $licenseHash -or
    -not (Test-Path -LiteralPath $shortcut -PathType Leaf) -or
    $registration.InstallLocation -ne $installDir -or
    $registration.UninstallString -ne ('"' + $uninstaller + '"')) {
    throw 'The installed executable, license, shortcut or uninstall registration is invalid.'
}
$shell = New-Object -ComObject WScript.Shell
$link = $shell.CreateShortcut($shortcut)
if ($link.TargetPath -ne $installed) {
    throw 'The Start Menu shortcut does not target the selected installation directory.'
}
if (Test-Path -LiteralPath $desktopShortcut) {
    throw 'Silent install unexpectedly created a desktop shortcut.'
}

$link = $shell.CreateShortcut($desktopShortcut)
$link.TargetPath = $Binary
$link.Save()
$desktopShortcutHash = (Get-FileHash -LiteralPath $desktopShortcut).Hash
Set-Content -LiteralPath $marker -Value 'Unmanaged file'
Set-Content -LiteralPath $installed -Value 'Previous build'
Set-Content -LiteralPath $license -Value 'Previous license'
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
Invoke-Setup $Installer -Update
if ((Get-FileHash -LiteralPath $installed).Hash -ne $expectedHash -or
    (Get-FileHash -LiteralPath $license).Hash -ne $licenseHash -or
    (Get-Content -LiteralPath $marker) -ne 'Unmanaged file' -or
    (Test-Path -LiteralPath $defaultInstallDir)) {
    throw 'Upgrade did not replace the executable and license or changed an unmanaged file.'
}

Invoke-Setup $uninstaller
foreach ($path in @($installed, $license, $uninstaller, $uninstallKey, $shortcut)) {
    if (Test-Path -LiteralPath $path) { throw "Uninstaller did not remove $path" }
}
if ((Get-Content -LiteralPath $marker) -ne 'Unmanaged file') {
    throw 'Uninstaller changed an unmanaged file.'
}
if (-not (Test-Path -LiteralPath $desktopShortcut -PathType Leaf) -or
    (Get-FileHash -LiteralPath $desktopShortcut).Hash -ne $desktopShortcutHash) {
    throw 'Upgrade or uninstall changed a user-created desktop shortcut.'
}
Remove-Item -LiteralPath $desktopShortcut
Remove-Item -LiteralPath $marker
if (@(Get-ChildItem -LiteralPath $installDir -Force).Count -ne 0) {
    throw "Uninstaller left unexpected files in $installDir"
}
Remove-Item -LiteralPath $installDir
Write-Output 'Verified custom directory, shortcuts, locked upgrade, passive upgrade and uninstall.'
