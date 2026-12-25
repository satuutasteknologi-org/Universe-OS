@echo off
:: run-vbox.bat -- Launch Universe OS in VirtualBox

cd /d "%~dp0"
powershell -ExecutionPolicy Bypass -File "%~dp0run-vbox.ps1"
pause
