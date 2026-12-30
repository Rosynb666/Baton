param(
    [ValidateRange(0, 65535)]
    [int]$Port = $(if ($env:PORT) { [int]$env:PORT } else { 3840 }),
    [string]$DbPath = $env:BATON_DB_PATH,
    [switch]$NoBrowser
)

$ErrorActionPreference = "Stop"
[Console]::OutputEncoding = [System.Text.Encoding]::UTF8

if ([string]::IsNullOrWhiteSpace($DbPath)) {
    $DbPath = Join-Path $PSScriptRoot "data\baton.db"
}

$Bin = @("bin\baton.exe", "target\release\baton.exe", "target\debug\baton.exe") |
    ForEach-Object { Join-Path $PSScriptRoot $_ } |
    Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
    Select-Object -First 1

if (-not $Bin) {
    Write-Error "[Baton] 未找到 baton.exe，请检查解压后的 bin 目录。"
}

$BatonArgs = @("--db=$DbPath", "serve", "--port=$Port")
if (-not $NoBrowser -and $env:BATON_NO_BROWSER -ne "1") {
    $BatonArgs += "--open-browser"
}

Write-Host "[Baton] 数据文件 $DbPath"
Write-Host "[Baton] 按 Ctrl+C 停止服务"
& $Bin @BatonArgs
exit $LASTEXITCODE
