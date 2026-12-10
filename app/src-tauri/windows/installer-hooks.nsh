; nogoji's additions to Tauri's NSIS template (bundle.windows.nsis.installerHooks).
;
; Tauri includes this file near the top of installer.nsi, before every Section
; of the template. So a Section declared here runs before the template's
; "WebView2" and "Install" sections, and before $INSTDIR is created.
;
; Re-check against the rendered installer.nsi whenever tauri-cli changes
; (checked with 2.12.6). This file relies on these template lines:
; - this file is !included before every Section and before the first
;   MUI page, after utils.nsh (CheckIfAppIsRunning) and FileFunc.nsh;
; - `Var UpdateMode` and `Var DeleteAppDataCheckboxState`, set in .onInit /
;   un.onInit and on the uninstaller's confirm page (un.ConfirmLeave);
; - the template does not define MUI_CUSTOMFUNCTION_GUIINIT;
; - the "delete app data" block of Section Uninstall:
;   `${If} $DeleteAppDataCheckboxState = 1` / `${AndIf} $UpdateMode <> 1`
;   with its 5 registry lines (copied in NSIS_HOOK_POSTUNINSTALL) and its
;   2 `RmDir /r` lines on $APPDATA\${BUNDLEID} and $LOCALAPPDATA\${BUNDLEID};
; - no other `RmDir /r` on nogoji's folders;
; - Section WebView2: the registry check repeated in nogoji.WebView2Missing
;   and the unquoted `ExecWait "$6 ${WEBVIEW2INSTALLERARGS} /install" $1`;
; - the defines INSTALLMODE (must be "currentUser"; NSIS_HOOK_POSTUNINSTALL
;   fails the build otherwise), MANUKEY, MANUPRODUCTKEY, BUNDLEID,
;   MAINBINARYNAME and PRODUCTNAME, used in the uninstall hooks.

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

; The template's WebView2 check (Section WebView2 in installer.nsi). Its
; ${WEBVIEW2APPGUID} is defined after this file is included, so it is
; repeated here.
!define NOGOJI_WEBVIEW2_CLIENT_REG "Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}"
!define NOGOJI_WEBVIEW2_VERSION_VALUE "pv"

; Set by NSIS_HOOK_PREUNINSTALL: 1 when this uninstall deletes the app data.
Var NogojiDeleteAppData

!define NOGOJI_DRIVE_FIXED 3
!define NOGOJI_TOKEN_QUERY 0x8
!define NOGOJI_TOKEN_ELEVATION_CLASS 20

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

; ---------------------------------------------------------------------------
; Refuse to go on when WebView2 is missing and $TEMP contains a space.
;
; The template then copies the WebView2 bootstrapper into $TEMP and runs it
; with `ExecWait "$6 /silent /install"`, $6 unquoted. With $TEMP at
; "D:\My Temp", Windows tries "D:\My.exe" first: measured on 2026-12-10, a
; stand-in My.exe ran instead of the bootstrapper. That section cannot be
; changed from here, so the installer stops before it. On /UPDATE the
; template skips the WebView2 install, so nothing is checked then.

; Pushes 1 when the template would install WebView2 (no version found), else 0.
Function nogoji.WebView2Missing
  Push $0
  ${If} ${RunningX64}
    ReadRegStr $0 HKLM "SOFTWARE\WOW6432Node\${NOGOJI_WEBVIEW2_CLIENT_REG}" "${NOGOJI_WEBVIEW2_VERSION_VALUE}"
  ${Else}
    ReadRegStr $0 HKLM "SOFTWARE\${NOGOJI_WEBVIEW2_CLIENT_REG}" "${NOGOJI_WEBVIEW2_VERSION_VALUE}"
  ${EndIf}
  ${If} $0 == ""
    ReadRegStr $0 HKCU "SOFTWARE\${NOGOJI_WEBVIEW2_CLIENT_REG}" "${NOGOJI_WEBVIEW2_VERSION_VALUE}"
  ${EndIf}
  ${If} $0 == ""
    StrCpy $0 1
  ${Else}
    StrCpy $0 0
  ${EndIf}
  Exch $0
