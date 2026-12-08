Unicode True

!include "MUI2.nsh"
!include "FileFunc.nsh"

!ifndef VERSION
  !error "VERSION must be defined"
!endif
!ifndef STAGE_DIR
  !error "STAGE_DIR must be defined"
!endif
!ifndef OUTFILE
  !error "OUTFILE must be defined"
!endif
!ifndef ICON_PATH
  !error "ICON_PATH must be defined"
!endif

!define APP_NAME "Emc²"
!define OLD_GPUI_NAME "EmcÂ²"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Emc2-GPUI"
; electron-builder's UUIDv5 for the v0.4.0 appId dev.screen.aggregate-mail.
!define ELECTRON_GUID "46153ccc-ec75-599c-959c-fab2a1719a2a"
!define ELECTRON_INSTALL_KEY "Software\${ELECTRON_GUID}"
!define ELECTRON_UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\${ELECTRON_GUID}"

Name "${APP_NAME}"
OutFile "${OUTFILE}"
InstallDir "$LOCALAPPDATA\Programs\Emc2-GPUI"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
RequestExecutionLevel user
SetCompressor /SOLID lzma

!define MUI_ICON "${ICON_PATH}"
!define MUI_UNICON "${ICON_PATH}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\Emc2.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Launch ${APP_NAME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Function .onInstSuccess
  ${GetParameters} $R0
  ClearErrors
  ${GetOptions} $R0 "--force-run" $R1
  IfErrors done
  Exec "$INSTDIR\Emc2.exe"
done:
FunctionEnd

Function RemoveElectron
  ReadRegStr $0 HKCU "${ELECTRON_INSTALL_KEY}" "InstallLocation"
  StrCmp $0 "" done
  IfFileExists "$0\Uninstall ${APP_NAME}.exe" 0 failed
  InitPluginsDir
  ClearErrors
  CopyFiles /SILENT /FILESONLY "$0\Uninstall ${APP_NAME}.exe" "$PLUGINSDIR"
  IfErrors failed
  ExecWait '"$PLUGINSDIR\Uninstall ${APP_NAME}.exe" /currentuser /S --updated _?=$0' $1
  IfErrors failed
  StrCmp $1 0 0 failed
  IfFileExists "$0\Emc².exe" failed
  ReadRegStr $1 HKCU "${ELECTRON_UNINSTALL_KEY}" "UninstallString"
  StrCmp $1 "" done
failed:
  MessageBox MB_OK|MB_ICONSTOP "Could not remove the previous ${APP_NAME} installation. Uninstall it from Windows Settings, then run this installer again." /SD IDOK
  SetErrorLevel 1
  Abort
done:
FunctionEnd

Section "Install"
  Call RemoveElectron
  SetOutPath "$INSTDIR"

  File "${STAGE_DIR}\Emc2.exe"
  File "${STAGE_DIR}\emc2-gpui-prototype.exe"
  File "${STAGE_DIR}\emc2-mail-service.exe"
  File "${STAGE_DIR}\icon.ico"

  WriteUninstaller "$INSTDIR\Uninstall.exe"

  Delete "$DESKTOP\${OLD_GPUI_NAME}.lnk"
  Delete "$SMPROGRAMS\${OLD_GPUI_NAME}\${OLD_GPUI_NAME}.lnk"
  Delete "$SMPROGRAMS\${OLD_GPUI_NAME}\Uninstall ${OLD_GPUI_NAME}.lnk"
  RMDir "$SMPROGRAMS\${OLD_GPUI_NAME}"

  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk" "$INSTDIR\Emc2.exe" "" "$INSTDIR\icon.ico" 0
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\icon.ico" 0
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\Emc2.exe" "" "$INSTDIR\icon.ico" 0

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Screen"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  RMDir "$SMPROGRAMS\${APP_NAME}"

  Delete "$INSTDIR\Emc2.exe"
  Delete "$INSTDIR\emc2-gpui-prototype.exe"
  Delete "$INSTDIR\emc2-mail-service.exe"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
