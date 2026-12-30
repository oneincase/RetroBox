# Run on a disposable Windows CI runner with an isolated installation and no real saves.
$ErrorActionPreference = "Stop"
$root = Join-Path $env:RUNNER_TEMP ("rb-" + [guid]::NewGuid())
$src = Join-Path $root "payload"
$dst = Join-Path $root "测试 安装 & game!"
$setup = Join-Path $root "setup.exe"
$nsis = Join-Path ${env:ProgramFiles(x86)} "NSIS\makensis.exe"
if (!(Test-Path $nsis)) {
    choco install nsis -y --no-progress
    if ($LASTEXITCODE -ne 0) { throw "NSIS installation failed" }
}
New-Item -ItemType Directory -Path "$src\cores" -Force | Out-Null
$env:RB_DST = $dst
& rustc --test --edition 2021 -Dwarnings "$PSScriptRoot\windows_install.rs" -o "$root\recovery-tests.exe"
if ($LASTEXITCODE -ne 0) { throw "recovery test build failed" }
& "$root\recovery-tests.exe"
if ($LASTEXITCODE -ne 0) { throw "interrupted installation recovery failed" }
& "$PSScriptRoot\test-windows-ntfs.ps1" -TestExe "$root\recovery-tests.exe"
& rustc --edition 2021 -Dwarnings "$PSScriptRoot\windows_install.rs" -o "$src\install-helper.exe"
if ($LASTEXITCODE -ne 0) { throw "helper build failed" }
@'
fn main() {
    if std::env::args().nth(1).as_deref() == Some("--update-ui-probe") &&
        std::env::args().nth(2).as_deref() == Some("0.3.1") &&
        std::env::var_os("RB_FAIL_PROBE").is_none() {
        std::process::exit(42);
    }
    std::process::exit(1);
}
'@ | Set-Content -Encoding Ascii "$root\stub.rs"
& rustc "$root\stub.rs" -o "$src\RetroBox.exe"
if ($LASTEXITCODE -ne 0) { throw "stub build failed" }
Remove-Item "$src\*.pdb" -ErrorAction SilentlyContinue
function Build-Setup {
    & $nsis /V2 "/DVERSION=0.3.1" "/DSTAGE_DIR=$src" "/DOUT_FILE=$setup" "$PSScriptRoot\retrobox.nsi"
    if ($LASTEXITCODE -ne 0) { throw "installer build failed" }
}
function Invoke-Setup([bool]$expectSuccess) {
    $proc = Start-Process -FilePath $setup -ArgumentList "/S" -Wait -PassThru
    if (($proc.ExitCode -eq 0) -ne $expectSuccess) { throw "Unexpected installer exit $($proc.ExitCode)" }
}
function Assert-Contents($file, $text) {
    if ([IO.File]::ReadAllText("$dst\$file") -ne $text) { throw "Unexpected content of $file" }
}
[IO.File]::WriteAllText("$src\cores\z.dll","old")
Build-Setup
$env:RB_FAIL_PROBE = "1"
Invoke-Setup $false
if (Test-Path "$dst\RetroBox.exe") { throw "Broken first install left behind" }
Remove-Item Env:RB_FAIL_PROBE
Invoke-Setup $true
Assert-Contents "cores\z.dll" "old"
[IO.File]::WriteAllText("$dst\extra.rom","user")
[IO.File]::WriteAllText("$dst\cores\extra.cfg","preferences")
New-Item -ItemType Directory "$dst\data" | Out-Null
[IO.File]::WriteAllText("$dst\data\slot","save")
[IO.File]::WriteAllText("$src\cores\a.dll","added")
[IO.File]::WriteAllText("$src\cores\z.dll","new")
Build-Setup
# Allow reads for backup but deny replacement after earlier entries have changed.
$locked = [IO.File]::Open("$dst\cores\z.dll","Open","Read","Read")
try { Invoke-Setup $false } finally { $locked.Dispose() }
if (Test-Path "$dst\cores\a.dll") { throw "Extra file after locked upgrade" }
Assert-Contents "cores\z.dll" "old"
$env:RB_FAIL_PROBE = "1"
Invoke-Setup $false
Remove-Item Env:RB_FAIL_PROBE
Assert-Contents "cores\z.dll" "old"
if (Test-Path "$dst\cores\a.dll") { throw "Extra file after failed launch" }
Invoke-Setup $true
Assert-Contents "cores\z.dll" "new"
Assert-Contents "cores\a.dll" "added"
Assert-Contents "extra.rom" "user"
Assert-Contents "cores\extra.cfg" "preferences"
Assert-Contents "data\slot" "save"
Write-Host "NSIS fresh install, lock failure, failed UI, rollback and retry passed"
