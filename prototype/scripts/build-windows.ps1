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
$CoreRepo = $null
if ($env:RETROBOX_CORE_DIR) {
    $CoreRepo = (Resolve-Path $env:RETROBOX_CORE_DIR).Path
} else {
    $SiblingCoreRepo = Join-Path (Split-Path -Parent $Workspace) "RetroBoxCore"
    if (Test-Path $SiblingCoreRepo) {
        $CoreRepo = (Resolve-Path $SiblingCoreRepo).Path
    }
}
if ($CoreRepo -and ($env:RETROBOX_CORE_DIR -or (Test-Path (Join-Path $CoreRepo "dist\windows-x86_64")))) {
    $CoreSrc      = Join-Path $CoreRepo "dist\windows-x86_64"
    $VerifyScript = Join-Path $CoreRepo "scripts\verify-fceumm-windows.ps1"
} else {
    $CoreSrc      = Join-Path $Workspace "platforms\windows-x86_64"
    $VerifyScript = Join-Path $ScriptDir "verify-fceumm-windows.ps1"
}
if ($CoreRepo -and (Test-Path (Join-Path $CoreRepo "assets\freebios"))) {
    $FreeBios = Join-Path $CoreRepo "assets\freebios"
} else {
    $FreeBios = Join-Path $Workspace "platforms\macos\freebios"
}

Push-Location $Workspace
try {
    if (-not $AllowPartialCores) {
        $prevOutDir = $env:OUT_DIR
        try {
            $env:OUT_DIR = $CoreSrc
            if ($env:RETROBOX_CORE_RELEASE -eq "1") {
                python "$ScriptDir/core_release.py" --verify windows "$CoreSrc"
                if ($LASTEXITCODE -ne 0) { throw "Invalid RetroBoxCore release" }
            } else {
                & $VerifyScript
            }
        } finally {
            $env:OUT_DIR = $prevOutDir
        }
    }
    $Exe = Join-Path $Workspace "target\release\retrobox.exe"
    $IconSvg = Join-Path $Workspace "crates\retrobox-ui\assets\retrobox-icon.svg"
    $IconPng = Join-Path $Workspace "target\retrobox-icon.png"
    $IconIco = Join-Path $Workspace "target\RetroBox.ico"
    $RcFile = Join-Path $Workspace "platforms\windows\retrobox.rc"
    $GenRcFile = Join-Path $Workspace "target\retrobox-gen.rc"
    $ResFile = Join-Path $Workspace "target\retrobox.res"
    $RcExe = (Get-Command rc.exe -ErrorAction SilentlyContinue).Source
    $BuiltSinglePass = $false

    # Fast single-pass release build when ImageMagick can rasterize SVG -> ICO before Cargo links.
    if ($RcExe -and (Test-Path $RcFile) -and (Test-Path $IconSvg) -and (Get-Command magick -ErrorAction SilentlyContinue)) {
        & magick -background none $IconSvg -define icon:auto-resize=256,128,64,48,32,16 $IconIco
        if ($LASTEXITCODE -eq 0 -and (Test-Path $IconIco)) {
            $icoEscaped = $IconIco.Replace('\', '\\')
            $rcEscaped = $RcFile.Replace('\', '\\')
            Set-Content -Path $GenRcFile -Value "1 ICON `"$icoEscaped`"`r`n#include `"$rcEscaped`"" -Encoding Ascii
            & $RcExe /nologo /fo $ResFile $GenRcFile
            if ($LASTEXITCODE -eq 0) {
                $env:RETROBOX_WIN_RES_PATH = $ResFile
                $BuiltSinglePass = $true
            }
        }
    }

    # 1. Build release binary (single pass when pre-built .res is ready; otherwise export icon PNG & relink .res).
    cargo build --release -p retrobox-app --bin retrobox
    if ($LASTEXITCODE -ne 0) { throw "Initial cargo build failed" }

    if (-not $BuiltSinglePass) {
        & (Join-Path $ScriptDir "export-windows-icon.ps1") -Executable $Exe -Destination $IconPng
        if (Get-Command magick -ErrorAction SilentlyContinue) {
            & magick $IconPng -define icon:auto-resize=256,128,64,48,32,16 $IconIco
        } elseif (Get-Command python -ErrorAction SilentlyContinue) {
            python -c "import struct; png=open(r'$IconPng','rb').read(); open(r'$IconIco','wb').write(struct.pack('<HHHBBBBHHII',0,1,1,0,0,1,32,len(png),22)+png)"
        }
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
    }

    # 2. Stage portable distribution folder (`freebios` flat inside `bios/` root to match REQ_NDS & melonDS).
    if (Test-Path $Stage) { Remove-Item -Recurse -Force $Stage }
    New-Item -ItemType Directory -Force -Path $Stage, "$Stage\cores", "$Stage\bios" | Out-Null
    Copy-Item -Force $Exe (Join-Path $Stage "RetroBox.exe")
    Copy-Item -Force (Join-Path $Workspace "platforms\THIRD_PARTY.md") (Join-Path $Stage "THIRD_PARTY.md")
    $RootLic = Join-Path $Workspace "LICENSE"
    if (Test-Path $RootLic) { Copy-Item -Force $RootLic (Join-Path $Stage "LICENSE") }
    if (Test-Path (Join-Path $CoreSrc "licenses")) {
        New-Item -ItemType Directory -Force -Path "$Stage\licenses" | Out-Null
        Copy-Item -Recurse -Force (Join-Path $CoreSrc "licenses\*") "$Stage\licenses\"
    }
    Copy-Item -Force "$FreeBios\*" (Join-Path $Stage "bios\")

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