FunctionEnd

; Pushes 1 when $TEMP contains a space, else 0.
Function nogoji.TempHasSpace
  Push $0
  Push $1
  Push $2
  StrCpy $0 0
  StrCpy $2 0
  ${Do}
    StrCpy $1 $TEMP 1 $2
    ${If} $1 == ""
      ${Break}
    ${EndIf}
    ${If} $1 == " "
      StrCpy $0 1
      ${Break}
    ${EndIf}
    IntOp $2 $2 + 1
  ${Loop}
  Pop $2
  Pop $1
  Exch $0
FunctionEnd

Function nogoji.RefuseTempWithSpace
  Push $0
  Push $1
  ${GetParameters} $0
  ClearErrors
  ${GetOptions} $0 "/UPDATE" $1
  ${If} ${Errors}
    Call nogoji.WebView2Missing
    Pop $0
    ${If} $0 = 1
      Call nogoji.TempHasSpace
      Pop $0
      ${If} $0 = 1
        MessageBox MB_ICONSTOP|MB_OK "WebView2 ランタイムが見つかりません。Microsoft の配布ページから「WebView2 ランタイム」を入れてから、もう一度このインストーラーを実行してください。$\r$\n（一時フォルダ $TEMP のパスに空白が含まれるため、このインストーラーからは入れられません。）" /SD IDOK
        SetErrorLevel 1
        Quit
      ${EndIf}
    ${EndIf}
  ${EndIf}
  Pop $1
  Pop $0
FunctionEnd

; GUI installer: runs before the first page. A silent installer skips
; .onGUIInit, so the hidden section below repeats the checks.
!ifdef MUI_CUSTOMFUNCTION_GUIINIT
  !error "The template now sets MUI_CUSTOMFUNCTION_GUIINIT: move the OS check."
!endif
!define MUI_CUSTOMFUNCTION_GUIINIT nogoji.GuiInit
Function nogoji.GuiInit
  !insertmacro NOGOJI_REFUSE_OLD_WINDOWS
  Call nogoji.RefuseTempWithSpace
FunctionEnd

