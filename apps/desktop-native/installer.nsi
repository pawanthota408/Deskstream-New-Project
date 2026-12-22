!include "MUI2.nsh"

Name "DeskStream Native"
OutFile "DeskStream-Native-0.8.9-Setup.exe"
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

Section "Install"
  SetOutPath "$INSTDIR"
  File "target\release\deskstream-native.exe"
  CreateDirectory "$SMPROGRAMS\DeskStream Native"
  CreateShortCut "$SMPROGRAMS\DeskStream Native\DeskStream Native.lnk" "$INSTDIR\deskstream-native.exe"
  CreateShortCut "$DESKTOP\DeskStream Native.lnk" "$INSTDIR\deskstream-native.exe"
  WriteUninstaller "$INSTDIR\Uninstall.exe"
SectionEnd

Section "Uninstall"
  Delete "$INSTDIR\deskstream-native.exe"
  Delete "$INSTDIR\Uninstall.exe"
  Delete "$DESKTOP\DeskStream Native.lnk"
  Delete "$SMPROGRAMS\DeskStream Native\DeskStream Native.lnk"
  RMDir "$SMPROGRAMS\DeskStream Native"
  RMDir "$INSTDIR"
SectionEnd
