@echo off
rem Rucni deploy Kinovny na Linux server (posledni commit). Logika: deploy.ps1
powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0deploy.ps1" %*
