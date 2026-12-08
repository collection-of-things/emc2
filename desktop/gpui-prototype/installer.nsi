Unicode True

!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "LogicLib.nsh"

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

Var MachineElectron

!define MUI_ICON "${ICON_PATH}"
!define MUI_UNICON "${ICON_PATH}"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\Emc2.exe"
!define MUI_FINISHPAGE_RUN_FUNCTION LaunchGpui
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
  Call LaunchGpui
done:
FunctionEnd

Function LaunchGpui
  ${If} $MachineElectron == 1
    StrCpy $4 ""
    Call WaitForElectronExit
    ${If} $2 != 0
      DetailPrint "Not launching ${APP_NAME} because the previous app has not been confirmed closed."
      Return
    ${EndIf}
  ${EndIf}
  Exec "$INSTDIR\Emc2.exe"
FunctionEnd

Function WaitForElectronExit
  StrCpy $3 0
check:
  System::Call 'kernel32::SetEnvironmentVariableW(w "EMC2_LEGACY_INSTALL_DIR", w r4) i .r2'
  ${If} $2 == 0
    StrCpy $2 "error"
    Goto checkFailed
  ${EndIf}
  nsExec::Exec '"$SYSDIR\WindowsPowerShell\v1.0\powershell.exe" -NoProfile -NonInteractive -Command "$$ErrorActionPreference = $\'Stop$\'; \
    $$dir = $$env:EMC2_LEGACY_INSTALL_DIR; if ($$dir) { $$dir = [IO.Path]::GetFullPath($$dir).TrimEnd([char]92) + [char]92 }; \
    $$sid = [Security.Principal.WindowsIdentity]::GetCurrent().User.Value; \
    foreach ($$p in (Get-CimInstance Win32_Process -Filter ($\'Name = {0}{1}{0}$\' -f [char]39, $\'${APP_NAME}.exe$\'))) { \
      if ($$dir -and $$p.ExecutablePath) { if ($$p.ExecutablePath.StartsWith($$dir, [StringComparison]::OrdinalIgnoreCase)) { exit 2 }; continue }; \
      $$owner = Invoke-CimMethod -InputObject $$p -MethodName GetOwnerSid; \
      if ($$owner.ReturnValue -ne 0) { if (Get-Process -Id $$p.ProcessId -ErrorAction SilentlyContinue) { exit 3 }; continue }; \
      if ($$owner.Sid -eq $$sid) { if ($$dir) { exit 3 }; exit 2 } }; exit 0"'
  Pop $2
  System::Call 'kernel32::SetEnvironmentVariableW(w "EMC2_LEGACY_INSTALL_DIR", p 0)'
  StrCmp $2 0 ready
  StrCmp $2 2 0 checkFailed
  IntOp $3 $3 + 1
  IntCmp $3 12 ask 0 ask
  Sleep 250
  Goto check
ask:
  IfSilent ready
  MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "Quit the previous ${APP_NAME} app, then select Retry. This lets it save drafts and finish mail operations." /SD IDCANCEL IDRETRY check
  Return
checkFailed:
  MessageBox MB_OK|MB_ICONEXCLAMATION "Could not confirm the previous ${APP_NAME} app is closed. Quit it before continuing." /SD IDOK
ready:
FunctionEnd

!macro CheckDestinationAgainstElectron ROOT
  ReadRegStr $0 ${ROOT} "${ELECTRON_INSTALL_KEY}" "InstallLocation"
  ${If} $0 != ""
    ClearErrors
    ExecWait '"$PLUGINSDIR\Emc2.exe" --check-install-path "$INSTDIR\." "$0\."' $1
    IfErrors unsafe
    StrCmp $1 0 +1 unsafe
  ${EndIf}
!macroend

Function CheckDestination
  InitPluginsDir
  ClearErrors
  SetOutPath "$PLUGINSDIR"
  IfErrors unsafe
  File "${STAGE_DIR}\Emc2.exe"
  IfErrors unsafe
  !insertmacro CheckDestinationAgainstElectron HKCU
  SetRegView 64
  !insertmacro CheckDestinationAgainstElectron HKLM
  SetRegView 32
  !insertmacro CheckDestinationAgainstElectron HKLM
  Return
unsafe:
  MessageBox MB_OK|MB_ICONSTOP "Setup could not verify that the destination is separate from the previous ${APP_NAME} installation. Choose a different folder outside the previous installation and run setup again. The previous app has not been removed." /SD IDOK
  SetErrorLevel 1
  Abort
FunctionEnd

!macro FindMachineElectron
  ReadRegStr $0 HKLM "${ELECTRON_INSTALL_KEY}" "InstallLocation"
  ReadRegStr $1 HKLM "${ELECTRON_UNINSTALL_KEY}" "UninstallString"
  ${If} $0 != ""
  ${OrIf} $1 != ""
    StrCpy $MachineElectron 1
  ${EndIf}
!macroend

Function WarnAboutMachineElectron
  StrCpy $MachineElectron 0
  SetRegView 64
  !insertmacro FindMachineElectron
  SetRegView 32
  !insertmacro FindMachineElectron
  ${If} $MachineElectron == 1
    DetailPrint "Keeping the all-users ${APP_NAME} installation. An administrator can remove it in Windows Settings without deleting app data."
    MessageBox MB_OK|MB_ICONINFORMATION "The previous ${APP_NAME} was installed for all users and will stay installed. This setup installs ${APP_NAME} only for your account. An administrator can remove the old app in Windows Settings; do not select the option to delete app data." /SD IDOK
  ${EndIf}
FunctionEnd

