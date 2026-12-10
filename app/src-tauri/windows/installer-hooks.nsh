; nogoji's additions to Tauri's NSIS template (bundle.windows.nsis.installerHooks).
;
; Tauri includes this file near the top of installer.nsi, before every Section
; of the template. So a Section declared here runs before the template's
; "WebView2" and "Install" sections, and before $INSTDIR is created.

!include WinVer.nsh

; Windows 10 1709 (build 16299) is the oldest supported Windows (decision Q136).
!define NOGOJI_MIN_BUILD 16299

; The app's own folders (see app/src-tauri/src/paths.rs). Only the default
; models folder is listed: a models_dir set elsewhere in config.toml is never
; touched by the uninstaller.
!define NOGOJI_ROAMING_DIR "$APPDATA\nogoji"
!define NOGOJI_LOCAL_DIR "$LOCALAPPDATA\nogoji"
!define NOGOJI_MODELS_DIR "${NOGOJI_LOCAL_DIR}\models"

; Must match RUN_VALUE_NAME in src/platform/windows/runkey.rs.
!define NOGOJI_RUN_VALUE "nogoji"
!define NOGOJI_STARTUP_APPROVED_KEY "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"

!define NOGOJI_INVALID_ATTRIBUTES -1
!define NOGOJI_ATTR_DIRECTORY 0x10
!define NOGOJI_ATTR_REPARSE_POINT 0x400

; ---------------------------------------------------------------------------
; Refuse Windows older than NOGOJI_MIN_BUILD before anything is downloaded,
; created or copied. /SD IDOK lets the silent installer (/S) go on to Quit;
; its exit code is then 1.

!macro NOGOJI_REFUSE_OLD_WINDOWS
  ${IfNot} ${AtLeastBuild} ${NOGOJI_MIN_BUILD}
    MessageBox MB_ICONSTOP|MB_OK "nogoji には Windows 10 バージョン 1709 以降が必要です。" /SD IDOK
    SetErrorLevel 1
    Quit
  ${EndIf}
!macroend

; GUI installer: runs before the first page. A silent installer skips
; .onGUIInit, so the hidden section below repeats the check.
!ifdef MUI_CUSTOMFUNCTION_GUIINIT
  !error "The template now sets MUI_CUSTOMFUNCTION_GUIINIT: move the OS check."
!endif
!define MUI_CUSTOMFUNCTION_GUIINIT nogoji.GuiInit
Function nogoji.GuiInit
  !insertmacro NOGOJI_REFUSE_OLD_WINDOWS
FunctionEnd

Section "-nogoji os check"
  !insertmacro NOGOJI_REFUSE_OLD_WINDOWS
SectionEnd

; ---------------------------------------------------------------------------
; Deleting a folder tree without following links.
;
; NSIS `RMDir /r` follows junctions: it deletes the files inside the folder a
; junction points to (checked on 2026-12-09 with the NSIS that tauri-cli
; 2.12.6 downloads). So the uninstaller never uses it on nogoji's folders.
; This function walks the tree itself: a junction or symbolic link is removed
; as a link (RMDir or Delete, which do not follow it), and only real folders
; are entered.
;
; Input: the path on the stack. Failures leave the item in place (NSIS sets
; the error flag); the uninstall goes on. Items that are left on purpose:
; - paths longer than MAX_PATH (GetFileAttributesW fails on them);
; - read-only files (Delete fails), and so their folders;
; - names ending in "." or " ". Windows strips those from the last part of a
;   path only, so such a name would be checked as one item (its namesake
;   without the "." or " ") and then walked as another, possibly a junction.

Function un.nogoji.RemoveTreeNoFollow
  Exch $0 ; path
  Push $1 ; attributes
  Push $2 ; find handle
  Push $3 ; entry name
  Push $4 ; bit test, last character

  System::Call 'kernel32::GetFileAttributesW(w r0) i .r1'
  ; 0 is never returned for a real item; it is also what "error" (the System
  ; plugin failing) becomes in IntOp. Treat both as failures.
  ${If} $1 = ${NOGOJI_INVALID_ATTRIBUTES}
  ${OrIf} $1 = 0
    Goto done
  ${EndIf}

  IntOp $4 $1 & ${NOGOJI_ATTR_REPARSE_POINT}
  ${If} $4 <> 0
    ; A junction or symbolic link: remove the link only.
    IntOp $4 $1 & ${NOGOJI_ATTR_DIRECTORY}
    ${If} $4 <> 0
      RMDir "$0"
    ${Else}
      Delete "$0"
    ${EndIf}
    Goto done
  ${EndIf}

  IntOp $4 $1 & ${NOGOJI_ATTR_DIRECTORY}
  ${If} $4 = 0
    Delete "$0"
    Goto done
  ${EndIf}

  FindFirst $2 $3 "$0\*"
  ${DoWhile} $3 != ""
    StrCpy $4 $3 1 -1 ; last character of the name
    ${If} $3 != "."
    ${AndIf} $3 != ".."
    ${AndIf} $4 != "."
    ${AndIf} $4 != " "
      Push "$0\$3"
      Call un.nogoji.RemoveTreeNoFollow
    ${EndIf}
    FindNext $2 $3
  ${Loop}
  FindClose $2
  RMDir "$0"

  done:
  Pop $4
  Pop $3
  Pop $2
  Pop $1
  Pop $0
