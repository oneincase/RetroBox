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
$OutDir    = Join-Path $Workspace "platforms\windows-x86_64"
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
    "fbneo_libretro.dll",
    "mame2003_plus_libretro.dll",
    "pcsx_rearmed_libretro.dll",
    "ppsspp_libretro.dll",
    "citra_libretro.dll",
    "mednafen_wswan_libretro.dll",
    "mednafen_ngp_libretro.dll",
    "mednafen_pcfx_libretro.dll",
    "mednafen_saturn_libretro.dll",
    "stella2014_libretro.dll",
    "mupen64plus_next_libretro.dll",
    "parallel_dc_libretro.dll",
    "picodrive_libretro.dll",
    "dolphin_libretro.dll",
    "pcsx2_libretro.dll"
)

if ($FetchBuildbot) {
    Write-Host "[cores-win] Fetching nightly x86_64 cores from Libretro buildbot -> $OutDir"
    foreach ($dll in $BuildbotCores) {
        if ($Filter -ne "all" -and ($dll -notlike "*$Filter*")) { continue }
        $zipUrl = "$BuildbotBase/$dll.zip"
        $zipTmp = Join-Path $env:TEMP "$dll.zip"
        Invoke-WebRequest -Uri $zipUrl -OutFile $zipTmp -UseBasicParsing
        Expand-Archive -Path $zipTmp -DestinationPath $OutDir -Force
        Remove-Item -Force $zipTmp -ErrorAction SilentlyContinue
        Write-Host "  + $dll"
    }
}

# Self-built cores requiring local patches (Ruffle wgpu, FreeJ2ME bridge + jar)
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
    $prevRustflags = $env:RUSTFLAGS
    try {
        # Upstream ruffle crates emit warnings; clear workspace -D warnings during core build.
        $env:RUSTFLAGS = ""
        cargo build --release -p ruffle_libretro
        if ($LASTEXITCODE -ne 0) { throw "cargo build ruffle_libretro failed with $LASTEXITCODE" }
        Copy-Item -Force "target\release\ruffle_libretro.dll" (Join-Path $OutDir "ruffle_libretro.dll")
    } finally {
        $env:RUSTFLAGS = $prevRustflags
        Pop-Location
    }
}

if ($Filter -eq "all" -or $Filter -eq "freej2me") {
    $j2meDir = Join-Path $SrcRoot "freej2me"
    if (-not (Test-Path $j2meDir)) {
        git clone --depth=1 https://github.com/hex007/freej2me.git $j2meDir
    }
    Invoke-PatchSafe $j2meDir (Join-Path $ScriptDir "freej2me-jdk9-compat.patch")
    Invoke-PatchSafe $j2meDir (Join-Path $ScriptDir "freej2me-hide-dock.patch")
    $mingwMake = (Get-Command mingw32-make.exe -ErrorAction SilentlyContinue).Source
    if (-not $mingwMake -and (Test-Path "C:\msys64\mingw64\bin\mingw32-make.exe")) {
        $env:Path = "C:\msys64\mingw64\bin;$env:Path"
        $mingwMake = "C:\msys64\mingw64\bin\mingw32-make.exe"
    }
    if (-not $mingwMake) {
        throw "mingw32-make.exe not found; install MSYS2/MinGW64 to compile freej2me_libretro.dll"
    }
    # GCC 15 defaults to gnu23 where empty `bool isRunning();` rejects arguments.
    & $mingwMake -C (Join-Path $j2meDir "src\libretro") "platform=win" "CC=gcc -std=gnu17" "CXX=g++"
    if ($LASTEXITCODE -ne 0) { throw "freej2me native DLL build failed with $LASTEXITCODE" }
    Copy-Item -Force (Join-Path $j2meDir "src\libretro\freej2me_libretro.dll") (Join-Path $OutDir "freej2me_libretro.dll")

    $antCmd = (Get-Command ant -ErrorAction SilentlyContinue).Source
    if ($antCmd) {
        Push-Location $j2meDir
        try {
            & $antCmd
            if ($LASTEXITCODE -ne 0) { throw "ant freej2me-lr.jar build failed with $LASTEXITCODE" }
            $jarPath = Join-Path $j2meDir "build\freej2me-lr.jar"
            if (Test-Path $jarPath) {
                Copy-Item -Force $jarPath (Join-Path $OutDir "freej2me-lr.jar")
            }
        } finally { Pop-Location }
    } else {
        Write-Warning "ant not found; skipped freej2me-lr.jar build."
    }
}

