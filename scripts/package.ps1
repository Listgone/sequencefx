param(
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"
$root = Split-Path -Parent $PSScriptRoot
if (-not $SkipBuild) {
    & (Join-Path $PSScriptRoot "build.ps1")
    if ($LASTEXITCODE -ne 0) { throw "构建失败，未打包。" }
}

$exe = Join-Path $root "target\release\sequencefx.exe"
if (-not (Test-Path -LiteralPath $exe)) { throw "请先运行 scripts\build.ps1。" }
$workspaceToml = Get-Content -LiteralPath (Join-Path $root "Cargo.toml") -Raw
$versionMatch = [regex]::Match(
    $workspaceToml,
    '(?ms)\[workspace\.package\].*?^version\s*=\s*"([^"]+)"'
)
if (-not $versionMatch.Success) { throw "无法从 Cargo.toml 读取工作区版本。" }
$version = $versionMatch.Groups[1].Value
$distRoot = Join-Path $root "dist"
$package = Join-Path $distRoot "SequenceFX"
$staging = Join-Path $distRoot ".SequenceFX-package"
$distFull = [System.IO.Path]::GetFullPath($distRoot)
$stagingFull = [System.IO.Path]::GetFullPath($staging)
if (-not $stagingFull.StartsWith($distFull, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "打包临时目录不在工作区 dist 内：$stagingFull"
}
if (Test-Path -LiteralPath $staging) {
    Remove-Item -LiteralPath $staging -Recurse -Force
}
New-Item -ItemType Directory -Path $staging -Force | Out-Null
Copy-Item -LiteralPath $exe -Destination (Join-Path $staging "SequenceFX.exe")
Copy-Item -LiteralPath (Join-Path $root "plugin") -Destination (Join-Path $staging "AnimatePanel") -Recurse
Copy-Item -LiteralPath (Join-Path $root "README.md") -Destination (Join-Path $staging "使用说明.md")
Copy-Item -LiteralPath (Join-Path $root "scripts\install-panel-dev.ps1") -Destination (Join-Path $staging "AnimatePanel\install-panel-dev.ps1")

$zip = Join-Path $distRoot "SequenceFX-$version-win64.zip"
if (Test-Path -LiteralPath $zip) { Remove-Item -LiteralPath $zip -Force }
Compress-Archive -Path (Join-Path $staging "*") -DestinationPath $zip -CompressionLevel Optimal

# Overlay the unpacked folder without deleting it, so a currently running older EXE does not
# prevent producing the authoritative ZIP or updating the other release files.
New-Item -ItemType Directory -Path $package -Force | Out-Null
$publishedFolder = $true
$publishedWarning = $null
$runningBackup = Join-Path $package "SequenceFX.previous.exe"
if (Test-Path -LiteralPath $runningBackup) {
    try { Remove-Item -LiteralPath $runningBackup -Force } catch {}
}
try {
    Copy-Item -LiteralPath (Join-Path $staging "SequenceFX.exe") -Destination (Join-Path $package "SequenceFX.exe") -Force
} catch {
    try {
        Move-Item -LiteralPath (Join-Path $package "SequenceFX.exe") -Destination $runningBackup -Force
        Copy-Item -LiteralPath (Join-Path $staging "SequenceFX.exe") -Destination (Join-Path $package "SequenceFX.exe")
        $publishedWarning = "已更新发布目录；正在运行的仍是旧进程。退出后重新打开 SequenceFX.exe 即可使用新版本。"
    } catch {
        $publishedFolder = $false
        $publishedWarning = "当前运行的 SequenceFX.exe 阻止覆盖；请退出旧程序后运行 package.ps1 -SkipBuild，或直接解压 ZIP。"
    }
}
$panelTarget = Join-Path $package "AnimatePanel"
if (Test-Path -LiteralPath $panelTarget) {
    Remove-Item -LiteralPath $panelTarget -Recurse -Force
}
Copy-Item -LiteralPath (Join-Path $staging "AnimatePanel") -Destination $panelTarget -Recurse
Copy-Item -LiteralPath (Join-Path $staging "使用说明.md") -Destination (Join-Path $package "使用说明.md") -Force
Remove-Item -LiteralPath $staging -Recurse -Force

$exeInfo = Get-Item -LiteralPath $exe
$zipInfo = Get-Item -LiteralPath $zip
[PSCustomObject]@{
    Executable = $exeInfo.FullName
    ExecutableMB = [math]::Round($exeInfo.Length / 1MB, 2)
    Version = $version
    Package = $zipInfo.FullName
    PackageMB = [math]::Round($zipInfo.Length / 1MB, 2)
    FolderUpdated = $publishedFolder
} | Format-List
if ($publishedWarning) { Write-Warning $publishedWarning }

