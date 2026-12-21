; The Windows installer of the direct download (scripts/build-windows.ps1 passes the defines):
;
;   makensis /DVERSION=1.4.7 /DARCH=x64 /DSTAGE=<folder with the files> /DOUT=<setup.exe> installer.nsi
;
; Per user, no administrator rights: %LOCALAPPDATA%\Programs\Voltrus Tools, a Start menu shortcut, the
; uninstaller in "Installed apps", and the two link schemes (voltrus-voltrus-tools: for the Voltrus sign-in,
; voltrus-tools: for "Open in Voltrus Tools") pointing at the installed exe (packaging/windows/README.md).
; Silent with /S. Uninstalling keeps the user's data (%APPDATA%\Voltrus Tools) and Credential Manager items.
Unicode true
SetCompressor /SOLID lzma
RequestExecutionLevel user
ManifestDPIAware true

!include "MUI2.nsh"
!include "x64.nsh"

!define PRODUCT "Voltrus Tools"
!define PUBLISHER "PT Joyo Digitama Solusi"
!define EXE "voltrus-tools.exe"
!define UNINSTALL_KEY "Software\Microsoft\Windows\CurrentVersion\Uninstall\id.voltrus.tools"

Name "${PRODUCT}"
OutFile "${OUT}"

; Signed builds (scripts/sign-windows.ps1 on): sign the uninstaller NSIS writes into the installer. The installer
; itself is signed by build-windows.ps1 after makensis.
!ifdef SIGN_SCRIPT
  !uninstfinalize 'pwsh -NoProfile -NonInteractive -File "${SIGN_SCRIPT}" "%1"' = 0
!endif
InstallDir "$LOCALAPPDATA\Programs\${PRODUCT}"
InstallDirRegKey HKCU "${UNINSTALL_KEY}" "InstallLocation"
BrandingText "${PRODUCT} ${VERSION}"

VIProductVersion "${VERSION}.0"
VIAddVersionKey "ProductName" "${PRODUCT}"
VIAddVersionKey "ProductVersion" "${VERSION}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "FileDescription" "${PRODUCT} installer"
VIAddVersionKey "CompanyName" "${PUBLISHER}"
VIAddVersionKey "LegalCopyright" "GPL-3.0-or-later"

!define MUI_ICON "${STAGE}\voltrus-tools.ico"
!define MUI_UNICON "${STAGE}\voltrus-tools.ico"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\${EXE}"
!define MUI_FINISHPAGE_RUN_TEXT "Start ${PRODUCT}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "English"

Function .onInit
  !if "${ARCH}" == "arm64"
    ${IfNot} ${IsNativeARM64}
      MessageBox MB_ICONSTOP "This is the ARM64 build of ${PRODUCT}. Download the x64 installer for this computer." /SD IDOK
      Abort
    ${EndIf}
  !else
    ${IfNot} ${RunningX64}
      MessageBox MB_ICONSTOP "${PRODUCT} needs 64-bit Windows 10 or 11." /SD IDOK
      Abort
    ${EndIf}
  !endif
FunctionEnd

; A running copy keeps its exe locked: ask it to close (it saves on the way out), as closing its window does.
!macro CloseRunning
  nsExec::Exec 'taskkill /IM ${EXE}'
  Pop $0
  ${If} $0 == 0
    Sleep 2000
  ${EndIf}
!macroend

!macro RegisterScheme SCHEME
  WriteRegStr HKCU "Software\Classes\${SCHEME}" "" "URL:${PRODUCT}"
  WriteRegStr HKCU "Software\Classes\${SCHEME}" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\${SCHEME}\DefaultIcon" "" '"$INSTDIR\${EXE}",0'
  WriteRegStr HKCU "Software\Classes\${SCHEME}\shell\open\command" "" '"$INSTDIR\${EXE}" "%1"'
!macroend

!macro UnregisterScheme SCHEME
  ; Only when it still points here (another copy may have taken it over).
  ReadRegStr $1 HKCU "Software\Classes\${SCHEME}\shell\open\command" ""
  ${If} $1 == '"$INSTDIR\${EXE}" "%1"'
    DeleteRegKey HKCU "Software\Classes\${SCHEME}"
  ${EndIf}
!macroend

Section "Install"
  !insertmacro CloseRunning
  SetOutPath "$INSTDIR"
  File "${STAGE}\${EXE}"
  File "${STAGE}\voltrus.exe"
  File "${STAGE}\voltrus-tools.ico"
  File "${STAGE}\LICENSE.txt"
  File "${STAGE}\NOTICE.md"
  SetOutPath "$INSTDIR\licenses"
  File "${STAGE}\licenses\*.txt"
  SetOutPath "$INSTDIR"

  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${PRODUCT}.lnk" "$INSTDIR\${EXE}" "" "$INSTDIR\${EXE}" 0 SW_SHOWNORMAL "" "${PRODUCT}"

  !insertmacro RegisterScheme "voltrus-voltrus-tools"
  !insertmacro RegisterScheme "voltrus-tools"

  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayName" "${PRODUCT}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "Publisher" "${PUBLISHER}"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "DisplayIcon" '"$INSTDIR\${EXE}",0'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "URLInfoAbout" "https://voltrus.id/voltrus-tools/"
  WriteRegStr HKCU "${UNINSTALL_KEY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${UNINSTALL_KEY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoModify" 1
  WriteRegDWORD HKCU "${UNINSTALL_KEY}" "NoRepair" 1
SectionEnd

Section "Uninstall"
  !insertmacro CloseRunning
  Delete "$SMPROGRAMS\${PRODUCT}.lnk"
  !insertmacro UnregisterScheme "voltrus-voltrus-tools"
  !insertmacro UnregisterScheme "voltrus-tools"
  Delete "$INSTDIR\${EXE}"
  Delete "$INSTDIR\voltrus.exe"
  Delete "$INSTDIR\voltrus-tools.ico"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\NOTICE.md"
  RMDir /r "$INSTDIR\licenses"
  Delete "$INSTDIR\uninstall.exe"
  RMDir "$INSTDIR"
  DeleteRegKey HKCU "${UNINSTALL_KEY}"
SectionEnd