Function RemoveElectron
  Call WarnAboutMachineElectron
  ReadRegStr $0 HKCU "${ELECTRON_INSTALL_KEY}" "InstallLocation"
  StrCmp $0 "" 0 legacyFound
  ReadRegStr $1 HKCU "${ELECTRON_UNINSTALL_KEY}" "UninstallString"
  StrCmp $1 "" done failed
legacyFound:
  IfFileExists "$0\Uninstall ${APP_NAME}.exe" 0 failed
  InitPluginsDir
  ClearErrors
  CopyFiles /SILENT /FILESONLY "$0\Uninstall ${APP_NAME}.exe" "$PLUGINSDIR"
  IfErrors failed
  StrCpy $4 "$0"
  Call WaitForElectronExit
  StrCmp $2 0 +3
  SetErrorLevel 1
  Abort
  ClearErrors
  ExecWait '"$PLUGINSDIR\Uninstall ${APP_NAME}.exe" /currentuser /S --updated _?=$0' $1
  IfErrors failed
  StrCmp $1 0 0 failed
  IfFileExists "$0\Emc².exe" failed
  ReadRegStr $1 HKCU "${ELECTRON_UNINSTALL_KEY}" "UninstallString"
  StrCmp $1 "" 0 failed
  ReadRegStr $1 HKCU "${ELECTRON_INSTALL_KEY}" "InstallLocation"
  StrCmp $1 "" done
failed:
  MessageBox MB_OK|MB_ICONSTOP "Could not remove the previous ${APP_NAME} installation. Uninstall it from Windows Settings, then run this installer again." /SD IDOK
  SetErrorLevel 1
  Abort
done:
FunctionEnd

!macro RemoveShortcuts
  Delete "$DESKTOP\${APP_NAME}.lnk"
  Delete "$DESKTOP\${OLD_GPUI_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk"
  Delete "$SMPROGRAMS\${OLD_GPUI_NAME}\${OLD_GPUI_NAME}.lnk"
  Delete "$SMPROGRAMS\${OLD_GPUI_NAME}\Uninstall ${OLD_GPUI_NAME}.lnk"
  RMDir "$SMPROGRAMS\${OLD_GPUI_NAME}"
  RMDir "$SMPROGRAMS\${APP_NAME}"
!macroend

!macro RefreshShortcuts
  System::Call 'shell32::SHChangeNotify(i 0x1000, i 0x1005, w "$SMPROGRAMS", p 0)'
  System::Call 'shell32::SHChangeNotify(i 0x08000000, i 0, p 0, p 0)'
!macroend

Section "Install"
  Call CheckDestination
  ClearErrors
  SetOutPath "$INSTDIR"
  IfErrors installFilesFailed

  File "${STAGE_DIR}\Emc2.exe"
  IfErrors installFilesFailed
  File "${STAGE_DIR}\emc2-gpui-prototype.exe"
  IfErrors installFilesFailed
  File "${STAGE_DIR}\emc2-mail-service.exe"
  IfErrors installFilesFailed
  File "${STAGE_DIR}\icon.ico"
  IfErrors installFilesFailed

  WriteUninstaller "$INSTDIR\Uninstall.exe"
  IfErrors installFilesFailed
  Goto installFilesReady
installFilesFailed:
  MessageBox MB_OK|MB_ICONSTOP "Could not write the ${APP_NAME} installation files. The previous app has not been removed." /SD IDOK
  SetErrorLevel 1
  Abort
installFilesReady:
  Call RemoveElectron
  SetOutPath "$INSTDIR"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${APP_NAME}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Screen"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\Uninstall.exe"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1

  !insertmacro RemoveShortcuts
  CreateDirectory "$SMPROGRAMS\${APP_NAME}"
  CreateShortcut "$SMPROGRAMS\${APP_NAME}\Uninstall ${APP_NAME}.lnk" "$INSTDIR\Uninstall.exe" "" "$INSTDIR\icon.ico" 0
  ClearErrors
  CreateShortcut "$SMPROGRAMS\${APP_NAME}.lnk" "$INSTDIR\Emc2.exe" "" "$INSTDIR\icon.ico" 0
  IfErrors startShortcutFailed
  ExecWait '"$INSTDIR\Emc2.exe" --set-shortcut-app-id "$SMPROGRAMS\${APP_NAME}.lnk"' $0
  IfErrors startShortcutFailed
  StrCmp $0 0 desktopShortcut
startShortcutFailed:
  DetailPrint "Could not register the ${APP_NAME} Start Menu shortcut."
  MessageBox MB_OK|MB_ICONEXCLAMATION "${APP_NAME} is installed, but its Start Menu shortcut could not be registered. You can open Emc2.exe in $INSTDIR." /SD IDOK
desktopShortcut:
  ClearErrors
  CreateShortcut "$DESKTOP\${APP_NAME}.lnk" "$INSTDIR\Emc2.exe" "" "$INSTDIR\icon.ico" 0
  IfErrors desktopShortcutFailed
  ExecWait '"$INSTDIR\Emc2.exe" --set-shortcut-app-id "$DESKTOP\${APP_NAME}.lnk"' $0
  IfErrors desktopShortcutFailed
  StrCmp $0 0 shortcutsReady
desktopShortcutFailed:
  DetailPrint "Could not register the optional ${APP_NAME} Desktop shortcut."
shortcutsReady:
  ClearErrors
  !insertmacro RefreshShortcuts
SectionEnd

Section "Uninstall"
  !insertmacro RemoveShortcuts
  !insertmacro RefreshShortcuts

  Delete "$INSTDIR\Emc2.exe"
  Delete "$INSTDIR\emc2-gpui-prototype.exe"
  Delete "$INSTDIR\emc2-mail-service.exe"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\Uninstall.exe"
  RMDir "$INSTDIR"

  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
