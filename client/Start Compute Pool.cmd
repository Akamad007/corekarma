@echo off
setlocal
pushd "%~dp0" || exit /b 1
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -File "%~dp0start.ps1"
set "result=%ERRORLEVEL%"
popd
pause
exit /b %result%
