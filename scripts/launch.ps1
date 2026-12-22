# Studia 一键启动 / 停止脚本
#
# 启动顺序：模型服务（聊天 9931 / 嵌入 9932 / 重排 9933）→ 后端 3001 → 桌面应用。
# 已经在运行的端口直接复用，不会重复拉起；本脚本拉起的进程 PID 记录在 logs\launcher-pids.json。
#
# 用法：
#   .\scripts\launch.ps1            一键启动全部并打开桌面应用
#   .\scripts\launch.ps1 -NoApp     只启动模型服务和后端（不开桌面窗口）
#   .\scripts\launch.ps1 -Status    查看各服务当前状态
#   .\scripts\launch.ps1 -Stop      停止本脚本启动过的一切（不会动你自己开的 9931 LlamaApp）
#
# 可用环境变量覆盖默认值：
#   STUDIA_MODELS_DIR   模型根目录（默认 E:\AIModels）
#   STUDIA_LLAMA_EXE    llama.cpp 可执行文件（默认 WindowsApps\llama.exe）
#   CHAT_MODEL_PATH / EMBED_MODEL_PATH / RERANK_MODEL_PATH
#   STUDIA_CHAT_PORT / STUDIA_EMBED_PORT / STUDIA_RERANK_PORT

param(
    [switch]$Stop,
    [switch]$Status,
    [switch]$NoApp,
    [switch]$NoModels,
    [switch]$KeepTarget,
    [int]$TimeoutSeconds = 150
)

$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }

$Root = Split-Path -Parent $PSScriptRoot
$LogDir = Join-Path $Root 'logs'
$PidFile = Join-Path $LogDir 'launcher-pids.json'
New-Item -ItemType Directory -Path $LogDir -Force | Out-Null

# ---------------- 配置 ----------------
$ModelsDir = if ($env:STUDIA_MODELS_DIR) { $env:STUDIA_MODELS_DIR } else { 'E:\AIModels' }
$ChatPort = if ($env:STUDIA_CHAT_PORT) { [int]$env:STUDIA_CHAT_PORT } else { 9931 }
$EmbedPort = if ($env:STUDIA_EMBED_PORT) { [int]$env:STUDIA_EMBED_PORT } else { 9932 }
$RerankPort = if ($env:STUDIA_RERANK_PORT) { [int]$env:STUDIA_RERANK_PORT } else { 9933 }
$BackendPort = 3001

$ChatAlias = if ($env:CHAT_MODEL) { $env:CHAT_MODEL } else { 'google/gemma-4-12B-it-qat-q4_0-gguf:Q4_0' }
$EmbedModelName = if ($env:EMBED_MODEL) { $env:EMBED_MODEL } else { 'bge-m3' }
$RerankModelName = if ($env:RERANK_MODEL) { $env:RERANK_MODEL } else { 'bge-reranker-v2-m3' }

$ChatModelPath = if ($env:CHAT_MODEL_PATH) { $env:CHAT_MODEL_PATH } else { Join-Path $ModelsDir 'Gemma-4-12B\gemma-4-12b-it-qat-q4_0.gguf' }
$ChatMmprojPath = Join-Path (Split-Path -Parent $ChatModelPath) 'mmproj-gemma-4-12b-it-qat-q4_0.gguf'
$EmbedModelPath = if ($env:EMBED_MODEL_PATH) { $env:EMBED_MODEL_PATH } else { Join-Path $ModelsDir 'bge-m3\bge-m3-Q8_0.gguf' }
$RerankModelPath = if ($env:RERANK_MODEL_PATH) { $env:RERANK_MODEL_PATH } else { Join-Path $ModelsDir 'bge-reranker-v2-m3\bge-reranker-v2-m3-Q8_0.gguf' }

# ---------------- 记录 PID ----------------
$pids = @{}
if (Test-Path -LiteralPath $PidFile) {
    try {
        $raw = Get-Content -Raw -LiteralPath $PidFile | ConvertFrom-Json
        foreach ($prop in $raw.PSObject.Properties) {
            if ($prop.Value -is [int] -or $prop.Value -is [long]) { $pids[$prop.Name] = [int]$prop.Value }
        }
    } catch { $pids = @{} }
}

function Save-Pids {
    try {
        ($pids | ConvertTo-Json -Depth 3) | Set-Content -LiteralPath $PidFile -Encoding UTF8
    } catch { }
}

# ---------------- 基础工具 ----------------
function Test-Port([int]$Port) {
    $client = New-Object System.Net.Sockets.TcpClient
    try {
        $iar = $client.BeginConnect('127.0.0.1', $Port, $null, $null)
        if (-not $iar.AsyncWaitHandle.WaitOne(300)) { return $false }
        $client.EndConnect($iar)
        return $true
    } catch { return $false } finally { try { $client.Close() } catch { } }
}

