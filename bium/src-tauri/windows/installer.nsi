; Bium: Tauri CLI 2.13.0 기본 NSIS 템플릿(crates/tauri-bundler/src/bundle/windows/nsis/installer.nsi,
; 태그 tauri-cli-v2.13.0)을 복사해 "Bium:" 주석이 붙은 곳만 고쳤다. Tauri CLI를 올리면
; 새 기본 템플릿에 같은 수정을 다시 옮긴다.
;
; 바꾼 동작 1: 설치·제거 화면의 머리 이미지와 옆 이미지를 이미지 칸의 실제 픽셀 크기에 맞춰 다시 그린다
; (아래 "Bium: 이미지" 부분). 앱 데이터 동작과는 관계없다.
;
; 바꾼 동작 2: 사용자가 직접 대화형으로 제거하면 "앱 데이터 삭제"를 미리 켠다(끌 수 있음).
; 설치 프로그램이 이전 버전 제거 프로그램을 부른 경우(업그레이드의 "설치 전에 제거")에는
; 기본값(꺼짐)을 그대로 둬서 앱 데이터가 남는다. 이 구분은 설치 프로그램이 자기 프로세스에
; 환경 변수 BIUM_INSTALLER를 설정하고, 자식 프로세스인 제거 프로그램이 그것을 읽어서 한다.
; 이후 모든 버전의 템플릿이 이 약속을 지켜야 한다.
;
; 원본 템플릿: Copyright (c) 2017 - Present Tauri Apps Contributors, MIT 라이선스
; (같은 폴더의 LICENSE-tauri-MIT. Tauri는 Apache-2.0 OR MIT 이중 라이선스이며 이 복사본은 MIT를 따른다)

Target {{installer_target}}
Unicode {{unicode}}
ManifestDPIAware true
; Add in `dpiAwareness` `PerMonitorV2` to manifest for Windows 10 1607+ (note this should not affect lower versions since they should be able to ignore this and pick up `dpiAware` `true` set by `ManifestDPIAware true`)
; Currently undocumented on NSIS's website but is in the Docs folder of source tree, see
; https://github.com/kichik/nsis/blob/5fc0b87b819a9eec006df4967d08e522ddd651c9/Docs/src/attributes.but#L286-L300
; https://github.com/tauri-apps/tauri/pull/10106
ManifestDPIAwareness PerMonitorV2

!if "{{compression}}" == "none"
  SetCompress off
!else
  ; Set the compression algorithm. We default to LZMA.
  SetCompressor /SOLID "{{compression}}"
!endif

