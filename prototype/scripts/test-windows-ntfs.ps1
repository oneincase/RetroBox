# Only a newly created, bounded VHD is eligible. Never write filler to a runner drive.
param([Parameter(Mandatory)][string]$TestExe)
$ErrorActionPreference = "Stop"
$token = [Guid]::NewGuid().ToString("N")
$dir = Join-Path $env:RUNNER_TEMP ("retrobox-ntfs-" + $token)
New-Item -ItemType Directory -Path $dir | Out-Null
$image = Join-Path $dir "update.vhd"
$scriptFile = Join-Path $dir "create.txt"
$label = "RB" + $token.Substring(0,12)
function Get-TestDisk {
    $disk = Get-DiskImage -ImagePath $image | Get-Disk
    if (!$disk -or $disk.IsBoot -or $disk.IsSystem -or $disk.Size -gt 161MB -or $disk.Size -lt 150MB) {
        throw "Not the isolated 160 MiB test disk"
    }
    return $disk
}
function Assert-TestVolume {
    $disk = Get-TestDisk
    $partition = Get-Partition -DriveLetter $letter
    $volume = $partition | Get-Volume
    if ($partition.DiskNumber -ne $disk.Number -or $volume.FileSystemLabel -ne $label -or
        $volume.FileSystem -ne "NTFS" -or $volume.Size -gt 161MB) {
        throw "Test volume identity changed"
    }
}
function Invoke-Phase($phase, $code) {
    Assert-TestVolume
    $env:RB_VHD_PHASE = $phase
    $proc = Start-Process -FilePath $TestExe -ArgumentList '--ignored --exact tests::ntfs_disk_full --nocapture' -PassThru -Wait -NoNewWindow
    if ($proc.ExitCode -ne $code) { throw "NTFS $phase returned $($proc.ExitCode), expected $code" }
}
try {
    # diskpart only creates an image. Partitioning is scoped by image path and size.
    "create vdisk file=`"$image`" maximum=160 type=expandable" | Set-Content -Encoding Ascii $scriptFile
    diskpart /s $scriptFile
    if ($LASTEXITCODE -ne 0 -or !(Test-Path -LiteralPath $image)) { throw "VHD creation failed" }
    Mount-DiskImage -ImagePath $image -NoDriveLetter | Out-Null
    $disk = Get-TestDisk
    if ($disk.PartitionStyle -ne "RAW") { throw "Unexpected initialized disk" }
    $partition = $disk | Initialize-Disk -PartitionStyle MBR -PassThru |
        New-Partition -UseMaximumSize -AssignDriveLetter
    $partition | Format-Volume -FileSystem NTFS -NewFileSystemLabel $label -Confirm:$false -Force | Out-Null
    $letter = $partition.DriveLetter
    Assert-TestVolume
    $env:RB_VHD_ROOT = "${letter}:\$token"
    New-Item -ItemType Directory -Path $env:RB_VHD_ROOT | Out-Null
    Invoke-Phase "interrupt" 33
    Write-Host "NTFS ERROR_DISK_FULL confirmed after replacement. Detaching isolated VHD."
    Dismount-DiskImage -ImagePath $image | Out-Null
    Mount-DiskImage -ImagePath $image -NoDriveLetter | Out-Null
    $part = Get-TestDisk | Get-Partition | Where-Object PartitionNumber -eq $partition.PartitionNumber
    if (!$part.DriveLetter -or $part.DriveLetter -ne $letter) {
        $part | Set-Partition -NewDriveLetter $letter
    }
    Invoke-Phase "restore" 0
    if ([IO.File]::ReadAllText((Join-Path $env:RB_VHD_ROOT "verified")) -ne "ok") {
        throw "Missing restore receipt"
    }
    Write-Host "NTFS remount, repeated recovery, data check and upgrade retry passed"
} finally {
    if (Test-Path -LiteralPath $image) {
        if ((Get-DiskImage -ImagePath $image).Attached) {
            Dismount-DiskImage -ImagePath $image | Out-Null
        }
        Remove-Item -LiteralPath $image
    }
    Remove-Item Env:RB_VHD_PHASE, Env:RB_VHD_ROOT -ErrorAction SilentlyContinue
}
