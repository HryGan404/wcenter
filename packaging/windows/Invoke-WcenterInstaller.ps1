param(
    [Parameter(Mandatory = $true)]
    [ValidateSet("stop-daemon", "clean-autostart")]
    [string]$Action
)

$ErrorActionPreference = "Stop"
$env:WCENTER_INSTALLER_ACTION = $Action

$Executable = Join-Path $env:LOCALAPPDATA "Programs\wcenter\wcenter.exe"
if (-not (Test-Path -LiteralPath $Executable -PathType Leaf)) {
    throw "the installed wcenter executable was not found at $Executable"
}
$process = [Diagnostics.Process]::Start(
    [Diagnostics.ProcessStartInfo]@{
        FileName = $Executable
        Arguments = "--wcenter-managed-autostart"
        UseShellExecute = $false
        CreateNoWindow = $true
    }
)
if ($null -eq $process) {
    throw "the wcenter helper did not start"
}
$process.WaitForExit(20000) | Out-Null
if (-not $process.HasExited) {
    throw "the wcenter installer helper did not finish within 20 seconds"
}
$helperExit = $process.ExitCode
if ($helperExit -ne 0) {
    [Console]::Error.WriteLine("wcenter installer helper failed with exit code $helperExit")
    exit 1603
}
exit 0
