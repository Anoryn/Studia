@echo off
chcp 65001 >nul
title Studia
set "PS=powershell"
where pwsh >nul 2>nul && set "PS=pwsh"
set "SCRIPTS=%~dp0scripts"

rem 带参数时直接透传给 launch.ps1（例如 Studia.bat -Status / -NoApp / -Stop）
if not "%~1"=="" goto launch

:menu
echo.
echo   ============== Studia ==============
echo   1. 启动（默认，直接回车）
echo   2. 停止
echo   3. 查看服务状态
echo   4. 仅构建（更新 bin\）
echo   5. 构建并打包安装包（installer\）
echo   6. 仅重编后端（改 server 后快速更新，增量）
echo   ========================================
set "choice="
set /p "choice=请输入序号后回车 [1]: "
if "%choice%"=="" set "choice=1"
if "%choice%"=="1" goto launch
if "%choice%"=="2" goto stop
if "%choice%"=="3" goto status
if "%choice%"=="4" goto build
if "%choice%"=="5" goto pack
if "%choice%"=="6" goto buildserver
goto menu

:launch
%PS% -NoProfile -ExecutionPolicy Bypass -File "%SCRIPTS%\launch.ps1" %*
if errorlevel 1 pause
exit /b

:stop
%PS% -NoProfile -ExecutionPolicy Bypass -File "%SCRIPTS%\launch.ps1" -Stop
pause
exit /b

:status
%PS% -NoProfile -ExecutionPolicy Bypass -File "%SCRIPTS%\launch.ps1" -Status
pause
exit /b

:build
%PS% -NoProfile -ExecutionPolicy Bypass -File "%SCRIPTS%\build.ps1"
pause
exit /b

:pack
%PS% -NoProfile -ExecutionPolicy Bypass -File "%SCRIPTS%\package.ps1"
pause
exit /b

:buildserver
%PS% -NoProfile -ExecutionPolicy Bypass -File "%SCRIPTS%\build.ps1" -ServerOnly
pause
exit /b