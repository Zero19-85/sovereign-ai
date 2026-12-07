; Sovereign AI installer hooks (bundle.windows.nsis.installerHooks).
;
; Install: register the "\Sovereign AI" sign-in task (at log on of any user, highest run
; level, starts in the tray). See src-tauri/src/autostart.rs.
; Uninstall: delete it, so nothing is left pointing at a removed exe.

!macro NSIS_HOOK_POSTINSTALL
  ExecWait '"$INSTDIR\${MAINBINARYNAME}.exe" --register-autostart'
!macroend

!macro NSIS_HOOK_PREUNINSTALL
  nsExec::Exec 'schtasks.exe /Delete /TN "Sovereign AI" /F'
  Pop $0
!macroend
