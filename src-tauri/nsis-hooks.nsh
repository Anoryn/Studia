; Studia NSIS 安装钩子
; Windows 上旧版本的后端 server.exe 可能仍在运行并锁住安装目录里的文件，
; 覆盖安装前先结束它，避免出现「无法打开要写入的文件 server.exe」。

!macro NSIS_HOOK_PREINSTALL
  DetailPrint "Stopping Studia background processes..."
  nsExec::Exec 'taskkill /F /IM server.exe'
  Pop $0
  nsExec::Exec 'taskkill /F /IM Studia.exe'
  Pop $0
  Sleep 350
!macroend

!macro NSIS_HOOK_POSTINSTALL
!macroend