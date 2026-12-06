@echo off
rem Factorio Mod Manager launcher (ASCII only: Cyrillic text in .bat files breaks cmd parsing)
title Factorio Mod Manager
cd /d "%~dp0"

set "PY="
where py >nul 2>nul && set "PY=py -3"
if not defined PY where python >nul 2>nul && set "PY=python"
if not defined PY (
  echo Python 3.9+ not found. Install it from https://www.python.org/downloads/
  pause
  exit /b 1
)

%PY% "%~dp0app.py" %*
if errorlevel 1 (
  echo.
  echo Factorio Mod Manager stopped with an error. See the messages above.
  pause
)