Section "-nogoji checks"
  !insertmacro NOGOJI_REFUSE_OLD_WINDOWS
  Call nogoji.RefuseTempWithSpace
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
; the error flag); the uninstall goes on, and POSTUNINSTALL lists what is
; left. Items that are left on purpose:
; - paths longer than MAX_PATH (GetFileAttributesW fails on them). Do not
;   make the uninstaller long-path aware to change this: NSIS strings hold
;   1024 characters, and a cut path could name a sibling item or loop;
; - names ending in "." or " ". Windows strips those from the last part of a
;   path only, so such a name would be checked as one item (its namesake
;   without the "." or " ") and then walked as another, possibly a junction.
; Read-only files are deleted: NSIS `Delete` clears the attribute first
; (checked on 2026-12-10).
;
; Each item is checked by path and then removed by path, so a link swapped
; in between those two steps would be followed. That is accepted because
; the uninstaller runs with the user's own rights (PREUNINSTALL refuses to
; delete when elevated), and a program with those rights could delete the
; same files anyway.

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
  ${If} $2 != ""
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
  ${EndIf}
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
  StrCpy $1 "${NOGOJI_LOCAL_DIR}"
  System::Call 'kernel32::GetFileAttributesW(w r1) i .r0'
  ${If} $0 <> ${NOGOJI_INVALID_ATTRIBUTES}
  ${AndIf} $0 <> 0
    IntOp $1 $0 & ${NOGOJI_ATTR_REPARSE_POINT}
    Push "${NOGOJI_MODELS_DIR}"
    Call un.nogoji.HoldsInstDir
    Pop $0
    ${If} $1 = 0
    ${AndIf} $0 = 0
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
; Pushes 1 when the path on the stack is on a local fixed drive ("C:\...",
; GetDriveTypeW = DRIVE_FIXED), else 0. An empty $APPDATA would turn
; "$APPDATA\nogoji" into "\nogoji" on the current drive; a network path,
; mapped drive included, may hide a server-side junction. A `subst` drive
; reports DRIVE_FIXED (checked on 2026-12-10) and is accepted: it maps a
; local folder.
Function un.nogoji.IsFixedDrivePath
  Exch $0
  Push $1
  Push $2
  StrCpy $1 $0 1
  StrCpy $2 $0 2 1
  StrCpy $0 0
  ${If} $2 == ":\"
  ${AndIf} $1 != ""
    StrCpy $2 "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
    ${Do}
      StrCpy $0 $2 1
      ${If} $0 == ""
        ${Break}
      ${EndIf}
      ${If} $0 == $1 ; LogicLib == ignores case
        ${Break}
      ${EndIf}
      StrCpy $2 $2 "" 1
    ${Loop}
    ${If} $0 != ""
      System::Call 'kernel32::GetDriveTypeW(w "$1:\") i .r0'
      ${If} $0 = ${NOGOJI_DRIVE_FIXED}
        StrCpy $0 1
      ${Else}
        StrCpy $0 0
      ${EndIf}
    ${Else}
      StrCpy $0 0
    ${EndIf}
  ${EndIf}
  Pop $2
  Pop $1
  Exch $0
FunctionEnd

; Pushes 1 when this process runs elevated, else 0. A failed check counts
; as elevated, so nothing is deleted. With UAC turned off, or as the
; built-in Administrator, the token always counts as elevated: then the
; uninstaller never deletes app data, which is the safe side.
Function un.nogoji.IsElevated
  Push $0
  Push $1
  Push $2
  Push $3
  StrCpy $3 1
  System::Call 'kernel32::GetCurrentProcess() p .r0'
  System::Call 'advapi32::OpenProcessToken(p r0, i ${NOGOJI_TOKEN_QUERY}, *p .r1) i .r2'
  ${If} $2 <> 0
    ; The returned length goes to $3 (reset just below), so it can never be
    ; read as the call's result in $2.
    System::Call 'advapi32::GetTokenInformation(p r1, i ${NOGOJI_TOKEN_ELEVATION_CLASS}, *i .r0, i 4, *i .r3) i .r2'
    StrCpy $3 1
    ${If} $2 <> 0
    ${AndIf} $0 = 0
      StrCpy $3 0
    ${EndIf}
    System::Call 'kernel32::CloseHandle(p r1)'
  ${EndIf}
  ; nogoji: elevation result is in $3
  ; Stack: old $0, old $1, old $2, old $3. Leave only the result.
  Exch $3 ; $3 restored, result on top
  Exch
  Pop $2
  Exch
  Pop $1
  Exch
  Pop $0
FunctionEnd

; Pushes 1 when $INSTDIR is the path on the stack or inside it (compared
; as text, case ignored), else 0. A hand-picked install folder may sit inside
; a data folder; that tree is then not walked, and POSTUNINSTALL lists it as
; left over. Another spelling of the same folder (a short 8.3 name, a link)
; is not recognised. A trailing "\" on the path is ignored.
Function un.nogoji.HoldsInstDir
  Exch $0 ; path
  Push $1
  Push $2
  ${Do}
    StrCpy $2 $0 1 -1
    ${If} $2 != "\"
      ${Break}
    ${EndIf}
    StrCpy $0 $0 -1
  ${Loop}
  StrLen $1 $0
  StrCpy $2 $INSTDIR $1
  ${If} $2 == $0 ; LogicLib == ignores case
    StrCpy $2 $INSTDIR 1 $1 ; the character after the prefix
    ${If} $2 == ""
    ${OrIf} $2 == "\"
      StrCpy $0 1
    ${Else}
      StrCpy $0 0
    ${EndIf}
  ${Else}
    StrCpy $0 0
  ${EndIf}
  Pop $2
  Pop $1
  Exch $0
