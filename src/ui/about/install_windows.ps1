$ErrorActionPreference = 'Stop'
$installer = $env:DEVKIT_UPDATE_INSTALLER
$executable = $env:DEVKIT_UPDATE_EXECUTABLE
$directory = [IO.Path]::GetDirectoryName($installer)

try {
    $parent = Get-Process -Id ([int] $env:DEVKIT_UPDATE_PARENT_PID) -ErrorAction SilentlyContinue
    if ($parent -and -not $parent.WaitForExit(30000)) {
        throw 'DevKit did not exit within 30 seconds.'
    }
    $setupInfo = New-Object System.Diagnostics.ProcessStartInfo
    $setupInfo.FileName = $installer
    # NSIS takes the entire remainder as the directory, including spaces.
    $setupInfo.Arguments = '/UPDATE /D=' + [IO.Path]::GetDirectoryName($executable)
    $setupInfo.WorkingDirectory = $directory
    $setupInfo.UseShellExecute = $false
    $setup = [Diagnostics.Process]::Start($setupInfo)
    $setup.WaitForExit()
    if ($setup.ExitCode -ne 0) {
        throw "DevKit Setup exited with code $($setup.ExitCode)."
    }
    $appInfo = New-Object System.Diagnostics.ProcessStartInfo
    $appInfo.FileName = $executable
    $appInfo.WorkingDirectory = [IO.Path]::GetDirectoryName($executable)
    $appInfo.UseShellExecute = $false
    [void] [Diagnostics.Process]::Start($appInfo)
} catch {
    Write-Error -ErrorRecord $_ -ErrorAction Continue
    Add-Type -AssemblyName System.Windows.Forms
    [void] [System.Windows.Forms.MessageBox]::Show(
        ($env:DEVKIT_UPDATE_LAUNCH_ERROR + [Environment]::NewLine + $_.Exception.Message), 'DevKit')
    exit 1
} finally {
    Remove-Item -LiteralPath $installer -ErrorAction Continue
    [IO.Directory]::Delete($directory)
}
