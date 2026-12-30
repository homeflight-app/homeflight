; NSIS hooks: the uninstaller removes the Explorer "Send to" shortcuts that point at this app, the
; autostart entry and the keys of its notifications. The app's home (%APPDATA%\app.homeflight.desktop) is removed only by
; Tauri's own "Also remove my Homeflight data" checkbox, unticked by default, and with it the key
; that reads them, which the Credential Manager holds.

!include LogicLib.nsh

Var HomeflightSendToHandle
Var HomeflightSendToName
Var HomeflightShortcutMatches

; Deletes shortcut when its target is the installed executable.
!macro homeflight_remove_shortcut shortcut exe
  !insertmacro IsShortcutTarget "${shortcut}" "${exe}"
  Pop $HomeflightShortcutMatches
  ${If} $HomeflightShortcutMatches = 1
    Delete "${shortcut}"
  ${EndIf}
!macroend

; The address a click on a notification opens (src/notices/link.rs).
!macro NSIS_HOOK_POSTINSTALL
  WriteRegStr HKCU "Software\Classes\homeflight-notice" "" "URL:Homeflight"
  WriteRegStr HKCU "Software\Classes\homeflight-notice" "URL Protocol" ""
  WriteRegStr HKCU "Software\Classes\homeflight-notice\shell\open\command" "" '"$INSTDIR\${MAINBINARYNAME}.exe" "%1"'
!macroend

!macro NSIS_HOOK_POSTUNINSTALL
  ; Updates keep the shortcuts and the user's autostart choice.
  ${If} $UpdateMode <> 1
    ; Without its mark an app installed again turns "Start with the computer" on again, as on Linux. The
    ; installer of an older version uninstalls this one first, unless it is told not to.
    ReadRegStr $HomeflightSendToName HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
    ${If} $HomeflightSendToName != ""
      Delete "$APPDATA\app.homeflight.desktop\autostart-set"
    ${EndIf}
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Run" "${PRODUCTNAME}"
    DeleteRegValue HKCU "Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run" "${PRODUCTNAME}"
    !insertmacro homeflight_remove_shortcut "$SENDTO\Homeflight.lnk" "$INSTDIR\${MAINBINARYNAME}.exe"
    FindFirst $HomeflightSendToHandle $HomeflightSendToName "$SENDTO\Homeflight - *.lnk"
    ${If} $HomeflightSendToHandle != ""
      ${Do}
        ${If} $HomeflightSendToName == ""
          ${ExitDo}
        ${EndIf}
        !insertmacro homeflight_remove_shortcut "$SENDTO\$HomeflightSendToName" "$INSTDIR\${MAINBINARYNAME}.exe"
        FindNext $HomeflightSendToHandle $HomeflightSendToName
      ${Loop}
      FindClose $HomeflightSendToHandle
    ${EndIf}
    ; Only with the data: without their key they cannot be read. The target is keyring's
    ; "user.service" of src/vault.rs, and 1 is CRED_TYPE_GENERIC.
    ${If} $DeleteAppDataCheckboxState = 1
      System::Call 'advapi32::CredDeleteW(w "master.app.homeflight.desktop", i 1, i 0)'
      System::Call 'advapi32::CredDeleteW(w "damaged.app.homeflight.desktop", i 1, i 0)'
    ${EndIf}
    DeleteRegKey HKCU "Software\Classes\homeflight-notice"
    ; What Windows keeps of the notifications, under the app's identifier.
    DeleteRegKey HKCU "Software\Classes\AppUserModelId\app.homeflight.desktop"
    DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Notifications\Settings\app.homeflight.desktop"
  ${EndIf}
!macroend
