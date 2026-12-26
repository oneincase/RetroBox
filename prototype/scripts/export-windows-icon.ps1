# GUI subsystem executables do not reliably block PowerShell's call operator.
[CmdletBinding()]
param(
    [Parameter(Mandatory)][string]$Executable,
    [Parameter(Mandatory)][string]$Destination
)
$ErrorActionPreference = "Stop"
$exePath = (Resolve-Path -LiteralPath $Executable).Path
$outputPath = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Destination)
$directory = Split-Path -Parent $outputPath
New-Item -ItemType Directory -Path $directory -Force | Out-Null
$tempPath = Join-Path $directory ("retrobox-icon-{0}.png" -f [guid]::NewGuid())
try {
    $process = Start-Process -FilePath $exePath -ArgumentList @('--export-icon-png', ('"{0}"' -f $tempPath)) -PassThru -Wait
    if ($process.ExitCode -ne 0) {
        throw ("Icon export failed in {0} (exit 0x{1:X8})" -f $exePath, $process.ExitCode)
    }
    if (-not (Test-Path -LiteralPath $tempPath -PathType Leaf)) {
        throw "Icon exporter exited without creating $tempPath"
    }
    $png = [System.IO.File]::ReadAllBytes($tempPath)
    if ($png.Length -lt 24 -or [BitConverter]::ToString($png, 0, 8) -ne '89-50-4E-47-0D-0A-1A-0A') {
        throw "Invalid PNG from $exePath"
    }
    Move-Item -LiteralPath $tempPath -Destination $outputPath -Force
} finally {
    Remove-Item -LiteralPath $tempPath -Force -ErrorAction SilentlyContinue
}
