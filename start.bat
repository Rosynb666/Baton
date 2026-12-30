@echo off
setlocal EnableExtensions DisableDelayedExpansion
chcp 65001 >nul

rem Pass the database path and port via Baton's native environment options.
if not defined PORT set "PORT=3840"
if not defined BATON_DB_PATH set "BATON_DB_PATH=%~dp0data\baton.db"
set "BIN=%~dp0bin\baton.exe"
if not exist "%BIN%" set "BIN=%~dp0target\release\baton.exe"
if not exist "%BIN%" set "BIN=%~dp0target\debug\baton.exe"
if not exist "%BIN%" (
    echo [Baton] 未找到 baton.exe，请检查解压后的 bin 目录。 1>&2
    exit /b 1
)

echo [Baton] 数据文件 "%BATON_DB_PATH%"
echo [Baton] 按 Ctrl+C 停止服务
set "OPEN_BROWSER=--open-browser"
if "%BATON_NO_BROWSER%"=="1" set "OPEN_BROWSER="
"%BIN%" serve %OPEN_BROWSER%
exit /b %ERRORLEVEL%
