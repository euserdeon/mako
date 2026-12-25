; Sonari's installer, for one person and without administrator rights.
; `scripts/package-sonari.ps1` builds it: it gives VERSION, STAGE (what is installed), ICON, SIDE (the
; picture beside the first and last page) and OUT.
;
; Sonari updates itself afterwards by putting a new program in this one's place, so this installs
; nothing that would have to change with it, and running it again updates or repairs.

Unicode true
SetCompressor /SOLID lzma
ManifestDPIAware true
ManifestSupportedOS Win10
RequestExecutionLevel user

!include "MUI2.nsh"
!include "LogicLib.nsh"
!include "WinVer.nsh"
!include "x64.nsh"
!include "FileFunc.nsh"

!ifndef VERSION | STAGE | ICON | SIDE | OUT
  !error "Build it with scripts\package-sonari.ps1"
!endif
; Another name makes one to try, apart from the real one: a folder, a shortcut and an entry of its own.
!ifndef NAME
  !define NAME "Sonari"
!endif
!define PROGRAM "mako-sonari.exe"
!define ENTRY "Software\Microsoft\Windows\CurrentVersion\Uninstall\Mako${NAME}"
!define SITE "https://github.com/trymakos/sonari"

Name "${NAME}"
OutFile "${OUT}"
BrandingText " "
InstallDir "$LOCALAPPDATA\Programs\${NAME}"
InstallDirRegKey HKCU "${ENTRY}" "InstallLocation"
ShowInstDetails nevershow
ShowUninstDetails nevershow

VIProductVersion "${VERSION}.0"
VIAddVersionKey /LANG=0 "ProductName" "${NAME}"
VIAddVersionKey /LANG=0 "FileDescription" "${NAME}"
VIAddVersionKey /LANG=0 "CompanyName" "Mako"
VIAddVersionKey /LANG=0 "LegalCopyright" "GPL-3.0-only"
VIAddVersionKey /LANG=0 "FileVersion" "${VERSION}"
VIAddVersionKey /LANG=0 "ProductVersion" "${VERSION}"

!define MUI_ICON "${ICON}"
!define MUI_UNICON "${ICON}"
!define MUI_WELCOMEFINISHPAGE_BITMAP "${SIDE}"
!define MUI_WELCOMEFINISHPAGE_BITMAP_STRETCH AspectFitHeight
!define MUI_ABORTWARNING

!define MUI_WELCOMEPAGE_TITLE "$(WELCOME_TITLE)"
!define MUI_WELCOMEPAGE_TEXT "$(WELCOME_TEXT)"
!insertmacro MUI_PAGE_WELCOME
!insertmacro MUI_PAGE_INSTFILES
!define MUI_FINISHPAGE_TITLE "$(FINISH_TITLE)"
!define MUI_FINISHPAGE_TEXT "$(FINISH_TEXT)"
!define MUI_FINISHPAGE_RUN "$INSTDIR\${PROGRAM}"
!define MUI_FINISHPAGE_RUN_TEXT "$(FINISH_OPEN)"
; The other box of the page makes the shortcut.
!define MUI_FINISHPAGE_SHOWREADME ""
!define MUI_FINISHPAGE_SHOWREADME_NOTCHECKED
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(FINISH_DESKTOP)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION DesktopShortcut
!insertmacro MUI_PAGE_FINISH

!insertmacro MUI_UNPAGE_CONFIRM
!insertmacro MUI_UNPAGE_INSTFILES

!insertmacro MUI_LANGUAGE "English"
!insertmacro MUI_LANGUAGE "PortugueseBR"

