; Studia NSIS 安装钩子
; Windows 上旧版本的后端 server.exe 可能仍在运行并锁住安装目录里的文件，
; 覆盖安装前先结束它，避免出现「无法打开要写入的文件 server.exe」。
;
; 关键：只结束「安装目录内」的 Studia 进程，不能用 taskkill /F /IM 全局误杀
; （机器上可能有别的同名程序或多个 Studia 副本）。用 PowerShell 按可执行路径
; 精确定位 PID，再 taskkill /PID /T /F 连同子进程树一起回收。

!macro NSIS_HOOK_PREINSTALL
  DetailPrint "Stopping Studia processes in $INSTDIR..."

  ; 结束安装目录内的 server.exe / Studia.exe（按 ExecutablePath 精确匹配，含子进程 /T）。
  nsExec::ExecToStack 'powershell.exe -NoProfile -NonInteractive -Command "$$procs = Get-CimInstance Win32_Process | Where-Object { $$_.Name -eq ''server.exe'' -or $$_.Name -eq ''Studia.exe'' } | Where-Object { $$_.ExecutablePath -like ''$INSTDIR*'' }; foreach ($$p in $$procs) { taskkill /PID $$p.ProcessId /T /F >$$null 2>&1 }"'
  Pop $0

  ; 结束安装目录内残留的 llama-server.exe（旧版本更新时由本壳拉起、可能未随主进程回收）。
  nsExec::ExecToStack 'powershell.exe -NoProfile -NonInteractive -Command "$$procs = Get-CimInstance Win32_Process | Where-Object { $$_.Name -like ''*llama*server*.exe'' -or $$_.Name -eq ''llama-server.exe'' } | Where-Object { $$_.CommandLine -like ''*$INSTDIR*'' -or $$_.ExecutablePath -like ''$INSTDIR*'' }; foreach ($$p in $$procs) { taskkill /PID $$p.ProcessId /T /F >$$null 2>&1 }"'
  Pop $0

  Sleep 350
!macroend

!macro NSIS_HOOK_POSTINSTALL
!macroend
