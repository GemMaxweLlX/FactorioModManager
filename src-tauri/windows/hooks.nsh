; Хуки установщика NSIS (Tauri): переход со старой версии программы на Python + Qt.
;
; Старая версия ставилась своим установщиком (build_assets/setup_app.py) в выбранную папку
; (по умолчанию %LOCALAPPDATA%\Programs\Factorio Mod Manager): FactorioModManager.exe + папка _internal,
; ярлыки «Factorio Mod Manager» в меню «Пуск» и на рабочем столе, ключ реестра
; HKCU\...\Uninstall\FactorioModManager. Новая версия ставится в другую папку, и без этого хука
; в «Приложениях» остались бы две программы.
;
; Убираем только файлы старой программы. Настройки (%APPDATA%\FactorioModManager) не трогаем —
; новая версия читает их как есть. Папку удаляем, только если она опустела (в портативном режиме
; рядом лежат config.json и modpacks.json — они останутся).

Var FmmOldDir

!macro NSIS_HOOK_PREINSTALL
  ReadRegStr $FmmOldDir HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\FactorioModManager" "InstallLocation"
  ${If} $FmmOldDir != ""
  ${AndIf} ${FileExists} "$FmmOldDir\_internal\*.*"
    DetailPrint "Удаляю старую версию программы: $FmmOldDir"
    ; старая программа могла остаться запущенной — иначе её файлы не удалятся
    nsExec::Exec 'taskkill /F /IM FactorioModManager.exe'
    Pop $0
    Sleep 700
    Delete "$FmmOldDir\FactorioModManager.exe"
    RMDir /r "$FmmOldDir\_internal"
    RMDir "$FmmOldDir"
    Delete "$SMPROGRAMS\Factorio Mod Manager.lnk"
    Delete "$DESKTOP\Factorio Mod Manager.lnk"
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\FactorioModManager"
  ${EndIf}
!macroend
