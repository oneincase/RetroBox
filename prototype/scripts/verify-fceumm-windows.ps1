$ErrorActionPreference = "Stop"
$ScriptDir = $PSScriptRoot
$RootDir = (Resolve-Path (Join-Path $ScriptDir "..\..")).Path
if ($env:RETROBOX_FORCE_LOCAL_CORES -ne "1") {
    $CoreRepo = if ($env:RETROBOX_CORE_DIR) { $env:RETROBOX_CORE_DIR } else { Join-Path (Split-Path -Parent $RootDir) "RetroBoxCore" }
    $RemoteScript = Join-Path $CoreRepo "scripts\verify-fceumm-windows.ps1"
    $UseLocalOut = $env:OUT_DIR -and ($env:OUT_DIR -like "*\platforms\windows-x86_64*")
    if ((Test-Path $RemoteScript) -and -not $UseLocalOut) {
        & $RemoteScript @args
        exit $LASTEXITCODE
    }
}
$CoreSrc = if ($env:OUT_DIR) { $env:OUT_DIR } else { Join-Path $RootDir "platforms\windows-x86_64" }
$receipt = Join-Path $CoreSrc "licenses\fceumm"
foreach ($file in @("build-fceumm.sh", "fceumm-state-probe.c")) {
    if ((Get-FileHash (Join-Path $ScriptDir $file)).Hash -ne (Get-FileHash (Join-Path $receipt $file)).Hash) {
        throw "Stale FCEUmm build. Run build-cores-windows.ps1 -Filter fceumm"
    }
}
$expected = (Get-Content -Raw (Join-Path $receipt "core.sha256")).Trim()
if ((Get-FileHash (Join-Path $CoreSrc "fceumm_libretro.dll")).Hash -ne $expected) {
    throw "FCEUmm binary does not match its probe receipt"
}

$sourceHash = (Get-Content (Join-Path $receipt "build.txt"))[1]
if ((Get-FileHash (Join-Path $receipt "source.tgz")).Hash -ne $sourceHash) {
    throw "FCEUmm source bundle checksum mismatch"
}
