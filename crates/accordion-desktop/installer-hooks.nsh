; Steps the Windows installer adds to Tauri's own.

; Before uninstalling, the app removes the browser's proxy setting it made
; (decision 25), if it's still there. It changes nothing else.
!macro NSIS_HOOK_PREUNINSTALL
  ExecWait '"$INSTDIR\Accordion.exe" --remove-browser-setting'
!macroend