function Get-HttpStatus([string]$Url, [int]$TimeoutSec = 2) {
    try {
        $resp = Invoke-WebRequest -Uri $Url -TimeoutSec $TimeoutSec -UseBasicParsing -ErrorAction Stop
        return [int]$resp.StatusCode
    } catch { return 0 }
}

function Wait-Http200([string]$Name, [string]$HealthUrl, [int]$Seconds) {
    $sw = [System.Diagnostics.Stopwatch]::StartNew()
    while ($sw.Elapsed.TotalSeconds -lt $Seconds) {
        if ((Get-HttpStatus $HealthUrl 2) -eq 200) {
            Write-Host ("  [就绪] {0}（{1:N1}s）" -f $Name, $sw.Elapsed.TotalSeconds)
            return $true
        }
        Start-Sleep -Milliseconds 500
    }
    Write-Host ("  [超时] {0} 在 {1}s 内未就绪，请查看 logs\{2}*.log" -f $Name, $Seconds, $Name) -ForegroundColor Yellow
    return $false
}

function Resolve-LlamaExe {
    $candidates = @()
    if ($env:STUDIA_LLAMA_EXE) { $candidates += $env:STUDIA_LLAMA_EXE }
    if ($env:LOCALAPPDATA) { $candidates += (Join-Path $env:LOCALAPPDATA 'Microsoft\WindowsApps\llama.exe') }
    foreach ($name in @('llama-server.exe', 'llama-server', 'llama.exe', 'llama')) {
        $cmd = Get-Command $name -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($cmd -and $cmd.Source) { $candidates += $cmd.Source }
    }
    foreach ($c in $candidates) {
        if ($c -and (Test-Path -LiteralPath $c)) { return $c }
    }
    return $null
}

function Quote-Arg([string]$Value) {
    if ($Value -match '[\s"]') { return '"' + ($Value -replace '"', '\"') + '"' }
    return $Value
}

function Start-HiddenProcess([string]$FilePath, [string[]]$Arguments, [string]$Name) {
    $argLine = ($Arguments | ForEach-Object { Quote-Arg $_ }) -join ' '
    $out = Join-Path $LogDir ($Name + '.out.log')
    $err = Join-Path $LogDir ($Name + '.err.log')
    return Start-Process -FilePath $FilePath -ArgumentList $argLine -WindowStyle Hidden -PassThru -RedirectStandardOutput $out -RedirectStandardError $err
}

function Stop-Tree([int]$ProcessId) {
    try {
        & taskkill /PID $ProcessId /T /F *> $null
    } catch { }
    $proc = Get-Process -Id $ProcessId -ErrorAction SilentlyContinue
    if ($proc) { Stop-Process -Id $ProcessId -Force -ErrorAction SilentlyContinue }
}

function Start-LlamaIfNeeded {
    param(
        [string]$Key,
        [string]$Title,
        [int]$Port,
        [string]$ModelPath,
        [string[]]$ExtraArgs,
        [string]$Alias,
        [int]$CtxSize = 8192,
        [int]$Parallel = 1
    )
    if (Test-Port $Port) {
        Write-Host ("  [复用] {0} 已在端口 {1} 运行" -f $Title, $Port)
        return $true
    }
    if (-not (Test-Path -LiteralPath $ModelPath)) {
        Write-Host ("  [缺失] {0} 模型文件不存在：{1}" -f $Title, $ModelPath) -ForegroundColor Yellow
        return $false
    }
    $llama = Resolve-LlamaExe
    if (-not $llama) {
        Write-Host ("  [缺失] 未找到 llama.cpp 可执行文件，可用环境变量 STUDIA_LLAMA_EXE 指定") -ForegroundColor Yellow
        return $false
    }

    # 每个模型按自己的任务定上下文与槽位：桌面端基本是单请求串行，--parallel 1 避免为多余槽位分配 KV 缓存。
    $args = @('serve', '--model', $ModelPath, '--alias', $Alias, '--host', '127.0.0.1', '--port', "$Port", '-c', "$CtxSize", '--parallel', "$Parallel", '-ngl', '99') + $ExtraArgs
    $proc = Start-HiddenProcess -FilePath $llama -Arguments $args -Name $Key
    $pids[$Key] = [int]$proc.Id
    Save-Pids
    Write-Host ("  [启动] {0} pid={1} 端口={2}" -f $Title, $proc.Id, $Port)
    return $true
}

