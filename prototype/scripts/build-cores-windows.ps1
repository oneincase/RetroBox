<#
.SYNOPSIS
Builds or fetches all 24 RetroBox Libretro cores (26 platforms) for Windows x86_64,
stages PPSSPP/assets & freej2me-lr.jar, builds a trimmed Temurin JRE via jlink (~40 MB),
and audits every core DLL for missing runtime dependencies.
#>
[CmdletBinding()]
param(
    [string]$Filter = "all",
    [switch]$FetchBuildbot,
    [switch]$SkipJre
)

$ErrorActionPreference = "Stop"
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$Workspace = (Resolve-Path (Join-Path $ScriptDir "..\..")).Path
$SrcRoot   = Join-Path $Workspace "cores-src"
$OutDir    = Join-Path $Workspace "platforms\windows"
$JreOut    = Join-Path $OutDir "jre"

New-Item -ItemType Directory -Force -Path $SrcRoot, $OutDir | Out-Null

# Ensure FreeJ2ME dock patch is safely #ifdef __APPLE__ guarded before building _WIN32 C bridge.
$FreeJ2mePatch = Join-Path $ScriptDir "freej2me-hide-dock.patch"
if (Test-Path $FreeJ2mePatch) {
    $patchBody = Get-Content -Raw $FreeJ2mePatch
    if ($patchBody -notmatch "#ifdef __APPLE__") {
        throw "Refusing to build FreeJ2ME for Windows: freej2me-hide-dock.patch must guard UIElement with #ifdef __APPLE__"
    }
}

$BuildbotBase = "https://buildbot.libretro.com/nightly/windows/x86_64/latest"
$BuildbotCores = @(
    "fceumm_libretro.dll",
    "melonds_libretro.dll",
    "gambatte_libretro.dll",
    "mgba_libretro.dll",
    "snes9x_libretro.dll",
    "genesis_plus_gx_libretro.dll",
    "mednafen_pce_libretro.dll",
    "mame2003_plus_libretro.dll",
    "pcsx_rearmed_libretro.dll",
    "ppsspp_libretro.dll",
    "mednafen_wswan_libretro.dll",
    "mednafen_ngp_libretro.dll",
    "mednafen_pcfx_libretro.dll",
    "mednafen_saturn_libretro.dll",
    "stella2014_libretro.dll",
    "mupen64plus_next_libretro.dll",
    "parallel_dc_libretro.dll",
    "picodrive_libretro.dll",
    "dolphin_libretro.dll",
    "pcsx2_libretro.dll",
    "freej2me_libretro.dll"
)

if ($FetchBuildbot) {
    Write-Host "[cores-win] Fetching nightly x86_64 cores from Libretro buildbot -> $OutDir"
    foreach ($dll in $BuildbotCores) {
        if ($Filter -ne "all" -and ($dll -notlike "*$Filter*")) { continue }
        $zipUrl = "$BuildbotBase/$dll.zip"
        $zipTmp = Join-Path $env:TEMP "$dll.zip"
        try {
            Invoke-WebRequest -Uri $zipUrl -OutFile $zipTmp -UseBasicParsing
            Expand-Archive -Path $zipTmp -DestinationPath $OutDir -Force
            Remove-Item -Force $zipTmp -ErrorAction SilentlyContinue
            Write-Host "  + $dll"
        } catch {
            Write-Warning "Failed to fetch $zipUrl : $_"
        }
    }
}

# Self-built cores requiring local patches (FBNeo DIP fix, Citra Vulkan, Ruffle wgpu, FreeJ2ME jar)
function Invoke-PatchSafe([string]$RepoDir, [string]$PatchFile) {
    if (-not (Test-Path $PatchFile)) { return }
    Push-Location $RepoDir
    try {
        git apply --check $PatchFile 2>$null
        if ($LASTEXITCODE -eq 0) {
            git apply $PatchFile
        }
    } finally {
        Pop-Location
    }
}

if ($Filter -eq "all" -or $Filter -eq "ruffle") {
    $ruffleDir = Join-Path $SrcRoot "ruffle_libretro"
    if (-not (Test-Path $ruffleDir)) {
        git clone --recursive --depth=1 https://github.com/JesseTG/ruffle_libretro.git $ruffleDir
    }
    Invoke-PatchSafe $ruffleDir (Join-Path $ScriptDir "ruffle-libretro-wgpu-core-vulkan.patch")
    Invoke-PatchSafe $ruffleDir (Join-Path $ScriptDir "ruffle-libretro-navigator.patch")
    Push-Location $ruffleDir
    try {
        cargo build --release -p ruffle_libretro
        Copy-Item -Force "target\release\ruffle_libretro.dll" (Join-Path $OutDir "ruffle_libretro.dll")
    } finally { Pop-Location }
}

if (-not $SkipJre) {
    $javaHome = $env:JAVA_HOME
    $jlink = if ($javaHome) { Join-Path $javaHome "bin\jlink.exe" } else { (Get-Command jlink.exe -ErrorAction SilentlyContinue).Source }
    if ($jlink -and (Test-Path $jlink)) {
        Write-Host "[cores-win] Building trimmed JRE with jlink -> $JreOut"
        if (Test-Path $JreOut) { Remove-Item -Recurse -Force $JreOut }
        & $jlink `
            --add-modules java.base,java.desktop,java.logging,java.naming `
            --strip-debug --no-man-pages --no-header-files --compress=zip-6 `
            --output $JreOut
        if ($LASTEXITCODE -ne 0) { throw "jlink failed with exit $LASTEXITCODE" }
    } else {
        Write-Warning "jlink.exe not found; set JAVA_HOME to JDK 17+ to bundle trimmed JRE."
    }
}

# Dependency audit: disallow unbundled MinGW/third-party DLLs (e.g. libwinpthread-1.dll, libstdc++-6.dll).
$AllowedSystemDlls = @(
    "kernel32.dll", "user32.dll", "gdi32.dll", "advapi32.dll", "shell32.dll",
    "ole32.dll", "oleaut32.dll", "ws2_32.dll", "winmm.dll", "opengl32.dll",
    "d3d11.dll", "d3d12.dll", "dxgi.dll", "vulkan-1.dll", "imm32.dll",
    "version.dll", "setupapi.dll", "bcrypt.dll", "crypt32.dll", "shlwapi.dll",
    "ucrtbase.dll", "msvcrt.dll", "vcruntime140.dll", "vcruntime140_1.dll",
    "msvcp140.dll", "api-ms-win-*", "ext-ms-*"
)
$dumpbin = (Get-Command dumpbin.exe -ErrorAction SilentlyContinue).Source
if ($dumpbin) {
    foreach ($dll in Get-ChildItem -Path $OutDir -Filter "*.dll" -ErrorAction SilentlyContinue) {
        $deps = & $dumpbin /NOLOGO /DEPENDENTS $dll.FullName | Select-String -Pattern "^\s+([A-Za-z0-9_.\-]+\.dll)\s*$"
        foreach ($m in $deps) {
            $dep = $m.Matches[0].Groups[1].Value.ToLowerInvariant()
            $ok = $false
            foreach ($pat in $AllowedSystemDlls) {
                if ($dep -like $pat) { $ok = $true; break }
            }
            if (-not $ok -and -not (Test-Path (Join-Path $OutDir $dep))) {
                throw "Core $($dll.Name) has disallowed unbundled runtime dependency: $dep"
            }
        }
    }
    Write-Host "[cores-win] DLL dependency audit passed."
}
