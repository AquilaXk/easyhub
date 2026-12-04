# Rust-core replacement of prebake.ps1 (the Node prebake): the dependency shell of a Terminal-Bench container is
# the staged `easyhubd` bundle, not NodeSource node + `npm install -g easyhub`. apps/desktop/scripts/stage-core.mjs
# builds `<runtime>/server-cores/easyhub-server-linux-x64.tgz` (easyhubd + its JS runtime payload) beside the server
# manifest that records its asset name and sha256; this script verifies that digest and the pinned version, and
# copies the bundle to
#   easyhub-prebake/easyhubd-linux-x64.tgz
# which the agent extracts under /opt/easyhub. Nothing is installed from a registry and no container is started.
param(
    [Parameter(Mandatory = $true)][string]$ServerCores,
    [string]$EasyHubVersion = "",
    [string]$Platform = "linux-x64",
    [string]$OutDir = ""
)
$ErrorActionPreference = "Stop"
$manifestFile = Join-Path $ServerCores "servers.json"
$manifest = Get-Content -Raw -LiteralPath $manifestFile | ConvertFrom-Json
if ([string]::IsNullOrWhiteSpace($EasyHubVersion)) {
    $repoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..\..\..")).Path
    $EasyHubVersion = [string]((Get-Content -Raw -LiteralPath (Join-Path $repoRoot "package.json") | ConvertFrom-Json).version)
}
if ([string]::IsNullOrWhiteSpace($EasyHubVersion) -or $EasyHubVersion -eq "latest") {
    throw "EasyHubVersion must be a pinned version, not latest"
}
if ([string]$manifest.version -ne $EasyHubVersion) {
    throw "server cores are version $($manifest.version), the pinned version is $EasyHubVersion"
}
$entry = $manifest.binaries.$Platform
if (-not $entry) { throw "the server manifest has no $Platform entry" }
$bundle = Join-Path $ServerCores $entry.bundle.asset
$sha = (Get-FileHash -Algorithm SHA256 -LiteralPath $bundle).Hash.ToLowerInvariant()
if ($sha -ne [string]$entry.bundle.sha256) {
    throw "bundle digest $sha does not match the manifest $($entry.bundle.sha256)"
}
$outDir = if ($OutDir) { $OutDir } else { Join-Path (Split-Path $PSScriptRoot -Parent) "easyhub-prebake" }
New-Item -ItemType Directory -Force -Path $outDir | Out-Null
Copy-Item -LiteralPath $bundle -Destination (Join-Path $outDir "easyhubd-$Platform.tgz") -Force
Write-Output "prebake: easyhubd $EasyHubVersion $Platform ($sha) -> $outDir"