$PpssppAssetsOut = Join-Path $OutDir "PPSSPP\assets"
if (-not (Test-Path $PpssppAssetsOut)) {
    $ppssppDir = Join-Path $SrcRoot "ppsspp-assets"
    if (-not (Test-Path $ppssppDir)) {
        git clone --depth=1 --filter=blob:none --sparse https://github.com/libretro/ppsspp.git $ppssppDir
        git -C $ppssppDir sparse-checkout set assets
    }
    New-Item -ItemType Directory -Force -Path (Join-Path $OutDir "PPSSPP") | Out-Null
    Copy-Item -Recurse -Force (Join-Path $ppssppDir "assets") $PpssppAssetsOut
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

if ($Filter -eq "all") {
    $missingCores = @()
    foreach ($dll in ($BuildbotCores + @("ruffle_libretro.dll", "freej2me_libretro.dll"))) {
        if (-not (Test-Path (Join-Path $OutDir $dll))) { $missingCores += $dll }
    }
    if ($missingCores.Count -gt 0) {
        throw "Missing expected Windows core(s): $($missingCores -join ', ')"
    }
    Write-Host "[cores-win] Verified all 24 Windows cores under $OutDir"
}

# Dependency audit: disallow unexpected unbundled runtime DLLs (e.g. non-static MinGW runtimes).
$AllowedSystemDlls = @(
    "kernel32.dll", "user32.dll", "gdi32.dll", "advapi32.dll", "shell32.dll",
    "ole32.dll", "oleaut32.dll", "ws2_32.dll", "winmm.dll", "opengl32.dll",
    "d3d9.dll", "d3d11.dll", "d3d12.dll", "d3dcompiler_47.dll", "dxgi.dll",
    "dwmapi.dll", "vulkan-1.dll", "imm32.dll", "comdlg32.dll", "version.dll",
    "setupapi.dll", "bcrypt.dll", "crypt32.dll", "wintrust.dll", "shlwapi.dll",
    "iphlpapi.dll", "userenv.dll", "dbghelp.dll", "psapi.dll", "rpcrt4.dll",
    "secur32.dll", "winhttp.dll", "powrprof.dll", "avrt.dll", "dsound.dll",
    "xinput1_4.dll", "xinput1_3.dll", "xinput9_1_0.dll", "mf.dll", "mfplat.dll",
    "mfreadwrite.dll", "mfuuid.dll", "ntdll.dll", "usp10.dll", "uxtheme.dll",
    "ksuser.dll", "netapi32.dll", "ucrtbase.dll", "msvcrt.dll", "vcruntime140.dll",
    "vcruntime140_1.dll", "msvcp140.dll", "api-ms-win-*", "ext-ms-*"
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
            $isOsSystem32 = Test-Path (Join-Path $env:SystemRoot "System32\$dep")
            if ($dep -like "libstdc++*" -or $dep -like "libgcc_s*" -or $dep -like "libwinpthread*") {
                $isOsSystem32 = $false
            }
            if (-not $ok -and -not $isOsSystem32 -and -not (Test-Path (Join-Path $OutDir $dep))) {
                throw "Core $($dll.Name) has disallowed unbundled runtime dependency: $dep"
            }
        }
    }
    Write-Host "[cores-win] DLL dependency audit passed."
}
