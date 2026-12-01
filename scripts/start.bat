@echo off
rem Spusti cely vyvojovy stack Kinovny (tunel k DB, webove UI, server). Logika: start.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0start.ps1" %*