FunctionEnd

; Removes the tree at the path on the stack (see RemoveTreeNoFollow) only
; when the path is on a local fixed drive and does not hold the install
; folder.
Function un.nogoji.RemoveDriveTree
  Exch $0
  Push $1
  Push $0
  Call un.nogoji.IsFixedDrivePath
  Pop $1
  ${If} $1 = 1
    Push $0
    Call un.nogoji.HoldsInstDir
    Pop $1
    ${If} $1 = 0
      Push $0
      Call un.nogoji.RemoveTreeNoFollow
    ${EndIf}
  ${EndIf}
  Pop $1
  Pop $0
FunctionEnd

; Removes a WebView2 data folder (path on the stack) like RemoveDriveTree,
; and once more after half a second when it is still there: right after
; nogoji is closed, msedgewebview2.exe may still hold some of its files.
; This only narrows that window; whatever is still left is listed by
; POSTUNINSTALL.
Function un.nogoji.RemoveWebView2Tree
  Exch $0
  Push $0
  Call un.nogoji.RemoveDriveTree
  ${If} ${FileExists} "$0\*"
    Sleep 500
    Push $0
    Call un.nogoji.RemoveDriveTree
  ${EndIf}
  Pop $0
FunctionEnd

; Adds `path` to the list in $0 when that folder is still there.
!macro NOGOJI_ADD_IF_LEFT path
  ${If} ${FileExists} "${path}\*"
    StrCpy $0 "$0$\r$\n${path}"
  ${EndIf}
!macroend

; ---------------------------------------------------------------------------
; The app data deletion.
;
; When 「アプリケーションデータを削除する」 was checked (and not on /UPDATE), the
; hook takes over the template's whole "delete app data" block: PREUNINSTALL
; clears $DeleteAppDataCheckboxState, so the template skips that block, and
; POSTUNINSTALL does its registry cleanup and the folder deletion instead.
; The template's block removes $APPDATA\${BUNDLEID} and
; $LOCALAPPDATA\${BUNDLEID} (WebView2 data) with `RmDir /r`, which follows
; junctions, also on whatever the hook's walk left on purpose.
;
; PREUNINSTALL runs first in the template's "Uninstall" section, after the
; confirm page has set $DeleteAppDataCheckboxState. It only decides and
; checks that nogoji is closed; all deletion happens in POSTUNINSTALL.
;
; An elevated uninstaller deletes no app data and keeps the registry entries:
; with admin rights, a link planted by a normal-rights program during the
; walk would reach files the user cannot delete, and $APPDATA and HKCU may
; belong to another account. The kept install location
; (Software\nogoji\nogoji) may make the next install default to the old
; folder; that is accepted.
;
; Otherwise the template's app-running check runs first, as it would before
; its own deletion: when nogoji is running and is not closed, the uninstall
; stops there and nothing is deleted. The check is the template's macro; it
; tells its two uses apart by ${__LINE__}, so it relies on them being on
; different lines of installer.nsi.

!macro NSIS_HOOK_PREUNINSTALL
  StrCpy $NogojiDeleteAppData 0
  ${If} $DeleteAppDataCheckboxState = 1
  ${AndIf} $UpdateMode <> 1
    StrCpy $DeleteAppDataCheckboxState 0
    Push $0
    Call un.nogoji.IsElevated
    Pop $0
    ${If} $0 = 1
      DetailPrint "管理者として実行されたため、設定とモデルは残しました。通常の権限でアンインストールすると削除できます。"
      MessageBox MB_ICONINFORMATION|MB_OK "管理者として実行されたため、設定とモデルは残しました。通常の権限でアンインストールすると削除できます。" /SD IDOK
    ${Else}
      StrCpy $NogojiDeleteAppData 1
    ${EndIf}
    Pop $0
  ${EndIf}

  ${If} $NogojiDeleteAppData = 1
    !insertmacro CheckIfAppIsRunning "$INSTDIR\${MAINBINARYNAME}.exe" "${PRODUCTNAME}"
  ${EndIf}
