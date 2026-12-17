$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$repo = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$dist = Join-Path $repo "dist"
$logs = Join-Path $repo "target/windows-msi-integration"
$runKey = "HKCU:\Software\Microsoft\Windows\CurrentVersion\Run"
$valueName = "wcenter"
New-Item -ItemType Directory -Force $logs | Out-Null

function Find-Msi([string]$directory) {
    $packages = @(Get-ChildItem $directory -Filter "wcenter-*-windows-x64.msi")
    if ($packages.Count -ne 1) {
        throw "Expected one MSI in $directory, found $($packages.Count)"
    }
    return $packages[0].FullName
}

function Run-Msix([string]$msi, [string[]]$arguments, [string]$phase) {
    $logName = if ($phase -eq "uninstall") {
        "$phase.log"
    } else {
        "$phase-$([Guid]::NewGuid().ToString('N')).log"
    }
    $log = Join-Path $logs $logName
    Write-Output "msiexec log: $log"
    $operation = if ($arguments.Count -gt 0 -and $arguments[0] -eq "/x") {
        @("/x", $arguments[1])
    } else {
        @("/i", $msi)
    }
    $extra = if ($arguments.Count -gt 0 -and $arguments[0] -eq "/x") { @() } else { $arguments }
    $process = Start-Process msiexec.exe -ArgumentList (
        $operation + $extra + @("/qn", "/norestart", "/l*v", $log)
    ) -PassThru -Wait
    if ($process.ExitCode -ne 0) {
        Get-Content $log -Tail 200
        throw "msiexec $phase failed with exit code $($process.ExitCode)"
    }
    if (-not (Test-Path $log)) {
        throw "msiexec $phase did not produce $log"
    }
    $logText = Get-Content $log -Raw
    if ($phase -eq "upgrade" -and $logText -notmatch "StopResidentBeforeInstall") {
        throw "msiexec upgrade log did not run StopResidentBeforeInstall"
    }
    if ($phase -eq "uninstall") {
        foreach ($action in @("StopResidentBeforeInstall", "CleanManagedAutostart")) {
            if ($logText -notmatch $action) {
                throw "msiexec uninstall log did not run $action"
            }
        }
    }
}

function Installed-Exe {
    return Join-Path $env:LOCALAPPDATA "Programs/wcenter/wcenter.exe"
}

if ((Test-Path (Installed-Exe)) -or (Get-Process wcenter -ErrorAction SilentlyContinue) -or
    (Get-ItemProperty -Path $runKey -Name $valueName -ErrorAction SilentlyContinue) -or
    (Test-Path "HKCU:\Software\wcenter")) {
    throw "MSI integration requires a clean wcenter profile"
}

try {
    $resident = $null
    # Upgrade to the exact candidate that CI will upload. Only the earlier
    # installation is a fixture, with its own WiX-generated ProductCode.
    $second = Find-Msi $dist
    $candidateHash = (Get-FileHash $second -Algorithm SHA256).Hash
    bash ./scripts/package-windows.sh --upgrade-fixture | Out-Host
    if ($LASTEXITCODE -ne 0) {
        throw "fixture packaging failed with exit code $LASTEXITCODE"
    }
    $first = Find-Msi (Join-Path $logs "first")
    if ((Get-FileHash $second -Algorithm SHA256).Hash -ne $candidateHash) {
        throw "fixture build changed the Windows release candidate"
    }
    $installed = Installed-Exe
    function Test-InstalledResident {
        $status = Start-Process $installed -ArgumentList @("status") -Wait -PassThru
        return $status.ExitCode -eq 0
    }

    Run-Msix $first @() "install"
    if (-not (Test-Path $installed)) {
        throw "MSI did not install $installed"
    }

    # Fresh runner profiles may not have a Run key yet.
    if (-not (Test-Path -LiteralPath $runKey)) {
        New-Item -Path $runKey | Out-Null
    }
    $managed = '"{0}" --wcenter-managed-autostart' -f $installed.Replace('/', '\')
    Set-ItemProperty -Path $runKey -Name $valueName -Value $managed
    $runningResident = Start-Process $installed -ArgumentList @("--wcenter-managed-autostart") -PassThru
    $ready = $false
    for ($attempt = 0; $attempt -lt 100; $attempt++) {
        if (Test-InstalledResident) {
            $ready = $true
            break
        }
        if ($runningResident.HasExited) {
            throw "installed wcenter exited before upgrade control became ready"
        }
        Start-Sleep -Milliseconds 50
    }
    if (-not $ready) {
        throw "installed wcenter control channel did not become ready before upgrade"
    }

    Run-Msix $second @() "upgrade"
    if (-not $runningResident.WaitForExit(10000)) {
        throw "upgrade did not stop the running resident"
    }
    if ((Get-ItemProperty -Path $runKey -Name $valueName).$valueName -ne $managed) {
        throw "upgrade removed the managed Autostart value"
    }

    $version = [IO.Path]::GetFileName($second) -replace '^wcenter-(.+)-windows-x64\.msi$', '$1'
    python "$PSScriptRoot/check-cli.py" $installed $version
    if ($LASTEXITCODE -ne 0) {
        throw "Installed Windows CLI contract failed"
    }

    $resident = Start-Process $installed -ArgumentList @("--wcenter-managed-autostart") -PassThru
    $ready = $false
    for ($attempt = 0; $attempt -lt 100; $attempt++) {
        if (Test-InstalledResident) {
            $ready = $true
            break
        }
        if ($resident.HasExited) {
            throw "installed wcenter exited before its control channel became ready"
        }
        Start-Sleep -Milliseconds 50
    }
    if (-not $ready) {
        throw "installed wcenter control channel did not become ready"
    }
    $controlPipe = Get-ChildItem "\\.\pipe\" -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -like "*wcenter*session*prod.control*" } |
        Select-Object -First 1
    if ($null -eq $controlPipe) {
        throw "installed wcenter did not expose its production-named control pipe"
    }
    $product = Get-ChildItem "HKLM:\Software\Microsoft\Windows\CurrentVersion\Uninstall", "HKCU:\Software\Microsoft\Windows\CurrentVersion\Uninstall" -ErrorAction SilentlyContinue |
        ForEach-Object { Get-ItemProperty $_.PSPath } |
        Where-Object { $_.DisplayName -ceq "Wcenter" } |
        Select-Object -First 1
    if ($null -eq $product) {
        throw "uninstall could not find the installed wcenter product code"
    }
    Run-Msix $second @("/x", $product.PSChildName) "uninstall"
    if (Test-Path $installed) {
        throw "uninstall left the installed executable behind"
    }
    if (Get-ItemProperty -Path $runKey -Name $valueName -ErrorAction SilentlyContinue) {
        throw "uninstall did not remove the managed Autostart value"
    }
    if (-not $resident.HasExited) {
        throw "uninstall did not ask the resident daemon to stop"
    }
} finally {
    if ($null -ne $resident -and -not $resident.HasExited) {
        & $installed quit | Out-Null
    }
    if ($managed -and (Test-Path -LiteralPath $runKey) -and
        (Get-Item -LiteralPath $runKey).GetValue($valueName) -eq $managed) {
        Remove-ItemProperty -Path $runKey -Name $valueName
    }
}
