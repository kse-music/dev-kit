Unicode true
RequestExecutionLevel user
Name "DevKit"
OutFile "${OUTPUT_FILE}"
InstallDir "$LOCALAPPDATA\Programs\DevKit"
SetCompressor /SOLID lzma
VIProductVersion "${FILE_VERSION}"

!include "MUI2.nsh"
!define MUI_ICON "${APP_ICON}"
!define MUI_UNICON "${APP_ICON}"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\DevKit"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "SimpChinese"

VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductName" "DevKit"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileDescription" "DevKit Setup"
VIAddVersionKey /LANG=${LANG_ENGLISH} "FileVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "ProductVersion" "${APP_VERSION}"
VIAddVersionKey /LANG=${LANG_ENGLISH} "LegalCopyright" "DevKit"

LangString ReplaceFailed ${LANG_ENGLISH} "Could not replace DevKit. Close any running DevKit window and try again."
LangString ReplaceFailed ${LANG_SIMPCHINESE} "无法替换 DevKit。请关闭正在运行的 DevKit 窗口后重试。"
LangString RemoveFailed ${LANG_ENGLISH} "Could not remove DevKit. Close any running DevKit window and try again."
LangString RemoveFailed ${LANG_SIMPCHINESE} "无法移除 DevKit。请关闭正在运行的 DevKit 窗口后重试。"

Section "DevKit"
  SetShellVarContext current
  SetOutPath "$INSTDIR"
  ; Stage on the destination volume so a failed replacement leaves the existing EXE intact.
  ClearErrors
  GetTempFileName $0 "$INSTDIR"
  IfErrors replace_failed
  File /oname=$0 "${APP_BINARY}"
  IfErrors replace_failed
  System::Call 'kernel32::MoveFileExW(w r0, w "$INSTDIR\devkit.exe", i 0x9) i.r1'
  StrCmp $1 0 replace_failed

  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortCut "$SMPROGRAMS\DevKit.lnk" "$INSTDIR\devkit.exe"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "DevKit"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${APP_VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\devkit.exe,0"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '$\"$INSTDIR\uninstall.exe$\"'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
  Goto finished

replace_failed:
  StrCmp $0 "" +2
  Delete "$0"
  MessageBox MB_OK|MB_ICONSTOP "$(ReplaceFailed)" /SD IDOK
  SetErrorLevel 1
  Abort
finished:
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  ClearErrors
  Delete "$INSTDIR\devkit.exe"
  IfErrors remove_failed
  ReadRegStr $0 HKCU "${UNINSTALL_KEY}" "InstallLocation"
  StrCmp $0 $INSTDIR 0 remove_files
  Delete "$SMPROGRAMS\DevKit.lnk"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
remove_files:
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Goto finished

remove_failed:
  MessageBox MB_OK|MB_ICONSTOP "$(RemoveFailed)" /SD IDOK
  SetErrorLevel 1
  Abort
finished:
SectionEnd
