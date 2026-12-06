@echo off
rem The CrossFX driver gate kit: the step B4-uninstall-fxsound (kit-step.ps1). It never waits for a key.
setlocal EnableDelayedExpansion
"%SystemRoot%\System32\WindowsPowerShell\v1.0\powershell.exe" -NoLogo -NoProfile -NonInteractive -ExecutionPolicy Bypass -File "%~dp0kit-step.ps1" -Step B4-uninstall-fxsound & exit /b !ERRORLEVEL!
