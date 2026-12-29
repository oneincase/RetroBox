<#
.SYNOPSIS
Packages Windows x86_64 portable ZIP (with portable.txt marker) and optional NSIS setup installer,
emitting SHA-256 checksum files under target/.
#>
[CmdletBinding()]
param(
    [string]$Version = "",
    [switch]$AllowPartialCores
)

$ErrorActionPreference = "Stop"
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$Workspace = (Resolve-Path (Join-Path $ScriptDir "..\..")).Path
$Stage     = Join-Path $Workspace "target\win-dist"
if (-not $Version) {
    $Version = [regex]::Match((Get-Content -Raw (Join-Path $Workspace "crates/retrobox-app/Cargo.toml")), '(?m)^version = "([^"]+)"').Groups[1].Value
    if (-not $Version) { throw "Missing app version" }
}
$PortableZip = Join-Path $Workspace "target\RetroBox-$Version-windows-x86_64-portable.zip"
$InstallerExe = Join-Path $Workspace "target\RetroBox-$Version-windows-x86_64-setup.exe"

$previousVersion = $env:RETROBOX_RELEASE_VERSION
try {
    $env:RETROBOX_RELEASE_VERSION = $Version
    & (Join-Path $ScriptDir "build-windows.ps1") -AllowPartialCores:$AllowPartialCores
} finally {
    $env:RETROBOX_RELEASE_VERSION = $previousVersion
}

& rustc --edition 2021 -Dwarnings -O (Join-Path $ScriptDir "windows_install.rs") -o (Join-Path $Stage "install-helper.exe")
if ($LASTEXITCODE -ne 0) { throw "Windows update helper build failed" }

# Portable ZIP includes portable.txt so all saves/library remain side-by-side in data/
$PortableStage = Join-Path $Workspace "target\win-portable-stage"
if (Test-Path $PortableStage) { Remove-Item -Recurse -Force $PortableStage }
Copy-Item -Recurse -Force $Stage (Join-Path $PortableStage "RetroBox")
Set-Content -Path (Join-Path $PortableStage "RetroBox\portable.txt") -Value "RetroBox portable data mode`r`n" -Encoding Ascii
if (Test-Path $PortableZip) { Remove-Item -Force $PortableZip }
Compress-Archive -Path (Join-Path $PortableStage "RetroBox") -DestinationPath $PortableZip -CompressionLevel Optimal
Remove-Item -Recurse -Force $PortableStage

$hash = (Get-FileHash -Path $PortableZip -Algorithm SHA256).Hash.ToLowerInvariant()
Set-Content -Path "$PortableZip.sha256" -Value "$hash  $(Split-Path -Leaf $PortableZip)" -Encoding Ascii
Write-Host "Created $PortableZip ($hash)"

# NSIS Installer when makensis is available
$MakeNsis = (Get-Command makensis.exe -ErrorAction SilentlyContinue).Source
if ($MakeNsis) {
    $NsiScript = Join-Path $ScriptDir "retrobox.nsi"
    & $MakeNsis "/DVERSION=$Version" "/DSTAGE_DIR=$Stage" "/DOUT_FILE=$InstallerExe" $NsiScript
    if ($LASTEXITCODE -ne 0) { throw "makensis failed with $LASTEXITCODE" }
    $ihash = (Get-FileHash -Path $InstallerExe -Algorithm SHA256).Hash.ToLowerInvariant()
    Set-Content -Path "$InstallerExe.sha256" -Value "$ihash  $(Split-Path -Leaf $InstallerExe)" -Encoding Ascii
    Write-Host "Created $InstallerExe ($ihash)"
} else {
    Write-Warning "makensis.exe not found; skipped NSIS setup.exe build."
}