LangString WELCOME_TITLE ${LANG_ENGLISH} "Install ${NAME}"
LangString WELCOME_TITLE ${LANG_PORTUGUESEBR} "Instalar o ${NAME}"
LangString WELCOME_TEXT ${LANG_ENGLISH} "Version ${VERSION}$\r$\n$\r$\nIt is installed for you alone, without administrator rights.$\r$\n$\r$\nYou can go on using your computer meanwhile."
LangString WELCOME_TEXT ${LANG_PORTUGUESEBR} "Versão ${VERSION}$\r$\n$\r$\nEle é instalado só para você, sem precisar de administrador.$\r$\n$\r$\nVocê pode continuar usando o computador enquanto isso."
LangString FINISH_TITLE ${LANG_ENGLISH} "${NAME} is installed"
LangString FINISH_TITLE ${LANG_PORTUGUESEBR} "O ${NAME} está instalado"
LangString FINISH_TEXT ${LANG_ENGLISH} "It is in the Start menu. New versions come by themselves: you choose when to restart, or turn that off in Settings."
LangString FINISH_TEXT ${LANG_PORTUGUESEBR} "Ele está no menu Iniciar. As versões novas chegam sozinhas: você escolhe quando reiniciar, ou desliga isso nos Ajustes."
LangString FINISH_OPEN ${LANG_ENGLISH} "Open ${NAME}"
LangString FINISH_OPEN ${LANG_PORTUGUESEBR} "Abrir o ${NAME}"
LangString FINISH_DESKTOP ${LANG_ENGLISH} "Put a shortcut on the desktop"
LangString FINISH_DESKTOP ${LANG_PORTUGUESEBR} "Criar um atalho na área de trabalho"
LangString NEEDS_WINDOWS ${LANG_ENGLISH} "${NAME} needs Windows 11, 64-bit. On Windows 10 it is an experiment, from version 2004 on."
LangString NEEDS_WINDOWS ${LANG_PORTUGUESEBR} "O ${NAME} precisa do Windows 11 de 64 bits. No Windows 10 ele é experimental, a partir da versão 2004."
LangString ON_TEN ${LANG_ENGLISH} "${NAME} on Windows 10 is fully experimental.$\r$\n$\r$\nThe glass may be missing or look wrong, and ${NAME} may be slow or close by itself. It is made for Windows 11.$\r$\n$\r$\nInstall it anyway?"
LangString ON_TEN ${LANG_PORTUGUESEBR} "O ${NAME} no Windows 10 é totalmente experimental.$\r$\n$\r$\nO vidro pode faltar ou aparecer errado, e o ${NAME} pode ficar lento ou fechar sozinho. Ele é feito para o Windows 11.$\r$\n$\r$\nInstalar mesmo assim?"
LangString CANNOT_WRITE ${LANG_ENGLISH} "The program could not be written to:$\r$\n$INSTDIR$\r$\n$\r$\nClose ${NAME} and try again."
LangString CANNOT_WRITE ${LANG_PORTUGUESEBR} "Não foi possível gravar o programa em:$\r$\n$INSTDIR$\r$\n$\r$\nFeche o ${NAME} e tente de novo."
LangString IS_OPEN ${LANG_ENGLISH} "${NAME} is open. Close it to go on."
LangString IS_OPEN ${LANG_PORTUGUESEBR} "O ${NAME} está aberto. Feche ele para continuar."
LangString FORGET_DATA ${LANG_ENGLISH} "Erase your ${NAME} data too?$\r$\n$\r$\nThat is your favorites, history, saved passwords, cookies and extensions. It cannot be undone."
LangString FORGET_DATA ${LANG_PORTUGUESEBR} "Apagar também os seus dados do ${NAME}?$\r$\n$\r$\nSão os favoritos, o histórico, as senhas salvas, os cookies e as extensões. Não dá para desfazer."

Function .onInit
  ${IfNot} ${AtLeastBuild} 19041
  ${OrIfNot} ${RunningX64}
    MessageBox MB_OK|MB_ICONSTOP "$(NEEDS_WINDOWS)" /SD IDOK
    SetErrorLevel 3
    Quit
  ${EndIf}
  ; Windows 10. Who installs without a window has read of it elsewhere.
  ${IfNot} ${AtLeastBuild} 22000
    MessageBox MB_YESNO|MB_ICONEXCLAMATION "$(ON_TEN)" /SD IDYES IDYES go
    SetErrorLevel 1
    Quit
    go:
  ${EndIf}
FunctionEnd

Function DesktopShortcut
  CreateShortcut "$DESKTOP\${NAME}.lnk" "$INSTDIR\${PROGRAM}"
FunctionEnd

