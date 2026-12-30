; Instalador do Windows. Gerar com: makensis -DVERSAO=0.0.1 -DEXE=<inmic.exe> instalador/inmic.nsi
Unicode true
ManifestDPIAware true
SetCompressor /SOLID lzma
!include "MUI2.nsh"
!include "FileFunc.nsh"
!include "Sections.nsh"

!define NOME "inMic for BM800"
!define CHAVE "Software\Microsoft\Windows\CurrentVersion\Uninstall\inMic"

Name "${NOME}"
OutFile "..\dist\inMic-for-BM800-${VERSAO}-instalador-windows.exe"
; Instala só para a pessoa atual, sem pedir senha de administrador.
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\inMic"
InstallDirRegKey HKCU "${CHAVE}" "InstallLocation"
BrandingText "© 2026 InCube"

VIProductVersion "${VERSAO}.0"
VIAddVersionKey /LANG=1046 "ProductName" "${NOME}"
VIAddVersionKey /LANG=1046 "CompanyName" "InCube"
VIAddVersionKey /LANG=1046 "LegalCopyright" "© 2026 InCube"
VIAddVersionKey /LANG=1046 "FileDescription" "Instalador do ${NOME}"
VIAddVersionKey /LANG=1046 "FileVersion" "${VERSAO}"

!define MUI_ICON "..\assets\inmic.ico"
!define MUI_UNICON "..\assets\inmic.ico"
!define MUI_WELCOMEFINISHPAGE_BITMAP "lateral.bmp"
!define MUI_UNWELCOMEFINISHPAGE_BITMAP "lateral.bmp"
!define MUI_ABORTWARNING
!define MUI_FINISHPAGE_RUN "$INSTDIR\inmic.exe"
!define MUI_FINISHPAGE_RUN_TEXT "Abrir o ${NOME}"

!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_LICENSE "..\LICENSE"
!insertmacro MUI_PAGE_COMPONENTS
!insertmacro MUI_PAGE_DIRECTORY
!insertmacro MUI_PAGE_INSTFILES
!insertmacro MUI_PAGE_FINISH
!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES
!insertmacro MUI_LANGUAGE "PortugueseBR"

; /ATUALIZAR: chamado pelo próprio inMic, que fecha logo depois.
Var Atualizar

Section "${NOME}" Programa
  SectionIn RO
  SetOutPath "$INSTDIR"
  ; Espera até 20 s o programa aberto fechar.
  StrCpy $1 0
  espera:
    IfFileExists "$INSTDIR\inmic.exe" 0 livre
    ClearErrors
    Delete "$INSTDIR\inmic.exe"
    IfErrors 0 livre
    IntOp $1 $1 + 1
    IntCmp $1 40 ocupado
    Sleep 500
    Goto espera
  ocupado:
    MessageBox MB_ICONEXCLAMATION|MB_OK "Feche o ${NOME} e tente de novo." /SD IDOK
    SetErrorLevel 2
    Abort
  livre:
  File "/oname=inmic.exe" "${EXE}"
  File "/oname=LICENCA.txt" "..\LICENSE"
  File "..\dist\LICENCAS-DE-TERCEIROS.txt"
  WriteUninstaller "$INSTDIR\desinstalar.exe"
  CreateShortcut "$SMPROGRAMS\${NOME}.lnk" "$INSTDIR\inmic.exe"
  WriteRegStr HKCU "${CHAVE}" "DisplayName" "${NOME}"
  WriteRegStr HKCU "${CHAVE}" "DisplayVersion" "${VERSAO}"
  WriteRegStr HKCU "${CHAVE}" "Publisher" "InCube"
  WriteRegStr HKCU "${CHAVE}" "DisplayIcon" "$INSTDIR\inmic.exe"
  WriteRegStr HKCU "${CHAVE}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${CHAVE}" "UninstallString" '"$INSTDIR\desinstalar.exe"'
  WriteRegDWORD HKCU "${CHAVE}" "NoModify" 1
  WriteRegDWORD HKCU "${CHAVE}" "NoRepair" 1
SectionEnd

Section "Atalho na área de trabalho" Atalho
  CreateShortcut "$DESKTOP\${NOME}.lnk" "$INSTDIR\inmic.exe"
SectionEnd

Function .onInit
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/ATUALIZAR" $1
  IfErrors fim
  StrCpy $Atualizar 1
  ; Não recria um atalho que a pessoa apagou.
  IfFileExists "$DESKTOP\${NOME}.lnk" fim
  !insertmacro UnselectSection ${Atalho}
  fim:
FunctionEnd

Function .onInstSuccess
  StrCmp $Atualizar 1 0 +2
  Exec '"$INSTDIR\inmic.exe"'
FunctionEnd

; As gravações da pessoa ficam em Música e nunca são apagadas.
Section "Uninstall"
  Delete "$INSTDIR\inmic.exe"
  Delete "$INSTDIR\LICENCA.txt"
  Delete "$INSTDIR\LICENCAS-DE-TERCEIROS.txt"
  Delete "$INSTDIR\desinstalar.exe"
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NOME}.lnk"
  Delete "$DESKTOP\${NOME}.lnk"
  Delete "$APPDATA\InCube\inMic\config\abertura-vista"
  Delete "$APPDATA\InCube\inMic\config\ajustes"
  RMDir "$APPDATA\InCube\inMic\config"
  RMDir "$APPDATA\InCube\inMic"
  RMDir "$APPDATA\InCube"
  DeleteRegKey HKCU "${CHAVE}"
SectionEnd
