# SPDX-License-Identifier: GPL-3.0-or-later
# Сборка Factorio Mod Manager (Rust + Tauri) под Windows.
#   .\build.ps1             release-exe: src-tauri\target\release\FactorioModManager.exe
#   .\build.ps1 -Installer  ещё и установщик NSIS: src-tauri\target\release\bundle\nsis\*-setup.exe
#   .\build.ps1 -Debug      отладочная сборка (быстрее, с консолью)
#
# Нужны Rust (rustup.rs) и компилятор C с windres: Visual Studio Build Tools (MSVC) или MinGW-w64 (GNU).
# Если Rust или MinGW стоят не в PATH, создайте рядом файл build.env.ps1 (он не попадает в git), например:
#   $env:RUSTUP_HOME = 'D:\tools\rust\rustup'
#   $env:CARGO_HOME  = 'D:\tools\rust\cargo'
#   $env:PATH = "D:\tools\mingw64\bin;$env:CARGO_HOME\bin;$env:PATH"
param([switch]$Installer, [switch]$Debug)
$ErrorActionPreference = 'Stop'
Set-Location $PSScriptRoot

$local = Join-Path $PSScriptRoot 'build.env.ps1'
if (Test-Path $local) { . $local }

if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
    Write-Host 'Не найден cargo. Установите Rust с https://rustup.rs или укажите путь в build.env.ps1.' -ForegroundColor Red
    exit 1
}
$hostTriple = (& rustc -vV | Select-String '^host:').ToString().Split(' ')[1]
Write-Host "Rust: $(& rustc --version) ($hostTriple)"
if ($hostTriple -like '*-gnu' -and -not (Get-Command windres -ErrorAction SilentlyContinue)) {
    Write-Host 'Для сборки windows-gnu нужен MinGW-w64 (gcc, windres) в PATH — например, WinLibs: https://winlibs.com' -ForegroundColor Red
    exit 1
}

Set-Location (Join-Path $PSScriptRoot 'src-tauri')
if ($Installer) {
    if (-not (& cargo tauri --version 2>$null)) {
        Write-Host 'Для установщика нужен Tauri CLI: cargo install tauri-cli --version "^2" --locked' -ForegroundColor Red
        exit 1
    }
    & cargo tauri build --bundles nsis
} elseif ($Debug) {
    & cargo build
} else {
    & cargo build --release
}
if ($LASTEXITCODE -ne 0) { Write-Host 'Сборка не удалась.' -ForegroundColor Red; exit $LASTEXITCODE }

$exe = if ($Debug) { 'target\debug\FactorioModManager.exe' } else { 'target\release\FactorioModManager.exe' }
$size = '{0:N1} МБ' -f ((Get-Item $exe).Length / 1MB)
Write-Host "Готово: src-tauri\$exe ($size)" -ForegroundColor Green
if ($Installer) {
    Get-ChildItem 'target\release\bundle\nsis\*.exe' | ForEach-Object {
        Write-Host ("Установщик: src-tauri\target\release\bundle\nsis\{0} ({1:N1} МБ)" -f $_.Name, ($_.Length / 1MB)) -ForegroundColor Green
    }
}
