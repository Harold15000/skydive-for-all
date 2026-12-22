@echo off
rem SPDX-License-Identifier: MIT
setlocal EnableExtensions DisableDelayedExpansion
pushd "%SystemRoot%\System32" || exit /b 1
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -STA -ExecutionPolicy Bypass -File "%~dp0Install.ps1"
set "result=%errorlevel%"
popd
if not "%result%"=="0" echo Setup did not finish. Check the message above.
pause
exit /b %result%
