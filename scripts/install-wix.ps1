$ErrorActionPreference = "Stop"
$ProgressPreference = "SilentlyContinue"

$repo = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$version = (Get-Content (Join-Path $repo "packaging/windows/WIX_VERSION") -Raw).Trim()
if ($version -ne "3.14.1") {
    throw "Expected pinned WiX 3.14.1, found $version"
}

$tools = Join-Path $env:RUNNER_TEMP "wix-$version"
$archive = Join-Path $env:RUNNER_TEMP "wix314-binaries.zip"
if (-not (Test-Path $archive)) {
    Invoke-WebRequest `
        -Uri "https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314-binaries.zip" `
        -OutFile $archive
}
if ((Get-FileHash $archive -Algorithm SHA256).Hash -ne "6AC824E1642D6F7277D0ED7EA09411A508F6116BA6FAE0AA5F2C7DAA2FF43D31") {
    throw "Unexpected WiX $version archive checksum"
}
Expand-Archive -LiteralPath $archive -DestinationPath $tools -Force
foreach ($tool in @("candle.exe", "light.exe")) {
    if (-not (Test-Path (Join-Path $tools $tool))) {
        throw "WiX extraction did not produce $tool"
    }
}
$tools | Out-File -FilePath $env:GITHUB_PATH -Encoding utf8 -Append
Write-Output "Installed WiX $version from $tools"
