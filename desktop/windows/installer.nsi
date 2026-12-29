Unicode true
RequestExecutionLevel user
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "LogicLib.nsh"

!define APP "Clash Verge GPUI"
!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\ClashVergeGPUI"
!define MUI_ICON "..\..\src-tauri\icons\icon.ico"
!define MUI_UNICON "..\..\src-tauri\icons\icon.ico"

Name "${APP}"
OutFile "${OUTPUT}"
InstallDir "$LOCALAPPDATA\Programs\${APP}"
ShowInstDetails show
ShowUninstDetails show
VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${APP}"
VIAddVersionKey "FileDescription" "${APP} Setup"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "LegalCopyright" "Clash Verge Rev contributors"

!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\clash-verge-gpui.exe"
!define MUI_FINISHPAGE_RUN_NOTCHECKED
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "SimpChinese"

!macro CheckClosed FILE
  ${If} ${FileExists} "$INSTDIR\${FILE}"
    ClearErrors
    FileOpen $0 "$INSTDIR\${FILE}" a
    ${If} ${Errors}
      MessageBox MB_OK|MB_ICONEXCLAMATION "请先从系统托盘退出 ${APP}，然后重试。" /SD IDOK
      Abort
    ${EndIf}
    FileClose $0
  ${EndIf}
!macroend

Section "Application"
  SetShellVarContext current
  !insertmacro CheckClosed "clash-verge-gpui.exe"
  !insertmacro CheckClosed "verge-gpui-core.exe"
  !insertmacro CheckClosed "verge-gpui-service.exe"
  SetOutPath "$INSTDIR"
  File "${BUNDLE}\clash-verge-gpui.exe"
  File "${BUNDLE}\verge-gpui-core.exe"
  File "${BUNDLE}\verge-gpui-service.exe"
  File "${BUNDLE}\Country.mmdb"
  File "${BUNDLE}\ASN.mmdb"
  File "${BUNDLE}\geoip.dat"
  File "${BUNDLE}\geosite.dat"
  File "${BUNDLE}\GEODATA.txt"
  File "${BUNDLE}\LICENSE.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${APP}.lnk" "$INSTDIR\clash-verge-gpui.exe"
  WriteRegStr HKCU "${KEY}" "DisplayName" "${APP}"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\clash-verge-gpui.exe"
  WriteRegStr HKCU "${KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  SetShellVarContext current
  !insertmacro CheckClosed "clash-verge-gpui.exe"
  !insertmacro CheckClosed "verge-gpui-core.exe"
  !insertmacro CheckClosed "verge-gpui-service.exe"
  ${If} ${FileExists} "$INSTDIR\verge-gpui-service.exe"
    ExecWait '"$INSTDIR\verge-gpui-service.exe" --query-owned' $0
    ${If} $0 == 0
      MessageBox MB_YESNOCANCEL|MB_ICONQUESTION "一并卸载当前用户的 Clash Verge GPUI Service？此操作需要管理员权限。" /SD IDNO IDNO keep_service IDCANCEL cancel_uninstall
      ExecWait '"$INSTDIR\verge-gpui-service.exe" --uninstall-owned' $0
      ${If} $0 != 0
        MessageBox MB_OK|MB_ICONEXCLAMATION "独立服务未能卸载。可在网络设置中重试。" /SD IDOK
        Goto cancel_uninstall
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Goto keep_service
  cancel_uninstall:
  Abort
  keep_service:
  Delete "$SMPROGRAMS\${APP}.lnk"
  Delete "$INSTDIR\clash-verge-gpui.exe"
  Delete "$INSTDIR\verge-gpui-core.exe"
  Delete "$INSTDIR\verge-gpui-service.exe"
  Delete "$INSTDIR\Country.mmdb"
  Delete "$INSTDIR\ASN.mmdb"
  Delete "$INSTDIR\geoip.dat"
  Delete "$INSTDIR\geosite.dat"
  Delete "$INSTDIR\GEODATA.txt"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${KEY}"
SectionEnd