; Keep above !include to stay ahead of any plugin command
; see https://github.com/tauri-apps/tauri/pull/15422#discussion_r3289239624
{{#if signed_plugins_path}}
!addplugindir "{{signed_plugins_path}}"
{{else}}
{{#each additional_plugins_paths}}
!addplugindir "{{this}}"
{{/each}}
{{/if}}

!include MUI2.nsh
!include FileFunc.nsh
!include x64.nsh
!include WordFunc.nsh
!include "FileAssociation.nsh"
!include "Win\COM.nsh"
!include "Win\Propkey.nsh"
!include "Win\RestartManager.nsh"
!include "StrFunc.nsh"
${StrCase}
${StrLoc}

; The tauri directory, i.e. the one holding `tauri.conf.json`. Defined here
; rather than with the other defines below because the installer hooks are
; included on the next line and a hook can only use what is already defined,
; and pointing at a file kept next to the config is what a hook needs it for:
;   !define MUI_UNICON "${TAURIDIR}\nsis\uninstall.ico"
{{#if tauri_dir}}
!define TAURIDIR "{{tauri_dir}}"
{{/if}}

{{#if installer_hooks}}
!include "{{installer_hooks}}"
{{/if}}

!define MANUFACTURER "{{manufacturer}}"
!define PRODUCTNAME "{{product_name}}"
!define VERSION "{{version}}"
!define VERSIONWITHBUILD "{{version_with_build}}"
!define HOMEPAGE "{{homepage}}"
!define INSTALLMODE "{{install_mode}}"
!define LICENSE "{{license}}"
!define INSTALLERICON "{{installer_icon}}"
!define SIDEBARIMAGE "{{sidebar_image}}"
!define HEADERIMAGE "{{header_image}}"
!define UNINSTALLERICON "{{uninstaller_icon}}"
!define UNINSTALLERHEADERIMAGE "{{uninstaller_header_image}}"
!define MAINBINARYNAME "{{main_binary_name}}"
!define MAINBINARYSRCPATH "{{main_binary_path}}"
!define BUNDLEID "{{bundle_id}}"
!define COPYRIGHT "{{copyright}}"
!define OUTFILE "{{out_file}}"
!define ARCH "{{arch}}"
!define ALLOWDOWNGRADES "{{allow_downgrades}}"
!define DISPLAYLANGUAGESELECTOR "{{display_language_selector}}"
!define INSTALLWEBVIEW2MODE "{{install_webview2_mode}}"
!define WEBVIEW2INSTALLERARGS "{{webview2_installer_args}}"
!define WEBVIEW2BOOTSTRAPPERPATH "{{webview2_bootstrapper_path}}"
!define WEBVIEW2INSTALLERPATH "{{webview2_installer_path}}"
!define MINIMUMWEBVIEW2VERSION "{{minimum_webview2_version}}"
!define WINDOWSUNINSTKEY "Software\Microsoft\Windows\CurrentVersion\Uninstall"
!define UNINSTKEY "${WINDOWSUNINSTKEY}\${PRODUCTNAME}"
!define MANUKEY "Software\${MANUFACTURER}"
!define MANUPRODUCTKEY "${MANUKEY}\${PRODUCTNAME}"
!define UNINSTALLERSIGNCOMMAND "{{uninstaller_sign_cmd}}"
!define ESTIMATEDSIZE "{{estimated_size}}"
!define STARTMENUFOLDER "{{start_menu_folder}}"

# additional plugins
;
; Keep above the includes below, they use plugin commands
!addplugindir "${ADDITIONALPLUGINSPATH}"

; Command line flags, set to 1 when the flag was passed to the installer
Var PassiveMode    ; /P
Var UpdateMode     ; /UPDATE
Var NoShortcutMode ; /NS

; Start menu folder picked in the start menu page,
; also used by the uninstaller to find the shortcut to delete
Var AppStartMenuFolder

; Uninstall registry key of a previous WiX installation,
; empty when we are not migrating away from WiX
Var WixUninstallKey

; Install directory of a previous installation, read from the registry
Var PreviousInstallDir

; Main binary name of a previous installation, read from the registry.
; We used to use the product name as main binary name,
; so this is not necessarily `${MAINBINARYNAME}.exe`
Var OldMainBinaryName

; Install directory passed with `/D=`, empty if there is none.
; Kept because `MULTIUSER_INIT` overwrites $INSTDIR when install mode is `both`
Var CmdLineInstallDir

; Version of a previous installation, empty if there is none
Var ExistingVersion

; How ${VERSION} compares to the version of a previous installation,
; 0 if equal, 1 if we are upgrading and -1 if we are downgrading
Var VersionCompareResult

; Macros and variables only, with no instructions and no dependency on installer
; state, so that they stay safe to include from anywhere in a template
!include "console.nsh"
!include "context.nsh"
!include "dpi.nsh"
!include "process.nsh"
!include "shell.nsh"

; Functions built on top of the macros above
!include "shortcuts.nsh"

Name "${PRODUCTNAME}"
BrandingText "${COPYRIGHT}"
OutFile "${OUTFILE}"

; We don't actually use this value as default install path,
; it's just for nsis to append the product name folder in the directory selector
; https://nsis.sourceforge.io/Reference/InstallDir
!define PLACEHOLDER_INSTALL_DIR "placeholder\${PRODUCTNAME}"
InstallDir "${PLACEHOLDER_INSTALL_DIR}"

VIProductVersion "${VERSIONWITHBUILD}"
VIAddVersionKey "ProductName" "${PRODUCTNAME}"
VIAddVersionKey "FileDescription" "${PRODUCTNAME}"
VIAddVersionKey "LegalCopyright" "${COPYRIGHT}"
VIAddVersionKey "FileVersion" "${VERSION}"
VIAddVersionKey "ProductVersion" "${VERSION}"

; Uninstaller signing command
!if "${UNINSTALLERSIGNCOMMAND}" != ""
  !uninstfinalize '${UNINSTALLERSIGNCOMMAND}'
!endif

; Handle install mode, `perUser`, `perMachine` or `both`
!if "${INSTALLMODE}" == "perMachine"
  RequestExecutionLevel admin
!endif

!if "${INSTALLMODE}" == "currentUser"
  RequestExecutionLevel user
!endif

!if "${INSTALLMODE}" == "both"
  !define MULTIUSER_MUI
  !define MULTIUSER_INSTALLMODE_INSTDIR "${PRODUCTNAME}"
  !define MULTIUSER_INSTALLMODE_COMMANDLINE
  !if "${ARCH}" == "x64"
    !define MULTIUSER_USE_PROGRAMFILES64
  !else if "${ARCH}" == "arm64"
    !define MULTIUSER_USE_PROGRAMFILES64
  !endif
  !define MULTIUSER_INSTALLMODE_DEFAULT_REGISTRY_KEY "${UNINSTKEY}"
  !define MULTIUSER_INSTALLMODE_DEFAULT_REGISTRY_VALUENAME "CurrentUser"
  !define MULTIUSER_INSTALLMODEPAGE_SHOWUSERNAME
  !define MULTIUSER_INSTALLMODE_FUNCTION SetMultiUserInstallLocation
  !define MULTIUSER_EXECUTIONLEVEL Highest
  !include MultiUser.nsh
!endif

; Installer icon, unless an installer hook already defined one
!if "${INSTALLERICON}" != ""
  !ifndef MUI_ICON
    !define MUI_ICON "${INSTALLERICON}"
  !endif
!endif

; Installer sidebar image
!if "${SIDEBARIMAGE}" != ""
  !define MUI_WELCOMEFINISHPAGE_BITMAP "${SIDEBARIMAGE}"
!endif

; Enable header images for installer and uninstaller pages when either image is configured.
!if "${HEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE
!else if "${UNINSTALLERHEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE
!endif

; Installer header image
!if "${HEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE_BITMAP "${HEADERIMAGE}"
!endif

; Uninstaller header image
!if "${UNINSTALLERHEADERIMAGE}" != ""
  !define MUI_HEADERIMAGE_UNBITMAP "${UNINSTALLERHEADERIMAGE}"
!endif

; Uninstaller icon, unless an installer hook already defined one
!if "${UNINSTALLERICON}" != ""
  !ifndef MUI_UNICON
    !define MUI_UNICON "${UNINSTALLERICON}"
  !endif
!endif

; Bium: 이미지. MUI 기본 동작(FitControl)은 이미지를 칸 크기에 맞춰 가로세로 비율을 무시하고 픽셀을 복제해 늘린다.
; 한국어 화면(대화 상자가 영어보다 넓고 낮다)이나 125%·150% 화면 배율에서는 로고와 글자가 깨진다.
; 그래서 기준 크기의 3배로 만든 이미지(windows/make-installer-images.ps1)를 화면이 뜰 때 칸의 실제 크기로
; 줄여 다시 그린다. 줄이는 방식은 HALFTONE(면적 평균)이고, 비율을 지킨 채 칸을 채우며 넘치는 가장자리는 자른다.
!define MUI_CUSTOMFUNCTION_GUIINIT BiumGuiInit
!define MUI_CUSTOMFUNCTION_UNGUIINIT un.BiumGuiInit

; Define registry key to store installer language
!define MUI_LANGDLL_REGISTRY_ROOT "HKCU"
!define MUI_LANGDLL_REGISTRY_KEY "${MANUPRODUCTKEY}"
!define MUI_LANGDLL_REGISTRY_VALUENAME "Installer Language"

; Installer pages, must be ordered as they appear
; 1. Welcome Page
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!define MUI_PAGE_CUSTOMFUNCTION_SHOW BiumWelcomeShow ; Bium: 이미지
!insertmacro MUI_PAGE_WELCOME

; 2. License Page (if defined)
!if "${LICENSE}" != ""
  !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
  !insertmacro MUI_PAGE_LICENSE "${LICENSE}"
!endif

; 3. Install mode (if it is set to `both`)
!if "${INSTALLMODE}" == "both"
  !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
  !insertmacro MULTIUSER_PAGE_INSTALLMODE
!endif

; 4. Custom page to ask user if he wants to reinstall/uninstall
;    only if a previous installation was detected
!include "pages\reinstall.nsh"
Page custom PageReinstall PageLeaveReinstall

; 5. Choose install directory page
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!insertmacro MUI_PAGE_DIRECTORY

; 6. Start menu shortcut page
!if "${STARTMENUFOLDER}" != ""
  !define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
  !define MUI_STARTMENUPAGE_DEFAULTFOLDER "${STARTMENUFOLDER}"
!else
  !define MUI_PAGE_CUSTOMFUNCTION_PRE Skip
!endif
!insertmacro MUI_PAGE_STARTMENU Application $AppStartMenuFolder

; 7. Installation page
!insertmacro MUI_PAGE_INSTFILES

; 8. Finish page
;
; Don't auto jump to finish page after installation page,
; because the installation page has useful info that can be used debug any issues with the installer.
!define MUI_FINISHPAGE_NOAUTOCLOSE
; Use show readme button in the finish page as a button create a desktop shortcut
!define MUI_FINISHPAGE_SHOWREADME
!define MUI_FINISHPAGE_SHOWREADME_TEXT "$(createDesktop)"
!define MUI_FINISHPAGE_SHOWREADME_FUNCTION CreateOrUpdateDesktopShortcut
; Show run app after installation.
!define MUI_FINISHPAGE_RUN
!define MUI_FINISHPAGE_RUN_FUNCTION RunMainBinary
!define MUI_PAGE_CUSTOMFUNCTION_PRE SkipIfPassive
!define MUI_PAGE_CUSTOMFUNCTION_SHOW BiumFinishShow ; Bium: 이미지
; Allow hooks to `!undef` or redefine the finish page defines above
!ifmacrodef NSIS_HOOK_PREFINISHPAGE
  !insertmacro NSIS_HOOK_PREFINISHPAGE
!endif
!insertmacro MUI_PAGE_FINISH

Function RunMainBinary
  nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" ""
FunctionEnd

; Bium: 이미지. 스택에 [이미지 칸 핸들, BMP 경로]를 넣고 부르면 칸에 맞춘 새 비트맵을 칸에 넣고
; 그 핸들을 돌려준다. 한 단계라도 실패하면 0을 돌려주고 칸에는 원래 이미지가 그대로 남는다.
; 새 비트맵이 칸에 붙은 것을 확인한 뒤에만 이전 비트맵을 지운다.
!if ${NSIS_PTR_SIZE} > 4
  !define BIUM_BITMAP_STRUCT_SIZE 32 ; BITMAP (x64: bmBits 앞에 정렬 패딩)
!else
  !define BIUM_BITMAP_STRUCT_SIZE 24 ; BITMAP (x86)
!endif
!macro BIUM_DEFINE_FIT_IMAGE UN
Function ${UN}BiumFitImage
  System::Store "S"
  Pop $9 ; BMP 경로
  Pop $0 ; 이미지 칸
  StrCpy $R9 0 ; 결과(새 비트맵)
  StrCpy $4 0  ; 원본 비트맵
  StrCpy $8 0  ; 원본용 DC
  StrCpy $R6 0 ; 결과용 DC
  StrCpy $R8 0 ; 그린 비트맵(칸에 붙기 전)

  ; 칸의 실제 픽셀 크기: $2 x $3
  StrCpy $2 0
  StrCpy $3 0
  System::Alloc 16
  Pop $1
  ${If} $1 P<> 0
    System::Call 'user32::GetClientRect(p r0, p r1) i .r5'
    ${If} $5 <> 0
      System::Call '*$1(i, i, i .r2, i .r3)'
    ${EndIf}
    System::Free $1
  ${EndIf}
  ${If} $2 <= 0
  ${OrIf} $3 <= 0
    Goto done
  ${EndIf}

  ; 원본 비트맵과 크기: $5 x $6
  System::Call 'user32::LoadImage(p 0, t r9, i 0, i 0, i 0, i 0x10) p .r4' ; IMAGE_BITMAP, LR_LOADFROMFILE
  ${If} $4 P= 0
    Goto done
  ${EndIf}
  StrCpy $5 0
  StrCpy $6 0
  System::Alloc ${BIUM_BITMAP_STRUCT_SIZE}
  Pop $1
  ${If} $1 P<> 0
    System::Call 'gdi32::GetObject(p r4, i ${BIUM_BITMAP_STRUCT_SIZE}, p r1) i .r7'
    ${If} $7 = ${BIUM_BITMAP_STRUCT_SIZE}
      System::Call '*$1(i, i .r5, i .r6)'
    ${EndIf}
    System::Free $1
  ${EndIf}
  ${If} $5 <= 0
  ${OrIf} $6 <= 0
    Goto done
  ${EndIf}

  ; 비율을 지키며 칸을 채우도록 원본에서 가져올 영역(x $R2, y $R3, 너비 $R4, 높이 $R5)을 정한다.
  IntOp $R0 $2 * $6
  IntOp $R1 $3 * $5
  ${If} $R0 > $R1 ; 칸이 원본보다 가로로 넓다: 위아래를 자른다
    StrCpy $R4 $5
    IntOp $R5 $3 * $5
    IntOp $R5 $R5 / $2
    StrCpy $R2 0
    IntOp $R3 $6 - $R5
    IntOp $R3 $R3 / 2
  ${Else} ; 칸이 세로로 길다: 좌우를 자른다
    StrCpy $R5 $6
    IntOp $R4 $2 * $6
    IntOp $R4 $R4 / $3
    StrCpy $R3 0
    IntOp $R2 $5 - $R4
    IntOp $R2 $R2 / 2
  ${EndIf}
  ${If} $R4 <= 0
  ${OrIf} $R5 <= 0
    Goto done
  ${EndIf}

  ; 알파 채널이 없는 24비트 DIB에 HALFTONE(면적 평균)으로 줄여 그린다.
  System::Call 'user32::GetDC(p 0) p .r7'
  ${If} $7 P= 0
    Goto done
  ${EndIf}
  System::Call 'gdi32::CreateCompatibleDC(p r7) p .r8'
  System::Call 'gdi32::CreateCompatibleDC(p r7) p .R6'
  System::Call 'user32::ReleaseDC(p 0, p r7)'
  ${If} $8 P= 0
  ${OrIf} $R6 P= 0
    Goto done
  ${EndIf}
  System::Alloc 44 ; BITMAPINFO
  Pop $1
  ${If} $1 P= 0
    Goto done
  ${EndIf}
  System::Call '*$1(i 40, i r2, i r3, &i2 1, &i2 24, i 0, i 0, i 0, i 0, i 0, i 0)'
  System::Call 'gdi32::CreateDIBSection(p R6, p r1, i 0, *p .r7, p 0, i 0) p .R8'
  System::Free $1
  ${If} $R8 P= 0
    Goto done
  ${EndIf}
  System::Call 'gdi32::SelectObject(p r8, p r4) p .R0'
  System::Call 'gdi32::SelectObject(p R6, p R8) p .R1'
  StrCpy $7 0 ; 그리기 성공 여부
  ${If} $R0 P<> 0
  ${AndIf} $R1 P<> 0
    System::Call 'gdi32::SetStretchBltMode(p R6, i 4) i .r1' ; HALFTONE
    ${If} $1 <> 0
      System::Call 'gdi32::SetBrushOrgEx(p R6, i 0, i 0, p 0) i .r1'
      ${If} $1 <> 0
        System::Call 'gdi32::StretchBlt(p R6, i 0, i 0, i r2, i r3, p r8, i R2, i R3, i R4, i R5, i 0x00CC0020) i .r7' ; SRCCOPY
      ${EndIf}
    ${EndIf}
  ${EndIf}
  ${If} $R0 P<> 0
    System::Call 'gdi32::SelectObject(p r8, p R0)'
  ${EndIf}
  ${If} $R1 P<> 0
    System::Call 'gdi32::SelectObject(p R6, p R1)'
  ${EndIf}
  ${If} $7 = 0
    Goto done
  ${EndIf}

  ; 칸에 붙이고(STM_SETIMAGE), 실제로 붙었는지 확인(STM_GETIMAGE)한 뒤에만 이전 비트맵을 지운다.
  SendMessage $0 0x0172 0 $R8 $1
  SendMessage $0 0x0173 0 0 $7
  ${If} $7 P= $R8
    ${If} $1 P<> 0
    ${AndIf} $1 P<> $R8
      System::Call 'gdi32::DeleteObject(p r1)'
    ${EndIf}
    StrCpy $R9 $R8
    StrCpy $R8 0 ; 이제 칸이 가진다
  ${EndIf}

  done:
  ; DC를 먼저 지운다. 비트맵이 DC에 선택된 채로 남아 있으면 DeleteObject가 실패한다.
  ${If} $8 P<> 0
    System::Call 'gdi32::DeleteDC(p r8)'
  ${EndIf}
  ${If} $R6 P<> 0
    System::Call 'gdi32::DeleteDC(p R6)'
  ${EndIf}
  ${If} $R8 P<> 0
    System::Call 'gdi32::DeleteObject(p R8)'
  ${EndIf}
  ${If} $4 P<> 0
    System::Call 'gdi32::DeleteObject(p r4)'
  ${EndIf}
  Push $R9
  System::Store "L"
FunctionEnd

!macroend
!insertmacro BIUM_DEFINE_FIT_IMAGE ""
!insertmacro BIUM_DEFINE_FIT_IMAGE "un."

; 머리 이미지(컨트롤 ID 1046)는 창이 처음 뜰 때 한 번 다시 그리고, 창이 닫힐 때 지운다.
; .onGUIEnd/un.onGUIEnd를 여기서 정의하므로, installer_hooks에서 같은 함수를 정의하면 안 된다.
Var BiumHeaderBitmap
Var BiumUnHeaderBitmap
Function BiumGuiInit
  Push $0
  GetDlgItem $0 $HWNDPARENT 1046
  Push $0
  Push "$PLUGINSDIR\modern-header.bmp"
  Call BiumFitImage
  Pop $BiumHeaderBitmap
  ${If} $BiumHeaderBitmap P= 0 ; 다시 그리지 못했으면 칸에 남은 기본 이미지를 창이 닫힐 때 지운다
    SendMessage $0 0x0173 0 0 $BiumHeaderBitmap ; STM_GETIMAGE
  ${EndIf}
  Pop $0
FunctionEnd
Function un.BiumGuiInit
  Push $0
  GetDlgItem $0 $HWNDPARENT 1046
  Push $0
  Push "$PLUGINSDIR\modern-header.bmp"
  Call un.BiumFitImage
  Pop $BiumUnHeaderBitmap
  ${If} $BiumUnHeaderBitmap P= 0 ; 다시 그리지 못했으면 칸에 남은 기본 이미지를 창이 닫힐 때 지운다
    SendMessage $0 0x0173 0 0 $BiumUnHeaderBitmap ; STM_GETIMAGE
  ${EndIf}
  Pop $0
FunctionEnd
Function .onGUIEnd
  ${If} $BiumHeaderBitmap P<> 0
    System::Call 'gdi32::DeleteObject(p $BiumHeaderBitmap)'
  ${EndIf}
FunctionEnd
Function un.onGUIEnd
  ${If} $BiumUnHeaderBitmap P<> 0
    System::Call 'gdi32::DeleteObject(p $BiumUnHeaderBitmap)'
  ${EndIf}
FunctionEnd

; 옆 이미지: 환영·마침 화면이 보이기 직전에 다시 그린다. MUI가 화면을 떠날 때 지우는 핸들도 새것으로 바꾼다.
Function BiumWelcomeShow
  Push $0
  Push $mui.WelcomePage.Image
  Push "$PLUGINSDIR\modern-wizard.bmp"
  Call BiumFitImage
  Pop $0
  ${If} $0 P<> 0
    StrCpy $mui.WelcomePage.Image.Bitmap $0
  ${EndIf}
  Pop $0
FunctionEnd

Function BiumFinishShow
  Push $0
  Push $mui.FinishPage.Image
  Push "$PLUGINSDIR\modern-wizard.bmp"
  Call BiumFitImage
  Pop $0
  ${If} $0 P<> 0
    StrCpy $mui.FinishPage.Image.Bitmap $0
  ${EndIf}
  Pop $0
FunctionEnd

; Uninstaller Pages
; 1. Confirm uninstall page
!include "pages\uninstall-confirm.nsh"
!define MUI_PAGE_CUSTOMFUNCTION_SHOW un.ConfirmShow
!define MUI_PAGE_CUSTOMFUNCTION_LEAVE un.ConfirmLeave
!define MUI_PAGE_CUSTOMFUNCTION_PRE un.SkipIfPassive
!insertmacro MUI_UNPAGE_CONFIRM

; 2. Uninstalling Page
!insertmacro MUI_UNPAGE_INSTFILES

;Languages
; PageReinstall reads the misspelled `choowHowToInstall` as a fallback, and makensis warns
; about a language string that is read but never set, so default it to an empty string for
; every language. This runs before the language files are included, so a custom language
; file that only defines the old spelling overrides the default and the fallback shows its
; text. `0` as the language id means the language inserted right above.
; TODO: remove the `choowHowToInstall` fallback in a future major version
{{#each languages}}
!insertmacro MUI_LANGUAGE "{{this}}"
LangString choowHowToInstall 0 ""
{{/each}}
!insertmacro MUI_RESERVEFILE_LANGDLL
{{#each language_files}}
  !include "{{this}}"
{{/each}}

Function .onInit
  ${GetOptions} $CMDLINE "/P" $PassiveMode
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}

  ${GetOptions} $CMDLINE "/NS" $NoShortcutMode
  ${IfNot} ${Errors}
    StrCpy $NoShortcutMode 1
  ${EndIf}

  ${GetOptions} $CMDLINE "/UPDATE" $UpdateMode
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}

  ; Bium: 이 설치 프로그램이 실행하는 제거 프로그램(이전 버전 제거)이 알 수 있게 표시한다.
  ; 환경 변수는 이 프로세스와 그 자식에게만 보이고, 설치가 끝나면 사라진다.
  ; 설정에 실패하면 이전 버전 제거 때 데이터 삭제가 미리 켜질 수 있으므로, 설치를 멈춘다(데이터 보존 쪽으로 실패).
  System::Call 'kernel32::SetEnvironmentVariable(t "BIUM_INSTALLER", t "1") i .r0'
  ${If} $0 = 0
    MessageBox MB_ICONSTOP "Setup could not start correctly. Please try again." /SD IDOK
    Abort
  ${EndIf}

  !if "${DISPLAYLANGUAGESELECTOR}" == "true"
    !insertmacro MUI_LANGDLL_DISPLAY
  !endif

  !insertmacro SetContext

  ${If} $INSTDIR != "${PLACEHOLDER_INSTALL_DIR}"
    ; Remember the install dir passed with `/D=`,
    ; `MULTIUSER_INIT` overwrites $INSTDIR when install mode is `both`
    StrCpy $CmdLineInstallDir $INSTDIR
  ${Else}
    ; Set default install location
    !if "${INSTALLMODE}" == "perMachine"
      ${If} ${RunningX64}
        !if "${ARCH}" == "x64"
          StrCpy $INSTDIR "$PROGRAMFILES64\${PRODUCTNAME}"
        !else if "${ARCH}" == "arm64"
          StrCpy $INSTDIR "$PROGRAMFILES64\${PRODUCTNAME}"
        !else
          StrCpy $INSTDIR "$PROGRAMFILES32\${PRODUCTNAME}"
        !endif
      ${Else}
        StrCpy $INSTDIR "$PROGRAMFILES\${PRODUCTNAME}"
      ${EndIf}
    !else if "${INSTALLMODE}" == "currentUser"
      StrCpy $INSTDIR "$LOCALAPPDATA\${PRODUCTNAME}"
    !endif

    Call RestorePreviousInstallLocation
  ${EndIf}


  !if "${INSTALLMODE}" == "both"
    !insertmacro MULTIUSER_INIT
  !endif

  ; Abort downgrades if they are disabled, in the modes that skip the reinstall page choice:
  ; silent, passive and update
  !if "${ALLOWDOWNGRADES}" == "false"
  ${If} ${Silent}
  ${OrIf} $PassiveMode = 1
  ${OrIf} $UpdateMode = 1
    ; Compare with the same installation the reinstall page would: a WiX one first
    Call FindWixInstall
    ${If} $WixSearchResult != ""
      ReadRegStr $ExistingVersion HKLM "$WixSearchResult" "DisplayVersion"
    ${Else}
      ReadRegStr $ExistingVersion SHCTX "${UNINSTKEY}" "DisplayVersion"
    ${EndIf}
    nsis_tauri_utils::SemverCompare "${VERSION}" $ExistingVersion
    Pop $VersionCompareResult
    ; If downgrading
    ${If} $VersionCompareResult = -1
      ${If} ${Silent}
        !insertmacro WriteErrorToConsole "$(silentDowngrades)"
      ${Else}
        MessageBox MB_ICONSTOP "$(silentDowngrades)"
      ${EndIf}
      Abort
    ${EndIf}
  ${EndIf}
  !endif
FunctionEnd

; Sections run in the order they are declared,
; so this has to stay above `Section Install`
!include "webview2.nsh"

; Size of the installation in KB and the amount of files and directories
; it contains, only the size is used but `${GetSize}` needs all three
Var InstalledSize
Var InstalledFileCount
Var InstalledDirCount

Section Install
  SetOutPath $INSTDIR

  !ifmacrodef NSIS_HOOK_PREINSTALL
    !insertmacro NSIS_HOOK_PREINSTALL
  !endif

  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"

  ; Copy main executable
  File "${MAINBINARYSRCPATH}"

  ; Copy resources
  {{#each resources_dirs}}
    CreateDirectory "$INSTDIR\\{{this}}"
  {{/each}}
  {{#each resources}}
    File /a "/oname={{this.[1]}}" "{{no-escape @key}}"
  {{/each}}

  ; Copy external binaries
  {{#each binaries}}
    File /a "/oname={{this}}" "{{no-escape @key}}"
  {{/each}}

  ; Create file associations
  {{#each file_associations as |association| ~}}
    {{#each association.ext as |ext| ~}}
       !insertmacro APP_ASSOCIATE "{{ext}}" "{{or association.name ext}}" "{{association-description association.description ext}}" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0" "Open with ${PRODUCTNAME}" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
    {{/each}}
  {{/each}}

  ; Register deep links
  {{#each deep_link_protocols as |protocol| ~}}
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}" "URL Protocol" ""
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}" "" "URL:${BUNDLEID} protocol"
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}\DefaultIcon" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\",0"
    WriteRegStr SHCTX "Software\Classes\\{{protocol}}\shell\open\command" "" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
  {{/each}}

  ; Create uninstaller
  WriteUninstaller "$INSTDIR\uninstall.exe"

  ; Save $INSTDIR in registry for future installations
  WriteRegStr SHCTX "${MANUPRODUCTKEY}" "" $INSTDIR

  !if "${INSTALLMODE}" == "both"
    ; Save install mode to be selected by default for the next installation such as updating
    ; or when uninstalling
    WriteRegStr SHCTX "${UNINSTKEY}" $MultiUser.InstallMode 1
  !endif

  ; Remove old main binary if it doesn't match new main binary name
  ReadRegStr $OldMainBinaryName SHCTX "${UNINSTKEY}" "MainBinaryName"
  ${If} $OldMainBinaryName != ""
  ${AndIf} $OldMainBinaryName != "${MAINBINARYNAME}.exe"
    Delete "$INSTDIR\$OldMainBinaryName"
  ${EndIf}

  ; Save current MAINBINARYNAME for future updates
  WriteRegStr SHCTX "${UNINSTKEY}" "MainBinaryName" "${MAINBINARYNAME}.exe"

  ; Registry information for add/remove programs
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayName" "${PRODUCTNAME}"
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayIcon" "$\"$INSTDIR\${MAINBINARYNAME}.exe$\""
  WriteRegStr SHCTX "${UNINSTKEY}" "DisplayVersion" "${VERSION}"
  WriteRegStr SHCTX "${UNINSTKEY}" "Publisher" "${MANUFACTURER}"
  WriteRegStr SHCTX "${UNINSTKEY}" "InstallLocation" "$\"$INSTDIR$\""
  WriteRegStr SHCTX "${UNINSTKEY}" "UninstallString" "$\"$INSTDIR\uninstall.exe$\""
  WriteRegDWORD SHCTX "${UNINSTKEY}" "NoModify" "1"
  WriteRegDWORD SHCTX "${UNINSTKEY}" "NoRepair" "1"

  ${GetSize} "$INSTDIR" "/M=uninstall.exe /S=0K /G=0" $InstalledSize $InstalledFileCount $InstalledDirCount
  IntOp $InstalledSize $InstalledSize + ${ESTIMATEDSIZE}
  IntFmt $InstalledSize "0x%08X" $InstalledSize
  WriteRegDWORD SHCTX "${UNINSTKEY}" "EstimatedSize" "$InstalledSize"

  !if "${HOMEPAGE}" != ""
    WriteRegStr SHCTX "${UNINSTKEY}" "URLInfoAbout" "${HOMEPAGE}"
    WriteRegStr SHCTX "${UNINSTKEY}" "URLUpdateInfo" "${HOMEPAGE}"
    WriteRegStr SHCTX "${UNINSTKEY}" "HelpLink" "${HOMEPAGE}"
  !endif

  ; Create start menu shortcut
  !insertmacro MUI_STARTMENU_WRITE_BEGIN Application
    Call CreateOrUpdateStartMenuShortcut
  !insertmacro MUI_STARTMENU_WRITE_END

  ; Create desktop shortcut for silent and passive installers
  ; because finish page will be skipped
  ${If} $PassiveMode = 1
  ${OrIf} ${Silent}
    Call CreateOrUpdateDesktopShortcut
  ${EndIf}

  !ifmacrodef NSIS_HOOK_POSTINSTALL
    !insertmacro NSIS_HOOK_POSTINSTALL
  !endif

  ; Auto close this page for passive mode
  ${If} $PassiveMode = 1
    SetAutoClose true
  ${EndIf}
SectionEnd

; Arguments passed with the `/ARGS` flag,
; forwarded to the app when it is started by the installer
Var LaunchArgs

Function .onInstSuccess
  ; Check for `/R` flag only in silent and passive installers because
  ; GUI installer has a toggle for the user to (re)start the app
  ${If} $PassiveMode = 1
  ${OrIf} ${Silent}
    ${GetOptions} $CMDLINE "/R" $LaunchArgs
    ${IfNot} ${Errors}
      ${GetOptions} $CMDLINE "/ARGS" $LaunchArgs
      nsis_tauri_utils::RunAsUser "$INSTDIR\${MAINBINARYNAME}.exe" "$LaunchArgs"
    ${EndIf}
  ${EndIf}
FunctionEnd

; Bium: 설치 프로그램이 이 제거 프로그램을 실행했는지(BIUM_INSTALLER 환경 변수)
Var LaunchedByInstaller

Function un.onInit
  !insertmacro SetContext

  !if "${INSTALLMODE}" == "both"
    !insertmacro MULTIUSER_UNINIT
  !endif

  !insertmacro MUI_UNGETLANGUAGE

  ${GetOptions} $CMDLINE "/P" $PassiveMode
  ${IfNot} ${Errors}
    StrCpy $PassiveMode 1
  ${EndIf}

  ${GetOptions} $CMDLINE "/UPDATE" $UpdateMode
  ${IfNot} ${Errors}
    StrCpy $UpdateMode 1
  ${EndIf}

  ; Delete app data without user interaction (e.g. in silent or passive mode),
  ; also pre-checks the `Delete app data` check box in interactive mode
  ${GetOptions} $CMDLINE "/DELETEAPPDATA" $DeleteAppDataCheckboxState
  ${IfNot} ${Errors}
    StrCpy $DeleteAppDataCheckboxState 1
  ${EndIf}

  ; Bium: 사용자가 직접 대화형으로 제거할 때만 "앱 데이터 삭제"를 미리 켠다.
  ; 조용한(/S)·수동(/P)·업데이트(/UPDATE) 제거와, 설치 프로그램이 부른 제거는 기본값(꺼짐)을 둔다.
  ${IfNot} ${Silent}
  ${AndIf} $PassiveMode <> 1
  ${AndIf} $UpdateMode <> 1
    ReadEnvStr $LaunchedByInstaller "BIUM_INSTALLER"
    ${If} $LaunchedByInstaller == ""
      StrCpy $DeleteAppDataCheckboxState 1
    ${EndIf}
  ${EndIf}
FunctionEnd

{{#if deep_link_protocols}}
; Command a deep link protocol is registered to open,
; used to check whether the protocol belongs to this app
Var DeepLinkCommand
{{/if}}

Section Uninstall

  !ifmacrodef NSIS_HOOK_PREUNINSTALL
    !insertmacro NSIS_HOOK_PREUNINSTALL
  !endif

  !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"

  ; Delete the app directory and its content from disk
  ; Copy main executable
  Delete "$INSTDIR\${MAINBINARYNAME}.exe"

  ; Delete resources
  {{#each resources}}
    Delete "$INSTDIR\\{{this.[1]}}"
  {{/each}}

  ; Delete external binaries
  {{#each binaries}}
    Delete "$INSTDIR\\{{this}}"
  {{/each}}

  ; Delete app associations
  {{#each file_associations as |association| ~}}
    {{#each association.ext as |ext| ~}}
      !insertmacro APP_UNASSOCIATE "{{ext}}" "{{or association.name ext}}"
    {{/each}}
  {{/each}}

  ; Delete deep links
  {{#each deep_link_protocols as |protocol| ~}}
    ReadRegStr $DeepLinkCommand SHCTX "Software\Classes\\{{protocol}}\shell\open\command" ""
    ${If} $DeepLinkCommand == "$\"$INSTDIR\${MAINBINARYNAME}.exe$\" $\"%1$\""
      DeleteRegKey SHCTX "Software\Classes\\{{protocol}}"
    ${EndIf}
  {{/each}}


  ; Delete uninstaller
  Delete "$INSTDIR\uninstall.exe"

  {{#each resources_ancestors}}
  RMDir /REBOOTOK "$INSTDIR\\{{this}}"
  {{/each}}
  RMDir "$INSTDIR"

  ; Remove shortcuts if not updating
  ${If} $UpdateMode <> 1
    !insertmacro DeleteAppUserModelId

    ; Remove start menu shortcut
    !insertmacro MUI_STARTMENU_GETFOLDER Application $AppStartMenuFolder
    !insertmacro IsShortcutTarget "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $ShortcutTargetMatches
    ${If} $ShortcutTargetMatches = 1
      !insertmacro UnpinShortcut "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
      Delete "$SMPROGRAMS\$AppStartMenuFolder\${PRODUCTNAME}.lnk"
      RMDir "$SMPROGRAMS\$AppStartMenuFolder"
    ${EndIf}
    !insertmacro IsShortcutTarget "$SMPROGRAMS\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $ShortcutTargetMatches
    ${If} $ShortcutTargetMatches = 1
      !insertmacro UnpinShortcut "$SMPROGRAMS\${PRODUCTNAME}.lnk"
      Delete "$SMPROGRAMS\${PRODUCTNAME}.lnk"
    ${EndIf}

    ; Remove desktop shortcuts
    !insertmacro IsShortcutTarget "$DESKTOP\${PRODUCTNAME}.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    Pop $ShortcutTargetMatches
    ${If} $ShortcutTargetMatches = 1
      !insertmacro UnpinShortcut "$DESKTOP\${PRODUCTNAME}.lnk"
      Delete "$DESKTOP\${PRODUCTNAME}.lnk"
    ${EndIf}
  ${EndIf}

  ; Remove registry information for add/remove programs
  !if "${INSTALLMODE}" == "both"
    DeleteRegKey SHCTX "${UNINSTKEY}"
  !else if "${INSTALLMODE}" == "perMachine"
    DeleteRegKey HKLM "${UNINSTKEY}"
  !else
    DeleteRegKey HKCU "${UNINSTKEY}"
  !endif

  ; Removes the Autostart entry for ${PRODUCTNAME} from the HKCU Run key if it exists.
  ; This ensures the program does not launch automatically after uninstallation if it exists.
  ; If it doesn't exist, it does nothing.
  ; We do this when not updating (to preserve the registry value on updates)
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
  ${EndIf}

  ; Delete app data if the checkbox is selected
  ; and if not updating
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    ; Clear the install location $INSTDIR from registry
    DeleteRegKey SHCTX "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty SHCTX "${MANUKEY}"

    ; Clear the install language from registry
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "Installer Language"
    DeleteRegKey /ifempty HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"

    SetShellVarContext current
    RmDir /r "$APPDATA\${BUNDLEID}"
    RmDir /r "$LOCALAPPDATA\${BUNDLEID}"
  ${EndIf}

  !ifmacrodef NSIS_HOOK_POSTUNINSTALL
    !insertmacro NSIS_HOOK_POSTUNINSTALL
  !endif

  ; Auto close if passive mode or updating
  ${If} $PassiveMode = 1
  ${OrIf} $UpdateMode = 1
    SetAutoClose true
  ${EndIf}
SectionEnd

!if "${INSTALLMODE}" == "both"
Function SetMultiUserInstallLocation
  ; MultiUser defaults to the installer's Program Files folder. Use the app's
  ; architecture when a native x64 installer contains a 32-bit application.
  !if "${ARCH}" == "x86"
    ${If} $MultiUser.InstallMode == "AllUsers"
      StrCpy $INSTDIR "$PROGRAMFILES32\${PRODUCTNAME}"
    ${EndIf}
  !endif

  Call RestorePreviousInstallLocation
FunctionEnd
!endif

Function RestorePreviousInstallLocation
  ; Install dir passed with `/D=` takes precedence
  ${If} $CmdLineInstallDir != ""
    StrCpy $INSTDIR $CmdLineInstallDir
    Return
  ${EndIf}

  ReadRegStr $PreviousInstallDir SHCTX "${MANUPRODUCTKEY}" ""
  StrCmp $PreviousInstallDir "" +2 0
    StrCpy $INSTDIR $PreviousInstallDir
FunctionEnd

Function Skip
  Abort
FunctionEnd

Function SkipIfPassive
  ${IfThen} $PassiveMode = 1  ${|} Abort ${|}
FunctionEnd
Function un.SkipIfPassive
  ${IfThen} $PassiveMode = 1  ${|} Abort ${|}
FunctionEnd
