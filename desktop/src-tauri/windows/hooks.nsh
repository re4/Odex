; NSIS installer hooks (bundle.windows.nsis.installerHooks in tauri.conf.json).

; Odex 0.1.x was an Electron app installed by electron-builder: a different folder
; (%LOCALAPPDATA%\Programs\Odex) under a different uninstall key. Remove that copy before
; installing, so its files and shortcuts don't linger next to the native build. Its uninstaller
; keeps user data: ~/.odex (settings, threads) and the old profile in %APPDATA%\Odex, which still
; holds the key that saved API keys were encrypted with (they are re-encrypted on first start).
!define ODEX_ELECTRON_KEY "Software\1364db70-1536-5047-b623-11cd43d2d42a"

!macro NSIS_HOOK_PREINSTALL
  ReadRegStr $0 HKCU "${ODEX_ELECTRON_KEY}" "InstallLocation"
  ${If} $0 != ""
  ${AndIf} ${FileExists} "$0\Uninstall Odex.exe"
    DetailPrint "Removing Odex 0.1.x from $0"
    ; `_?=` runs the uninstaller in place and waits for it (otherwise it relaunches from %TEMP%
    ; and returns at once), so its shortcut cleanup is over before ours are created.
    ExecWait '"$0\Uninstall Odex.exe" /currentuser /S _?=$0'
    Delete "$0\Uninstall Odex.exe"
    RMDir "$0"
  ${EndIf}
!macroend
