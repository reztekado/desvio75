; Installer for one user. It needs no administrator, and the program can write its settings and its
; updates into its own directory. From the directory of the repository:
;   makensis -DVERSION=1.2.3 -DPROGRAM=target\release\desvio75.exe packaging\windows\desvio75.nsi

Unicode true
; makensis operates in the directory of this file.
!cd "../.."
!include MUI2.nsh
!include x64.nsh

!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Desvio75"
!define MENU "$SMPROGRAMS\Desvio75"

Name "Desvio75"
OutFile "desvio75-windows-setup.exe"
RequestExecutionLevel user
SetCompressor /SOLID lzma
InstallDir "$LOCALAPPDATA\Programs\Desvio75"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"

VIProductVersion "${VERSION}.0"
VIAddVersionKey ProductName "Desvio75"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey FileDescription "Installer of Desvio75, the FM modulation monitor"
VIAddVersionKey LegalCopyright "GPL-3.0-or-later"

!define MUI_ICON "packaging\windows\desvio75.ico"
!define MUI_UNICON "packaging\windows\desvio75.ico"
!define MUI_FINISHPAGE_RUN "$INSTDIR\desvio75.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Start Desvio75. Then open http://127.0.0.1:8073/ in your browser"
!define MUI_FINISHPAGE_LINK "Dongle: install the WinUSB driver with Zadig"
!define MUI_FINISHPAGE_LINK_LOCATION "https://zadig.akeo.ie"
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  ${IfNot} ${RunningX64}
    MessageBox MB_ICONSTOP "Desvio75 needs a Windows version with 64 bits." /SD IDOK
    Abort
  ${EndIf}
FunctionEnd

; Windows does not permit to open a program file for writing while the program operates.
!macro STOP_IF_ACTIVE
  ${If} ${FileExists} "$INSTDIR\desvio75.exe"
    ClearErrors
    FileOpen $0 "$INSTDIR\desvio75.exe" a
    ${If} ${Errors}
      MessageBox MB_ICONSTOP "Desvio75 operates now. Press Q in its window to stop it, and start this program again." /SD IDOK
      SetErrorLevel 2
      Quit
    ${EndIf}
    FileClose $0
  ${EndIf}
!macroend

Section
  !insertmacro STOP_IF_ACTIVE
  SetOutPath "$INSTDIR"
  File "${PROGRAM}"
  File "packaging\windows\desvio75.ico"
  File LICENSE
  File README.md
  File /r docs
  WriteUninstaller "$INSTDIR\uninstall.exe"

  CreateDirectory "${MENU}"
  CreateShortcut "${MENU}\Desvio75.lnk" "$INSTDIR\desvio75.exe" "" "$INSTDIR\desvio75.ico"
  CreateShortcut "${MENU}\Desvio75 remote access.lnk" "$SYSDIR\cmd.exe" '/k desvio75.exe remote' "$INSTDIR\desvio75.ico"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "Desvio75"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" "$INSTDIR\desvio75.ico"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "Desvio75"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

; The settings, reports, logs and recordings of the user stay.
Section Uninstall
  !insertmacro STOP_IF_ACTIVE
  Delete "$INSTDIR\desvio75.exe"
  Delete "$INSTDIR\desvio75-old*.exe"
  Delete "$INSTDIR\desvio75-new.exe"
  Delete "$INSTDIR\desvio75.ico"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\docs\*.md"
  RMDir "$INSTDIR\docs"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  Delete "${MENU}\*.lnk"
  RMDir "${MENU}"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
