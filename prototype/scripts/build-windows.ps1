<#
.SYNOPSIS
Builds RetroBox.exe (release) with embedded DPI/UTF-8 manifest and generated multi-size .ico,
and stages target/win-dist/ with all bundled cores, open-source BIOS, trimmed JRE, and licenses.
#>
[CmdletBinding()]
param(
    [switch]$AllowPartialCores
)

$ErrorActionPreference = "Stop"
$ScriptDir = Split-Path -Parent $MyInvocation.MyCommand.Path
$Workspace = (Resolve-Path (Join-Path $ScriptDir "..\..")).Path
$Stage     = Join-Path $Workspace "target\win-dist"
$CoreSrc   = Join-Path $Workspace "platforms\windows-x86_64"
$FreeBios  = Join-Path $Workspace "platforms\macos\freebios"

Push-Location $Workspace
try {
    # 1. Build initial release binary to render PNG icon from SVG, then compile .res (icon + version).
    cargo build --release -p retrobox-app --bin retrobox
    if ($LASTEXITCODE -ne 0) { throw "Initial cargo build failed" }

    $Exe = Join-Path $Workspace "target\release\retrobox.exe"
    $IconPng = Join-Path $Workspace "target\retrobox-icon.png"
    $IconIco = Join-Path $Workspace "target\RetroBox.ico"
    & $Exe --export-icon-png $IconPng

    if (Get-Command magick -ErrorAction SilentlyContinue) {
        magick $IconPng -define icon:auto-resize=256,128,64,48,32,16 $IconIco
    } elseif (Get-Command python -ErrorAction SilentlyContinue) {
        python -c "import struct; png=open(r'$IconPng','rb').read(); open(r'$IconIco','wb').write(struct.pack('<HHHBBBBHHII',0,1,1,0,0,1,32,len(png),22)+png)"
    }

    $RcFile = Join-Path $Workspace "platforms\windows\retrobox.rc"
    $GenRcFile = Join-Path $Workspace "target\retrobox-gen.rc"
    $ResFile = Join-Path $Workspace "target\retrobox.res"
    $RcExe = (Get-Command rc.exe -ErrorAction SilentlyContinue).Source
    if ($RcExe -and (Test-Path $RcFile) -and (Test-Path $IconIco)) {
        $icoEscaped = $IconIco.Replace('\', '\\')
        $rcEscaped = $RcFile.Replace('\', '\\')
        Set-Content -Path $GenRcFile -Value "1 ICON `"$icoEscaped`"`r`n#include `"$rcEscaped`"" -Encoding Ascii
        & $RcExe /nologo /fo $ResFile $GenRcFile
        if ($LASTEXITCODE -eq 0) {
            $env:RETROBOX_WIN_RES_PATH = $ResFile
            cargo build --release -p retrobox-app --bin retrobox
            if ($LASTEXITCODE -ne 0) { throw "Final cargo build with icon resource failed" }
        }
    }

    # 2. Stage portable distribution folder.
    if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
    New-Item -ItemType Directory -Force -Path $Stage, "$Stage\cores", "$Stage\bios\freebios" | Out-Null
    Copy-Item -Force $Exe (Join-Path $Stage "RetroBox.exe")
    Copy-Item -Force (Join-Path $Workspace "platforms\THIRD_PARTY.md") (Join-Path $Stage "THIRD_PARTY.md")
    $RootLic = Join-Path $Workspace "LICENSE"
    if (Test-Path $RootLic) { Copy-Item -Force $RootLic (Join-Path $Stage "LICENSE") }
    if (Test-Path (Join-Path $CoreSrc "licenses")) {
        New-Item -ItemType Directory -Force -Path "$Stage\licenses" | Out-Null
        Copy-Item -Recurse -Force (Join-Path $CoreSrc "licenses\*") "$Stage\licenses\"
    }
    Copy-Item -Force "$FreeBios\*" (Join-Path $Stage "bios\freebios\")

    $ExpectedCores = @(
        "fceumm_libretro.dll","melonds_libretro.dll","gambatte_libretro.dll","mgba_libretro.dll",
        "snes9x_libretro.dll","genesis_plus_gx_libretro.dll","mednafen_pce_libretro.dll",
        "fbneo_libretro.dll","mame2003_plus_libretro.dll","pcsx_rearmed_libretro.dll",
        "ppsspp_libretro.dll","stella2014_libretro.dll","mednafen_wswan_libretro.dll",
        "mednafen_ngp_libretro.dll","mednafen_pcfx_libretro.dll","mednafen_saturn_libretro.dll",
        "picodrive_libretro.dll","mupen64plus_next_libretro.dll","parallel_dc_libretro.dll",
        "dolphin_libretro.dll","pcsx2_libretro.dll","citra_libretro.dll",
        "ruffle_libretro.dll","freej2me_libretro.dll"
    )
    $Missing = @()
    foreach ($dll in $ExpectedCores) {
        $src = Join-Path $CoreSrc $dll
        if (Test-Path $src) {
            Copy-Item -Force $src (Join-Path $Stage "cores\$dll")
        } else {
            $Missing += $dll
        }
    }
    if ($Missing.Count -gt 0 -and -not $AllowPartialCores) {
        throw "Missing Windows cores in $CoreSrc : $($Missing -join ', '). Run build-cores-windows.ps1 first or pass -AllowPartialCores for CI."
    }

    foreach ($dll in @("vita3k_libretro.dll", "cemu_libretro.dll")) {
        $src = Join-Path $CoreSrc $dll
        if (Test-Path $src) {
            Copy-Item -Force $src (Join-Path $Stage "cores\$dll")
        }
    }

    if (Test-Path (Join-Path $CoreSrc "jre\bin\javaw.exe")) {
        Copy-Item -Recurse -Force (Join-Path $CoreSrc "jre") (Join-Path $Stage "jre")
    }
    if (Test-Path (Join-Path $CoreSrc "freej2me-lr.jar")) {
        Copy-Item -Force (Join-Path $CoreSrc "freej2me-lr.jar") (Join-Path $Stage "bios\freej2me-lr.jar")
    }
    if (Test-Path (Join-Path $CoreSrc "PPSSPP\assets")) {
        New-Item -ItemType Directory -Force -Path "$Stage\bios\PPSSPP\assets" | Out-Null
        Copy-Item -Recurse -Force (Join-Path $CoreSrc "PPSSPP\assets\*") (Join-Path $Stage "bios\PPSSPP\assets\")
    }

    Write-Host "[build-windows] Staged -> $Stage (missing optional cores: $($Missing.Count))"
} finally {
    Remove-Item Env:\RETROBOX_WIN_RES_PATH -ErrorAction SilentlyContinue
    Pop-Location
}