function Find-ServerExe {
    $binary = Join-Path $Root 'bin\server.exe'
    $release = Join-Path $Root 'target\release\server.exe'
    $debug = Join-Path $Root 'target\debug\server.exe'
    if (Test-Path -LiteralPath $binary) { return $binary }
    if (Test-Path -LiteralPath $release) { return $release }
    if (Test-Path -LiteralPath $debug) { return $debug }
    return $null
}

function Find-AppExe {
    $binary = Join-Path $Root 'bin\Studia.exe'
    $release = Join-Path $Root 'target\release\studia.exe'
    $debug = Join-Path $Root 'target\debug\studia.exe'
    if (Test-Path -LiteralPath $binary) { return $binary }
    if (Test-Path -LiteralPath $release) { return $release }
    if (Test-Path -LiteralPath $debug) { return $debug }
    return $null
}

# 清理 target/ 编译缓存（构建产物已放在 bin/，删除 target 不影响运行）。
function Clear-TargetCache([string]$Reason) {
    $target = Join-Path $Root 'target'
    if (-not (Test-Path -LiteralPath $target)) { return }
    $size = 0
    try { $size = (Get-ChildItem -LiteralPath $target -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum } catch { }
    try {
        Remove-Item -LiteralPath $target -Recurse -Force -ErrorAction Stop
        Write-Host ("  [清理] 已删除 target/（{0}，释放 {1:N2} GB）" -f $Reason, ($size / 1GB))
    } catch {
        Write-Host ("  [提示] target/ 暂时无法清理（可能有进程占用）：{0}" -f $_.Exception.Message) -ForegroundColor Yellow
    }
}

function Show-Status {
    Write-Host '== Studia 服务状态 =='
    $rows = @(
        @{ Name = '聊天模型 (Gemma)'; Port = $ChatPort; Url = "http://127.0.0.1:$ChatPort/v1/models" },
        @{ Name = '嵌入模型 (bge-m3)'; Port = $EmbedPort; Url = "http://127.0.0.1:$EmbedPort/v1/models" },
        @{ Name = '重排模型 (bge-reranker)'; Port = $RerankPort; Url = "http://127.0.0.1:$RerankPort/v1/models" },
        @{ Name = '后端 (Studia server)'; Port = $BackendPort; Url = "http://127.0.0.1:$BackendPort/health" }
    )
    foreach ($row in $rows) {
        $up = (Get-HttpStatus $row.Url 2) -eq 200
        $portOpen = Test-Port $row.Port
        if ($up) { $state = '就绪'; $color = 'Green' }
        elseif ($portOpen) { $state = '端口已监听（模型可能仍在加载）'; $color = 'Yellow' }
        else { $state = '未运行'; $color = 'DarkGray' }
        Write-Host ("  {0,-28} 端口 {1}  {2}" -f $row.Name, $row.Port, $state) -ForegroundColor $color
    }
    if ((Get-HttpStatus "http://127.0.0.1:$BackendPort/api/services/status" 3) -eq 200) {
        try {
            $s = Invoke-RestMethod -Uri "http://127.0.0.1:$BackendPort/api/services/status" -TimeoutSec 4
            Write-Host ("  后端识别：chat={0} embed={1} rerank={2}" -f $s.chat.reachable, $s.embed.reachable, $s.rerank.reachable)
        } catch { }
    }
}

# ---------------- -Stop ----------------
if ($Stop) {
    Write-Host '== 停止 Studia 相关进程 =='
    $appKeys = @('app', 'web', 'server', 'chat', 'embed', 'rerank')
    foreach ($key in $appKeys) {
        if ($pids.ContainsKey($key)) {
            $procId = [int]$pids[$key]
            $proc = Get-Process -Id $procId -ErrorAction SilentlyContinue
            if ($proc) {
                Stop-Tree -ProcessId $procId
                Write-Host ("  已停止 {0}（pid={1}，{2}）" -f $key, $procId, $proc.ProcessName)
            }
            $pids.Remove($key)
        }
    }
    # 兜底：3001 上如果还有本项目目录下启动的 server.exe（例如桌面壳退出后残留），一并停掉
    try {
        $conn = Get-NetTCPConnection -LocalPort $BackendPort -State Listen -ErrorAction SilentlyContinue | Select-Object -First 1
        if ($conn) {
            $procInfo = Get-CimInstance Win32_Process -Filter ("ProcessId=" + $conn.OwningProcess)
            if ($procInfo -and $procInfo.ExecutablePath -and $procInfo.ExecutablePath.StartsWith($Root, [System.StringComparison]::OrdinalIgnoreCase)) {
                Stop-Process -Id $conn.OwningProcess -Force -ErrorAction SilentlyContinue
                Write-Host ("  已停止残留后端 pid=" + $conn.OwningProcess)
            } else {
                Write-Host ("  端口 {0} 被其他程序占用（pid={1}），未处理" -f $BackendPort, $conn.OwningProcess) -ForegroundColor Yellow
            }
        }
    } catch { }
    Save-Pids
    if (-not $KeepTarget) { Clear-TargetCache '关闭时' }
    Write-Host '完成。你自己手动启动的 9931（LlamaApp）未被触碰。'
    exit 0
}

# ---------------- -Status ----------------
if ($Status) {
    Show-Status
    exit 0
}

# ---------------- 启动流程 ----------------
Write-Host '=============================================='
Write-Host '  Studia 一键启动'
Write-Host '=============================================='

# 0) 打开时清理 target/ 编译缓存（运行用的是 bin\ 下的 release 程序，不依赖 target）
if (-not $KeepTarget) { Clear-TargetCache '打开时' }

# 1) 模型服务
if (-not $NoModels) {
    Write-Host '[1/3] 模型服务'
    $ok = $true

    $chatArgs = @('--jinja', '--reasoning-budget', '0')
    if (Test-Path -LiteralPath $ChatMmprojPath) { $chatArgs += @('--mmproj', $ChatMmprojPath) }
    $ok = (Start-LlamaIfNeeded -Key 'chat' -Title '聊天模型' -Port $ChatPort -ModelPath $ChatModelPath -ExtraArgs $chatArgs -Alias $ChatAlias -CtxSize 8192 -Parallel 1) -and $ok
    # 嵌入模型：物理 batch 提到 2048（切片最长 400 字），ctx 4096 + 单槽已足够放下查询与切片。
    $embedArgs = @('-b', '2048', '-ub', '2048', '--embedding', '--pooling', 'cls')
    $ok = (Start-LlamaIfNeeded -Key 'embed' -Title '嵌入模型' -Port $EmbedPort -ModelPath $EmbedModelPath -ExtraArgs $embedArgs -Alias $EmbedModelName -CtxSize 4096 -Parallel 1) -and $ok
    # 重排模型：只需 query + 候选切片，ctx 4096 + 单槽即可，不占多余显存。
    $rerankArgs = @('--reranking')
    $ok = (Start-LlamaIfNeeded -Key 'rerank' -Title '重排模型' -Port $RerankPort -ModelPath $RerankModelPath -ExtraArgs $rerankArgs -Alias $RerankModelName -CtxSize 4096 -Parallel 1) -and $ok

    if (-not $ok) {
        Write-Host '部分模型服务无法启动（模型文件或 llama 可执行文件缺失）。' -ForegroundColor Yellow
        Write-Host '可设置 STUDIA_MODELS_DIR / STUDIA_LLAMA_EXE 后重试；后端仍会继续启动。' -ForegroundColor Yellow
    }

    Write-Host '  等待模型加载（首次约 10–60 秒）…'
    [void](Wait-Http200 -Name 'chat' -HealthUrl "http://127.0.0.1:$ChatPort/v1/models" -Seconds $TimeoutSeconds)
    [void](Wait-Http200 -Name 'embed' -HealthUrl "http://127.0.0.1:$EmbedPort/v1/models" -Seconds $TimeoutSeconds)
    [void](Wait-Http200 -Name 'rerank' -HealthUrl "http://127.0.0.1:$RerankPort/v1/models" -Seconds $TimeoutSeconds)
} else {
    Write-Host '[1/3] 模型服务（-NoModels，跳过）'
}

# 2) 后端
Write-Host '[2/3] 后端服务 (127.0.0.1:3001)'
if (Test-Port $BackendPort) {
    Write-Host '  [复用] 3001 端口已有服务在运行'
} else {
    $serverExe = Find-ServerExe
    if (-not $serverExe -and -not (Find-AppExe)) {
        Write-Host '  [构建] 未找到构建产物（bin\ 或 target\），正在执行一键构建 …'
        & (Join-Path $PSScriptRoot 'build.ps1') -KeepTarget
        $serverExe = Find-ServerExe
    }
    if (-not $serverExe) {
        Write-Host '  [失败] 找不到 server.exe，无法启动后端' -ForegroundColor Red
        exit 1
    }

    # 让后端始终使用同一份数据目录（单个 SQLite 文件）。
    # 注意：不再强制注入 CHAT_BASE_URL / CHAT_MODEL 等模型环境变量——否则会覆盖「设置中心」保存到数据库的
    # 模型/外部 API 配置。后端按「用户显式设置的环境变量 > 数据库保存值 > 内置默认（9931/9932/9933）」读取；
    # launcher 自带的模型服务端口默认就是 9931/9932/9933，与内置默认一致。
    $customPorts = ($ChatPort -ne 9931) -or ($EmbedPort -ne 9932) -or ($RerankPort -ne 9933)
    if ($customPorts -and -not ($env:CHAT_BASE_URL -or $env:EMBED_BASE_URL -or $env:RERANK_BASE_URL)) {
        Write-Host '  [提示] 自定义了 STUDIA_*_PORT：后端默认仍连 9931/9932/9933，请在设置中心把对应服务地址改成自定义端口。' -ForegroundColor Yellow
    }
    if (-not $env:STUDIA_DB_PATH) { $env:STUDIA_DB_PATH = Join-Path $Root 'data\studia.db' }

    $server = Start-HiddenProcess -FilePath $serverExe -Arguments @() -Name 'server'
    $pids['server'] = [int]$server.Id
    Save-Pids
    Write-Host ("  [启动] 后端 pid={0}（{1}）" -f $server.Id, $serverExe)

    if (-not (Wait-Http200 -Name 'backend' -HealthUrl "http://127.0.0.1:$BackendPort/health" -Seconds 30)) {
        Write-Host '  [失败] 后端未能在 30 秒内就绪，请查看 logs\server.err.log' -ForegroundColor Red
        exit 1
    }
}

# 3) 桌面应用
Write-Host '[3/3] 桌面应用'
if ($NoApp) {
    Write-Host '  （-NoApp，跳过打开桌面窗口）'
} else {
    $appExe = Find-AppExe
    if ($appExe) {
        $appDir = Split-Path -Parent $appExe
        # debug 构建（target\debug）使用 Tauri devUrl，需要 Vite 开发服务器（1420）；
        # bin\Studia.exe 与 target\release 都是 release 构建，已内嵌前端静态资源，不需要 Vite。
        if ($appDir -notmatch '\\release$' -and $appDir -notmatch '\\bin$') {
            if ((Get-HttpStatus 'http://localhost:1420' 2) -ne 200) {
                $npm = Get-Command npm -ErrorAction SilentlyContinue
                if ($npm) {
                    if (-not (Test-Path -LiteralPath (Join-Path $Root 'node_modules'))) {
                        Write-Host '  [安装] 缺少 node_modules，正在执行 npm install …'
                        Push-Location $Root
                        try { npm install } finally { Pop-Location }
                    }
                    $web = Start-HiddenProcess -FilePath 'cmd.exe' -Arguments @('/c', 'npm run dev') -Name 'web'
                    $pids['web'] = [int]$web.Id
                    Save-Pids
                    Write-Host ("  [启动] 前端开发服务器 pid={0}（127.0.0.1:1420）" -f $web.Id)
                    [void](Wait-Http200 -Name 'vite' -HealthUrl 'http://localhost:1420' -Seconds 45)
                } else {
                    Write-Host '  [提示] 未找到 npm，debug 版桌面程序需要 Vite；请改用 release 构建或 npm run tauri dev' -ForegroundColor Yellow
                }
            }
        }
        $app = Start-Process -FilePath $appExe -WorkingDirectory $appDir -PassThru
        $pids['app'] = [int]$app.Id
        Save-Pids
        Write-Host ("  [启动] Studia 桌面端 pid={0}（{1}）" -f $app.Id, $appExe)
    } else {
        Write-Host '  [提示] 还没有构建好的 Studia.exe，改用 npm run tauri dev（首次编译较慢）'
        $npm = Get-Command npm -ErrorAction SilentlyContinue
        if (-not $npm) {
            Write-Host '  [失败] 未找到 npm，请先安装 Node.js，或执行 cargo build -p studia 生成桌面程序' -ForegroundColor Red
            exit 1
        }
        if (-not (Test-Path -LiteralPath (Join-Path $Root 'node_modules'))) {
            Write-Host '  [安装] 缺少 node_modules，正在执行 npm install …'
            Push-Location $Root
            try { npm install } finally { Pop-Location }
        }
        $dev = Start-Process -FilePath 'cmd.exe' -ArgumentList '/c', 'npm run tauri dev' -WorkingDirectory $Root -PassThru
        $pids['app'] = [int]$dev.Id
        Save-Pids
        Write-Host '  [启动] npm run tauri dev（新窗口中）'
    }
}

Write-Host ''
Show-Status
Write-Host ''
Write-Host '全部就绪。停止服务请再次双击 Studia.bat 选「2. 停止」（或 .\scripts\launch.ps1 -Stop）。' -ForegroundColor Green
exit 0