!macroend

; Runs at the end of the template's "Uninstall" section, which has already
; deleted the HKCU Run value "nogoji" (except on /UPDATE).

!macro NSIS_HOOK_POSTUNINSTALL
  ; SetShellVarContext current and the SHCTX lines below assume a per-user
  ; install. Checked here, not at the top: this file is included before the
  ; template defines INSTALLMODE.
  !if "${INSTALLMODE}" != "currentUser"
    !error "installer-hooks.nsh assumes installMode currentUser"
  !endif

  ; Task Manager's enabled/disabled mark for the Run value. Kept on /UPDATE,
  ; like the template keeps the Run value itself: deleting only the mark
  ; would turn a startup item the user disabled back on.
  ${If} $UpdateMode <> 1
    DeleteRegValue HKCU "${NOGOJI_STARTUP_APPROVED_KEY}" "${NOGOJI_RUN_VALUE}"
  ${EndIf}

  ${If} $NogojiDeleteAppData = 1
    SetShellVarContext current
    ; The template's registry cleanup from its "delete app data" block,
    ; unchanged: the install location and the installer language.
    DeleteRegKey SHCTX "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty SHCTX "${MANUKEY}"
    DeleteRegValue HKCU "${MANUPRODUCTKEY}" "Installer Language"
    DeleteRegKey /ifempty HKCU "${MANUPRODUCTKEY}"
    DeleteRegKey /ifempty HKCU "${MANUKEY}"

    ; WebView2's data. Deleted here, after every step that can stop the
    ; uninstall, so a stopped uninstall never leaves it half deleted; being
    ; last also gives msedgewebview2.exe a little more time to let go of its
    ; files (see RemoveWebView2Tree). Files it still holds are listed below.
    Push "$APPDATA\${BUNDLEID}"
    Call un.nogoji.RemoveWebView2Tree
    Push "$LOCALAPPDATA\${BUNDLEID}"
    Call un.nogoji.RemoveWebView2Tree

    ; Settings, user words and the default models folder.
    Push "${NOGOJI_ROAMING_DIR}"
    Call un.nogoji.RemoveDriveTree
    Push $0
    Push $LOCALAPPDATA
    Call un.nogoji.IsFixedDrivePath
    Pop $0
    ${If} $0 = 1
      Call un.nogoji.RemoveModels
    ${EndIf}

    ; Tell the user which folders are still there (skipped path, long path,
    ; a name ending in "." or " ", a cloud placeholder, a locked file...), so
    ; they know their settings, user words or models were kept.
    StrCpy $0 ""
    !insertmacro NOGOJI_ADD_IF_LEFT "${NOGOJI_ROAMING_DIR}"
    !insertmacro NOGOJI_ADD_IF_LEFT "${NOGOJI_MODELS_DIR}"
    !insertmacro NOGOJI_ADD_IF_LEFT "$APPDATA\${BUNDLEID}"
    !insertmacro NOGOJI_ADD_IF_LEFT "$LOCALAPPDATA\${BUNDLEID}"
    ${If} $0 != ""
      DetailPrint "削除できなかったフォルダが残っています:$0"
      MessageBox MB_ICONEXCLAMATION|MB_OK "次のフォルダは削除できなかったため、残っています。設定、ユーザー単語、モデルが入っている場合があります。必要なら手で削除してください。$\r$\n$0" /SD IDOK
    ${EndIf}
    Pop $0
  ${EndIf}
!macroend