FunctionEnd

; Removes the default models folder only when its parent is a real folder:
; through a linked parent, "models" would be another folder's content.
Function un.nogoji.RemoveModels
  Push $0
  Push $1
  System::Call 'kernel32::GetFileAttributesW(w "${NOGOJI_LOCAL_DIR}") i .r0'
  ${If} $0 <> ${NOGOJI_INVALID_ATTRIBUTES}
  ${AndIf} $0 <> 0
    IntOp $1 $0 & ${NOGOJI_ATTR_REPARSE_POINT}
    ${If} $1 = 0
      Push "${NOGOJI_MODELS_DIR}"
      Call un.nogoji.RemoveTreeNoFollow
      ; Not recursive: goes away only when empty (the install folder may be
      ; this same folder and still hold files the user put there).
      RMDir "${NOGOJI_LOCAL_DIR}"
    ${EndIf}
  ${EndIf}
  Pop $1
  Pop $0
FunctionEnd

; ---------------------------------------------------------------------------
; Pushes 1 when the path on the stack starts with a drive letter ("C:\..."),
; else 0. An empty $APPDATA would turn "$APPDATA\nogoji" into "\nogoji" on
; the current drive; a network path may hide a server-side junction.
Function un.nogoji.IsDrivePath
  Exch $0
  Push $1
  StrCpy $1 $0 2 1
  ${If} $1 == ":\"
    StrCpy $0 1
  ${Else}
    StrCpy $0 0
  ${EndIf}
  Pop $1
  Exch $0
FunctionEnd

; Removes the tree at the path on the stack (see RemoveTreeNoFollow) only
; when the path starts with a drive letter.
Function un.nogoji.RemoveDriveTree
  Exch $0
  Push $1
  Push $0
  Call un.nogoji.IsDrivePath
  Pop $1
  ${If} $1 = 1
    Push $0
    Call un.nogoji.RemoveTreeNoFollow
  ${EndIf}
  Pop $1
  Pop $0
FunctionEnd

; ---------------------------------------------------------------------------
; Runs first in the template's "Uninstall" section, after the confirm page
; has set $DeleteAppDataCheckboxState.
;
; The template deletes the WebView2 data ($APPDATA\${BUNDLEID} and
; $LOCALAPPDATA\${BUNDLEID}) with `RmDir /r`, which follows junctions. So when
; 「アプリケーションデータを削除する」 was checked, those folders are removed here
; first without following links, and the template's `RmDir /r` finds nothing
; (or only what could not be removed safely: then it still runs on that).
; The template's app-running check runs first, as it would before its own
; deletion: when nogoji is running and is not closed, the uninstall stops
; here and nothing is deleted.

!macro NSIS_HOOK_PREUNINSTALL
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
    SetShellVarContext current
    Push "$APPDATA\${BUNDLEID}"
    Call un.nogoji.RemoveDriveTree
    Push "$LOCALAPPDATA\${BUNDLEID}"
    Call un.nogoji.RemoveDriveTree
  ${EndIf}
!macroend

; Runs at the end of the template's "Uninstall" section, which has already
; deleted the HKCU Run value "nogoji" (except on /UPDATE).

!macro NSIS_HOOK_POSTUNINSTALL
  SetShellVarContext current

  ; Task Manager's enabled/disabled mark for the Run value. Kept on /UPDATE,
  ; like the template keeps the Run value itself: deleting only the mark
  ; would turn a startup item the user disabled back on.
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "${NOGOJI_STARTUP_APPROVED_KEY}" "${NOGOJI_RUN_VALUE}"
  ${EndIf}

  ; Settings, user words and the default models folder: only when the user
  ; checked 「アプリケーションデータを削除する」, never on /UPDATE.
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    Push "${NOGOJI_ROAMING_DIR}"
    Call un.nogoji.RemoveDriveTree
    Push $0
    Push $LOCALAPPDATA
    Call un.nogoji.IsDrivePath
    Pop $0
    ${If} $0 = 1
      Call un.nogoji.RemoveModels
    ${EndIf}
    Pop $0
  ${EndIf}
!macroend
