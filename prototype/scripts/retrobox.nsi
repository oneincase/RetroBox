; RetroBox NSIS Installer Script (Windows x86_64)
; User saves/library live under %LOCALAPPDATA%\RetroBox and are never deleted on upgrade.

!ifndef VERSION
  !define VERSION "0.3.0"
!endif

!include "MUI2.nsh"

Name "RetroBox ${VERSION}"
OutFile "${OUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\RetroBox"
RequestExecutionLevel user
Unicode true
SetCompressor /SOLID lzma

!define MUI_ABORTWARNING
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

Function .onInit
  ReadEnvStr $0 "RB_DST"
  StrCmp $0 "" +2
  StrCpy $INSTDIR $0
FunctionEnd

Section "RetroBox" SecMain
  InitPluginsDir
  SetOutPath "$PLUGINSDIR\payload"
  ClearErrors
  File /r "${STAGE_DIR}\*.*"
  WriteUninstaller "$PLUGINSDIR\payload\uninstall.exe"
  IfErrors failed
  ExecWait '"$PLUGINSDIR\payload\install-helper.exe" installer "$INSTDIR" "${VERSION}"' $0
  IfErrors failed
  StrCmp $0 0 installed
failed:
  SetErrorLevel 1
  MessageBox MB_OK|MB_ICONSTOP "Installation failed. Check .retrobox-rollback-* beside the installation folder before retrying." /SD IDOK
  Abort
installed:
  SetOutPath "$INSTDIR"
  CreateDirectory "$SMPROGRAMS\RetroBox"
  CreateShortCut "$SMPROGRAMS\RetroBox\RetroBox.lnk" "$INSTDIR\RetroBox.exe"
  CreateShortCut "$SMPROGRAMS\RetroBox\Uninstall.lnk" "$INSTDIR\uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "$SMPROGRAMS\RetroBox\RetroBox.lnk"
  Delete "$SMPROGRAMS\RetroBox\Uninstall.lnk"
  RMDir "$SMPROGRAMS\RetroBox"
  Delete "$INSTDIR\RetroBox.exe"
  Delete "$INSTDIR\THIRD_PARTY.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\uninstall.exe"
  RMDir /r "$INSTDIR\cores"
  RMDir /r "$INSTDIR\bios"
  RMDir /r "$INSTDIR\jre"
  RMDir /r "$INSTDIR\licenses"
  RMDir "$INSTDIR"
SectionEnd
