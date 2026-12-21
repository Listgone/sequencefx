param(
    [switch]$Run
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
$vsRoot = "C:\Program Files (x86)\Microsoft Visual Studio\2022\BuildTools"
$vsDev = Join-Path $vsRoot "Common7\Tools\VsDevCmd.bat"
if (-not (Test-Path -LiteralPath $vsDev)) {
    $found = Get-ChildItem "C:\Program Files\Microsoft Visual Studio","C:\Program Files (x86)\Microsoft Visual Studio" -Recurse -Filter "VsDevCmd.bat" -ErrorAction SilentlyContinue | Select-Object -First 1
    if (-not $found) { throw "找不到 Visual Studio Build Tools 的 VsDevCmd.bat。" }
    $vsDev = $found.FullName
}

Push-Location $root
try {
    $command = 'call "' + $vsDev + '" -arch=x64 -host_arch=x64 >nul && cargo build --release -p sequencefx'
    & cmd.exe /d /c $command
    if ($LASTEXITCODE -ne 0) { throw "Rust release 构建失败。" }
    $exe = Join-Path $root "target\release\sequencefx.exe"
    if (-not (Test-Path -LiteralPath $exe)) { throw "没有生成 sequencefx.exe。" }
    Write-Host "已生成：$exe"
    if ($Run) { Start-Process -FilePath $exe }
} finally {
    Pop-Location
}

