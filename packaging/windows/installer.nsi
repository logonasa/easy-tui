; Установщик для текущего пользователя, права администратора не нужны.
; Собирается из build-packages.sh: VERSION, STAGE (что ставить), OUT, ICON.
Unicode true
SetCompressor /SOLID lzma
!include MUI2.nsh
!include x64.nsh
!include WinVer.nsh

!define KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\easy-tui"
; этот каталог в Windows 10 и 11 уже есть в PATH пользователя, сам PATH не трогаем
!define SHIM "$LOCALAPPDATA\Microsoft\WindowsApps\easy-tui.cmd"

Name "easy-tui ${VERSION}"
OutFile "${OUT}"
InstallDir "$LOCALAPPDATA\Programs\easy-tui"
RequestExecutionLevel user
ManifestDPIAware true

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_TEXT "$(RunText)"
!define MUI_FINISHPAGE_RUN_FUNCTION Launch
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "Russian"
!insertmacro MUI_LANGUAGE "English"
LangString RunText ${LANG_RUSSIAN} "Запустить easy-tui"
LangString RunText ${LANG_ENGLISH} "Run easy-tui"
LangString NeedWin ${LANG_RUSSIAN} "Нужна 64-разрядная Windows 10 или новее."
LangString NeedWin ${LANG_ENGLISH} "64-bit Windows 10 or later is required."

Function .onInit
  ${IfNot} ${RunningX64}
  ${OrIfNot} ${AtLeastWin10}
    MessageBox MB_ICONSTOP "$(NeedWin)" /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

Function Launch
  SetOutPath "$PROFILE"
  Exec '"$INSTDIR\easy-tui.exe"'
FunctionEnd

Section
  SetOutPath "$INSTDIR"
  ; при обновлении не оставляем библиотеки прошлой версии
  RMDir /r "$INSTDIR\tools"
  File /r "${STAGE}/*"
  File "/oname=easy-tui.ico" "${ICON}"
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "$LOCALAPPDATA\Microsoft\WindowsApps"
  FileOpen $0 "${SHIM}" w
  FileWrite $0 '@"%LOCALAPPDATA%\Programs\easy-tui\easy-tui.exe" %*$\r$\n'
  FileClose $0

  SetOutPath "$PROFILE"
  CreateShortcut "$SMPROGRAMS\easy-tui.lnk" "$INSTDIR\easy-tui.exe" "" "$INSTDIR\easy-tui.ico"

  WriteRegStr HKCU "${KEY}" "DisplayName" "easy-tui"
  WriteRegStr HKCU "${KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${KEY}" "DisplayIcon" "$INSTDIR\easy-tui.ico"
  WriteRegStr HKCU "${KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${KEY}" "NoRepair" 1
SectionEnd

Section Uninstall
  Delete "${SHIM}"
  Delete "$SMPROGRAMS\easy-tui.lnk"
  RMDir /r "$INSTDIR\tools"
  RMDir /r "$INSTDIR\font"
  Delete "$INSTDIR\easy-tui.exe"
  Delete "$INSTDIR\easy-tui.ico"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\THIRD-PARTY.md"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "$LOCALAPPDATA\easy-tui\terminal.txt"
  RMDir "$LOCALAPPDATA\easy-tui"
  DeleteRegKey HKCU "${KEY}"
SectionEnd
