; Перед удалением программы вернуть значкам рабочего стола прежний вид.
; При автообновлении ($UpdateMode) не трогаем: стиль должен остаться.
!macro NSIS_HOOK_PREUNINSTALL
  ${If} $UpdateMode <> 1
    ExecWait '"$INSTDIR\vitrum.exe" --icons-uninstall'
  ${EndIf}
!macroend
