# Win32 运行级验证脚本(历史 M7.5-R)。用法:pwsh scripts/check-win32-run.ps1 -TimeoutSec 40
# 注意(ADR-018 / Stage 5F): 旧 crate `forma-shell-native-win32` 及其 `window` example
# 已合并为 `forma-platform`(纯 rlib,`crates/forma-platform/src/win32/`);
# 现行 Windows 11 实时 GUI 验证入口为 `forma-workbench`
# (`cargo run --release -p forma-workbench --no-default-features -- --platform windows`)。
# 下方保留历史脚本步骤供追溯,未在无 Win32 example 环境下改动其快照断言。
# 历史交互判据见 docs/archive/design-phases/PHASE-5-SHELL-M7.5-WIN32-RUN-CHECKLIST.md。
param([int]$TimeoutSec = 40)

$ErrorActionPreference = 'Stop'
$fail = 0
function Step($name, [scriptblock]$body) {
    try {
        & $body
        Write-Host "PASS $name"
    } catch {
        Write-Host "FAIL $name : $($_.Exception.Message)"
        $script:fail = 1
    }
}

Step 'OS is Windows' {
    if ($env:OS -ne 'Windows_NT') { throw "not Windows (OS=$env:OS)" }
    $v = [System.Environment]::OSVersion.VersionString
    Write-Host "  $v"
}

Step 'toolchain host is x86_64-pc-windows-msvc' {
    $hostLine = (rustc -vV | Select-String '^host:').ToString()
    if ($hostLine -notmatch 'windows-msvc') { throw $hostLine }
    Write-Host "  $hostLine"
}

Step 'build win32 example' {
    cargo build -p forma-shell-native-win32 --example window
    if ($LASTEXITCODE -ne 0) { throw "cargo build failed ($LASTEXITCODE)" }
}

Step 'run with snapshot' {
    $env:FORMA_SNAPSHOT = '1'
    $p = Start-Process -FilePath 'cargo' `
        -ArgumentList 'run','-q','-p','forma-shell-native-win32','--example','window' `
        -PassThru -WindowStyle Hidden
    if (-not $p.WaitForExit($TimeoutSec * 1000)) {
        $p.Kill()
        throw "example did not exit within ${TimeoutSec}s (snapshot mode should self-exit in 30s)"
    }
    if ($p.ExitCode -ne 0) { throw "example exit code $($p.ExitCode)" }
}

Step 'snapshot png exists and is a PNG' {
    $png = 'target/win32-window-frame.png'
    if (-not (Test-Path $png)) { throw "$png missing" }
    $bytes = [System.IO.File]::ReadAllBytes((Resolve-Path $png))
    if ($bytes.Length -lt 8) { throw 'png too small' }
    $magic = -join ($bytes[0..7] | ForEach-Object { $_.ToString('x2') })
    if ($magic -ne '89504e470d0a1a0a') { throw "bad PNG magic $magic" }
    $hash = (Get-FileHash $png -Algorithm SHA256).Hash
    Write-Host "  $png $($bytes.Length) bytes sha256=$hash"
}

if ($fail -ne 0) {
    Write-Host 'RESULT: FAIL — attach output + screenshots to the issue/PR.'
    exit 1
}
Write-Host 'RESULT: PASS (automated part) — now do the 5 manual checks in the checklist.'
exit 0
