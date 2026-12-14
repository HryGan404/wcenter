$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$repo = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$version = (Get-Content (Join-Path $repo "packaging/windows/WIX_VERSION") -Raw).Trim()
if ($version -ne "3.14.1") {
    throw "Expected pinned WiX 3.14.1, found $version"
}

$tools = Join-Path $env:RUNNER_TEMP "wix-$version"
$installer = Join-Path $env:RUNNER_TEMP "wix314.exe"
New-Item -ItemType Directory -Force $tools | Out-Null
if (-not (Test-Path $installer)) {
    Invoke-WebRequest `
        -Uri "https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314.exe" `
        -OutFile $installer
}
$extract = Start-Process $installer `
    -ArgumentList @("/q", "/extract:$tools") `
    -Wait `
    -PassThru
foreach ($tool in @("candle.exe", "light.exe")) {
    if (-not (Test-Path (Join-Path $tools $tool))) {
        throw "WiX extraction (exit $($extract.ExitCode)) did not produce $tool"
    }
}
$tools | Out-File -FilePath $env:GITHUB_PATH -Encoding utf8 -Append
Write-Output "Installed WiX $version from $tools"
