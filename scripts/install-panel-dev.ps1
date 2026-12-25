param(
    [switch]$EnableDebugMode
)

$ErrorActionPreference = "Stop"
$source = Join-Path (Split-Path -Parent $PSScriptRoot) "plugin"
if (-not (Test-Path -LiteralPath (Join-Path $source "CSXS\manifest.xml"))) {
    $source = Split-Path -Parent $PSScriptRoot
}
if (-not (Test-Path -LiteralPath (Join-Path $source "CSXS\manifest.xml"))) {
    throw "找不到 AnimatePanel 插件源文件。"
}
$extensions = Join-Path $env:APPDATA "Adobe\CEP\extensions"
$target = Join-Path $extensions "com.sequencefx.animate.panel"
$resolvedExtensions = [System.IO.Path]::GetFullPath($extensions)
$resolvedTarget = [System.IO.Path]::GetFullPath($target)
if (-not $resolvedTarget.StartsWith($resolvedExtensions, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "插件目标不在当前用户的 CEP 扩展目录内。"
}
New-Item -ItemType Directory -Path $extensions -Force | Out-Null
if (Test-Path -LiteralPath $target) { Remove-Item -LiteralPath $target -Recurse -Force }
Copy-Item -LiteralPath $source -Destination $target -Recurse

if ($EnableDebugMode) {
    foreach ($version in 10,11,12) {
        $key = "HKCU:\Software\Adobe\CSXS.$version"
        New-Item -Path $key -Force | Out-Null
        New-ItemProperty -Path $key -Name "PlayerDebugMode" -Value "1" -PropertyType String -Force | Out-Null
    }
    Write-Host "已安装开发版面板并启用 CEP 调试加载。重新启动 Animate 后，从「窗口 > 扩展 > SequenceFX」打开。"
} else {
    Write-Host "已复制开发版面板。正式签名前，Animate 需要 CEP 调试模式或签名 ZXP 才会加载。"
}

