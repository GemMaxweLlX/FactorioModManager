@echo off
rem Rebuild FactorioModManager (Qt window) and its installer.
rem Needs: py -3 -m pip install PyQt6 PyQt6-WebEngine pyinstaller
rem Close FactorioModManager before building.
cd /d "%~dp0"
py -3 -m PyInstaller --noconfirm --clean --onedir --windowed --name FactorioModManager ^
  --icon "%~dp0build_assets\fmm.ico" --add-data "%~dp0index.html;." --add-data "%~dp0build_assets\fmm.ico;." --add-data "%~dp0i18n;i18n" ^
  --exclude-module webview --exclude-module clr_loader --exclude-module pythonnet --exclude-module tkinter ^
  --workpath build_assets\build --specpath build_assets --distpath build_assets\dist app.py
if errorlevel 1 goto fail
py -3 build_assets\prune.py build_assets\dist\FactorioModManager
if exist _internal rmdir /s /q _internal
xcopy /e /i /q /y build_assets\dist\FactorioModManager\_internal _internal >nul
copy /y build_assets\dist\FactorioModManager\FactorioModManager.exe FactorioModManager.exe >nul

rem ---- installer: app.zip inside a single Setup.exe ----
if exist build_assets\app.zip del build_assets\app.zip
powershell -NoProfile -Command "Compress-Archive -Path 'build_assets\dist\FactorioModManager\*' -DestinationPath 'build_assets\app.zip' -CompressionLevel Optimal"
if errorlevel 1 goto fail
py -3 -m PyInstaller --noconfirm --clean build_assets\FactorioModManager-Setup.spec --workpath build_assets\build_setup --distpath build_assets\dist
if errorlevel 1 goto fail
copy /y build_assets\dist\FactorioModManager-Setup.exe FactorioModManager-Setup.exe >nul
echo Done: FactorioModManager.exe + _internal, FactorioModManager-Setup.exe
pause
exit /b 0

:fail
echo Build failed.
pause
exit /b 1
