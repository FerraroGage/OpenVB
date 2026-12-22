; Builds the OpenVB installer:
;   makensis -DVERSION=1.2.3 -DEXE=..\target\release\openvb.exe installer/openvb.nsi
Unicode true
!include MUI2.nsh
!include LogicLib.nsh
!include FileFunc.nsh

!define RUN "Software\Microsoft\Windows\CurrentVersion\Run"
!define ENTRY "Software\Microsoft\Windows\CurrentVersion\Uninstall\OpenVB"

Name "OpenVB"
OutFile "OpenVB-${VERSION}-setup.exe"
; Only for this user, so Windows never asks for an admin password.
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\OpenVB"
InstallDirRegKey HKCU "${ENTRY}" "InstallLocation"
SetCompressor /SOLID lzma
ShowInstDetails nevershow
ShowUninstDetails nevershow
BrandingText "OpenVB ${VERSION}"

!define MUI_ICON "..\assets\icon.ico"
!define MUI_UNICON "..\assets\icon.ico"
!define MUI_ABORTWARNING
!define MUI_COMPONENTSPAGE_NODESC
!define MUI_FINISHPAGE_TITLE "OpenVB is installed"
!define MUI_FINISHPAGE_TEXT "Find it in the Start menu.$\r$\n$\r$\nOpenVB can take over your PC's sound and mic with one click if you have Steam. Without Steam, install the free VB-CABLE and restart first."
!define MUI_FINISHPAGE_RUN "$INSTDIR\openvb.exe"
!define MUI_FINISHPAGE_LINK "Get VB-CABLE"
!define MUI_FINISHPAGE_LINK_LOCATION "https://vb-audio.com/Cable/"

!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

VIProductVersion "0.0.0.0"
VIAddVersionKey ProductName "OpenVB"
VIAddVersionKey FileDescription "OpenVB installer"
VIAddVersionKey FileVersion "${VERSION}"
VIAddVersionKey ProductVersion "${VERSION}"
VIAddVersionKey LegalCopyright "MIT License"

Section "OpenVB" Main
  SectionIn RO
  ; Close a running copy the polite way, so it hands the speakers and mic back to Windows.
  InitPluginsDir
  File "/oname=$PLUGINSDIR\openvb.exe" "${EXE}"
  nsExec::Exec '"$PLUGINSDIR\openvb.exe" --quit'
  Pop $0

  SetOutPath "$INSTDIR"
  File "/oname=openvb.exe" "${EXE}"
  File "..\LICENSE"
  File "..\README.md"
  File "..\assets\FONT-LICENSE.txt"
  File "/oname=NOISE-MODELS.txt" "..\assets\noise\README.txt"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\OpenVB.lnk" "$INSTDIR\openvb.exe"

  WriteRegStr HKCU "${ENTRY}" "DisplayName" "OpenVB"
  WriteRegStr HKCU "${ENTRY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${ENTRY}" "DisplayIcon" "$INSTDIR\openvb.exe"
  WriteRegStr HKCU "${ENTRY}" "Publisher" "FerraroGage"
  WriteRegStr HKCU "${ENTRY}" "URLInfoAbout" "https://github.com/FerraroGage/OpenVB"
  WriteRegStr HKCU "${ENTRY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${ENTRY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${ENTRY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${ENTRY}" "NoModify" 1
  WriteRegDWORD HKCU "${ENTRY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $1 $2
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${ENTRY}" "EstimatedSize" "$0"

  ; If it already starts with Windows from another folder, start this copy instead.
  ReadRegStr $0 HKCU "${RUN}" "OpenVB"
  ${If} $0 != ""
    WriteRegStr HKCU "${RUN}" "OpenVB" '"$INSTDIR\openvb.exe" --hidden'
  ${EndIf}
SectionEnd

Section "Desktop shortcut" Desktop
  CreateShortcut "$DESKTOP\OpenVB.lnk" "$INSTDIR\openvb.exe"
SectionEnd

Section "Uninstall"
  nsExec::Exec '"$INSTDIR\openvb.exe" --quit'
  Pop $0
  Delete "$INSTDIR\openvb.exe"
  Delete "$INSTDIR\LICENSE"
  Delete "$INSTDIR\README.md"
  Delete "$INSTDIR\FONT-LICENSE.txt"
  Delete "$INSTDIR\NOISE-MODELS.txt"
  Delete "$INSTDIR\uninstall.exe"
  ; Only goes if empty, in case someone chose a folder with other things in it.
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\OpenVB.lnk"
  Delete "$DESKTOP\OpenVB.lnk"
  DeleteRegKey HKCU "${ENTRY}"
  DeleteRegValue HKCU "${RUN}" "OpenVB"

  IfSilent done
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "Delete your OpenVB settings and presets too? Recordings are always kept." IDNO done
  Delete "$APPDATA\OpenVB\settings.json"
  Delete "$APPDATA\OpenVB\settings.tmp"
  Delete "$APPDATA\OpenVB\presets\*.json"
  RMDir "$APPDATA\OpenVB\presets"
  RMDir "$APPDATA\OpenVB"
  done:
SectionEnd
