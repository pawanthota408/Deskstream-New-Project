!include "MUI2.nsh"

Name "DeskStream Native"
OutFile "DeskStream-Native-1.2.6-Setup.exe"
!define MUI_ICON "assets\icon.ico"
!define MUI_UNICON "assets\icon.ico"
InstallDir "$LOCALAPPDATA\Programs\DeskStream Native"
RequestExecutionLevel user

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_RUN "$INSTDIR\deskstream-native.exe"
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"

Function .onInit
  IfFileExists "$INSTDIR\deskstream-native.exe" 0 not_installed
    MessageBox MB_YESNOCANCEL|MB_ICONQUESTION "DeskStream Native is already installed.$\r$\n$\r$\nClick YES to UPDATE (keeps your Login & License Key).$\r$\nClick NO to UNINSTALL the previous version first.$\r$\nClick CANCEL to exit." IDYES done_init IDNO do_uninstall
    Abort
  do_uninstall:
    ExecWait '"$INSTDIR\Uninstall.exe" _?=$INSTDIR'
  done_init:
  not_installed:
FunctionEnd

Section "Install"
  SetOutPath "$INSTDIR"
  File "target\release\deskstream-native.exe"
  File "assets\icon.ico"
  CreateDirectory "$SMPROGRAMS\DeskStream Native"
  CreateShortCut "$SMPROGRAMS\DeskStream Native\DeskStream Native.lnk" "$INSTDIR\deskstream-native.exe" "" "$INSTDIR\icon.ico" 0
  CreateShortCut "$DESKTOP\DeskStream Native.lnk" "$INSTDIR\deskstream-native.exe" "" "$INSTDIR\icon.ico" 0
  WriteUninstaller "$INSTDIR\Uninstall.exe"

  ; Register in Windows Settings -> Installed Apps so users can uninstall cleanly
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\DeskStream Native" "DisplayName" "DeskStream Native"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\DeskStream Native" "UninstallString" "$\"$INSTDIR\Uninstall.exe$\""
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\DeskStream Native" "DisplayIcon" "$INSTDIR\icon.ico"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\DeskStream Native" "DisplayVersion" "1.1.3"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\DeskStream Native" "Publisher" "DeskStream"
  WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\DeskStream Native" "InstallLocation" "$INSTDIR"
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\DeskStream Native" "NoModify" 1
  WriteRegDWORD HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\DeskStream Native" "NoRepair" 1
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\deskstream-native.exe"
  Delete "$INSTDIR\icon.ico"
  Delete "$INSTDIR\Uninstall.exe"
  Delete "$DESKTOP\DeskStream Native.lnk"
  Delete "$SMPROGRAMS\DeskStream Native\DeskStream Native.lnk"
  RMDir "$SMPROGRAMS\DeskStream Native"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\DeskStream Native"
SectionEnd