Section
  SetOutPath "$INSTDIR"
  ; The program that is there steps aside, as when Sonari updates itself: it may be open, and then
  ; goes on until it is closed. Sonari clears it away the next time it starts.
  ${If} ${FileExists} "$INSTDIR\${PROGRAM}"
    StrCpy $1 ""
    aside:
      Delete "$INSTDIR\${PROGRAM}.old$1"
      ${If} ${FileExists} "$INSTDIR\${PROGRAM}.old$1"
      ${AndIf} $1 < 9
        IntOp $1 $1 + 1
        Goto aside
      ${EndIf}
    Rename "$INSTDIR\${PROGRAM}" "$INSTDIR\${PROGRAM}.old$1"
  ${EndIf}
  ; What an update brought and did not use is no newer than this.
  Delete "$INSTDIR\${PROGRAM}.new"
  Delete "$INSTDIR\${PROGRAM}.part"
  ${If} ${FileExists} "$INSTDIR\${PROGRAM}"
    Goto refused
  ${EndIf}
  ClearErrors
  File "${STAGE}\${PROGRAM}"
  ${If} ${Errors}
    ; The one that was there comes back.
    ${If} ${FileExists} "$INSTDIR\${PROGRAM}.old$1"
      Delete "$INSTDIR\${PROGRAM}"
      Rename "$INSTDIR\${PROGRAM}.old$1" "$INSTDIR\${PROGRAM}"
    ${EndIf}
    refused:
    MessageBox MB_OK|MB_ICONSTOP "$(CANNOT_WRITE)" /SD IDOK
    SetErrorLevel 2
    Quit
  ${EndIf}
  File "${STAGE}\*.txt"
  Delete "$INSTDIR\${PROGRAM}.old$1"
  WriteUninstaller "$INSTDIR\uninstall.exe"
  CreateShortcut "$SMPROGRAMS\${NAME}.lnk" "$INSTDIR\${PROGRAM}"

  WriteRegStr HKCU "${ENTRY}" "DisplayName" "${NAME}"
  WriteRegStr HKCU "${ENTRY}" "DisplayVersion" "${VERSION}"
  WriteRegStr HKCU "${ENTRY}" "DisplayIcon" "$INSTDIR\${PROGRAM},0"
  WriteRegStr HKCU "${ENTRY}" "Publisher" "Mako"
  WriteRegStr HKCU "${ENTRY}" "InstallLocation" "$INSTDIR"
  WriteRegStr HKCU "${ENTRY}" "UninstallString" '"$INSTDIR\uninstall.exe"'
  WriteRegStr HKCU "${ENTRY}" "QuietUninstallString" '"$INSTDIR\uninstall.exe" /S'
  WriteRegStr HKCU "${ENTRY}" "URLInfoAbout" "${SITE}"
  WriteRegStr HKCU "${ENTRY}" "HelpLink" "${SITE}/issues"
  WriteRegDWORD HKCU "${ENTRY}" "NoModify" 1
  WriteRegDWORD HKCU "${ENTRY}" "NoRepair" 1
  ${GetSize} "$INSTDIR" "/S=0K" $0 $2 $3
  IntFmt $0 "0x%08X" $0
  WriteRegDWORD HKCU "${ENTRY}" "EstimatedSize" "$0"
SectionEnd

Section "Uninstall"
  ; Open, its file cannot be written to.
  ${If} ${FileExists} "$INSTDIR\${PROGRAM}"
    again:
    ClearErrors
    FileOpen $0 "$INSTDIR\${PROGRAM}" a
    ${If} ${Errors}
      MessageBox MB_RETRYCANCEL|MB_ICONEXCLAMATION "$(IS_OPEN)" /SD IDCANCEL IDRETRY again
      SetErrorLevel 2
      Quit
    ${EndIf}
    FileClose $0
    ; It knows what it wrote in the registry to be the default browser.
    ExecWait '"$INSTDIR\${PROGRAM}" --uninstall'
  ${EndIf}

  Delete "$INSTDIR\${PROGRAM}"
  Delete "$INSTDIR\${PROGRAM}.old*"
  Delete "$INSTDIR\${PROGRAM}.new"
  Delete "$INSTDIR\${PROGRAM}.part"
  Delete "$INSTDIR\LICENSE.txt"
  Delete "$INSTDIR\LICENSE-CupertinoIcons.txt"
  Delete "$INSTDIR\LICENSE-MakoiPanema.txt"
  Delete "$INSTDIR\LICENSE-WebInspector.txt"
  Delete "$INSTDIR\LICENSES.txt"
  Delete "$INSTDIR\SOURCE.txt"
  Delete "$INSTDIR\uninstall.exe"
  ; Never what someone else put in the folder.
  RMDir "$INSTDIR"
  Delete "$SMPROGRAMS\${NAME}.lnk"
  Delete "$DESKTOP\${NAME}.lnk"
  DeleteRegKey HKCU "${ENTRY}"

  ; Mako keeps its own things in the same folder: only Sonari's go, and only when asked to.
  MessageBox MB_YESNO|MB_ICONQUESTION|MB_DEFBUTTON2 "$(FORGET_DATA)" /SD IDNO IDNO keep
    Delete "$APPDATA\MakoShell\sonari*"
    RMDir /r "$APPDATA\MakoShell\SonariExtensions"
    RMDir /r "$APPDATA\MakoShell\favicons"
    RMDir /r "$APPDATA\MakoShell\start"
    RMDir /r "$LOCALAPPDATA\MakoShell\Sonari"
    RMDir /r "$LOCALAPPDATA\MakoShell\SonariPrivate"
    RMDir /r "$LOCALAPPDATA\MakoShell\SonariGuard"
    ; Gone too when Mako has nothing in them.
    RMDir "$APPDATA\MakoShell"
    RMDir "$LOCALAPPDATA\MakoShell"
  keep:
SectionEnd
