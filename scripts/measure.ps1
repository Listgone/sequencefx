param(
    [string]$Executable = (Join-Path (Split-Path -Parent $PSScriptRoot) "dist\SequenceFX\SequenceFX.exe")
)

$ErrorActionPreference = "Stop"
if (-not (Test-Path -LiteralPath $Executable)) { throw "找不到可执行文件：$Executable" }
$started = Get-Date
$process = Start-Process -FilePath $Executable -PassThru
try {
    $deadline = (Get-Date).AddSeconds(10)
    do {
        Start-Sleep -Milliseconds 100
        $process.Refresh()
    } while (-not $process.HasExited -and $process.MainWindowHandle -eq 0 -and (Get-Date) -lt $deadline)
    $readySeconds = ((Get-Date) - $started).TotalSeconds
    Start-Sleep -Seconds 2
    $process.Refresh()
    $info = Get-CimInstance Win32_Process -Filter "ProcessId=$($process.Id)"
    [PSCustomObject]@{
        ExecutableMB = [math]::Round((Get-Item -LiteralPath $Executable).Length / 1MB, 2)
        WindowCreated = ($process.MainWindowHandle -ne 0)
        ReadySeconds = [math]::Round($readySeconds, 2)
        WorkingSetMB = [math]::Round($info.WorkingSetSize / 1MB, 1)
        PrivateMemoryMB = [math]::Round($info.PrivatePageCount / 1MB, 1)
        Threads = $info.ThreadCount
    } | Format-List
} finally {
    if (-not $process.HasExited) { Stop-Process -Id $process.Id -Force }
}

