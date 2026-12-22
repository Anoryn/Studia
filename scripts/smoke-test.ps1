# Studia 后端冒烟测试（只调用 HTTP 接口，不修改源码）
# 用法：先启动后端（cargo run -p server 或 target\debug\server.exe），再执行本脚本。
param(
    [string]$Base = "http://127.0.0.1:3001",
    [switch]$SkipAi
)

$ErrorActionPreference = "Stop"
$script:Failures = 0

function Step($name, [scriptblock]$body) {
    try {
        $result = & $body
        Write-Host "[PASS] $name" -ForegroundColor Green
        return $result
    } catch {
        $script:Failures++
        Write-Host "[FAIL] $name -> $($_.Exception.Message)" -ForegroundColor Red
        return $null
    }
}

function Invoke-Json($method, $path, $body, $token) {
    $headers = @{}
    if ($token) { $headers["Authorization"] = "Bearer $token" }
    $params = @{ Method = $method; Uri = "$Base$path"; Headers = $headers; TimeoutSec = 300 }
    if ($null -ne $body) {
        $params["ContentType"] = "application/json; charset=utf-8"
        $params["Body"] = [System.Text.Encoding]::UTF8.GetBytes(($body | ConvertTo-Json -Depth 10 -Compress))
    }
    return Invoke-RestMethod @params
}

Write-Host "== Studia smoke test @ $Base =="

$health = Step "GET /health" { Invoke-Json GET "/health" }
if ($health) { Write-Host ("   models: chat={0} embed={1} rerank={2} chunks={3}" -f $health.model, $health.embed_model, $health.rerank_model, $health.chunk_count) }

$services = Step "GET /api/services/status" { Invoke-Json GET "/api/services/status" }
if ($services) {
    foreach ($name in "chat", "embed", "rerank") {
        $s = $services.$name
        Write-Host ("   {0}: reachable={1} model={2} found={3}" -f $name, $s.reachable, $s.model, $s.model_found)
    }
}

$suffix = Get-Random -Minimum 100000 -Maximum 999999
$username = "smoke_$suffix"
$password = "smoke-pass-123"

$auth = Step "POST /api/auth/register" {
    Invoke-Json POST "/api/auth/register" @{ username = $username; password = $password; nickname = "冒烟测试" }
}
if (-not $auth) { Write-Host "注册失败，后续跳过"; exit 1 }
$token = $auth.token
Write-Host ("   userId={0} token_len={1}" -f $auth.user.userId, $token.Length)

Step "POST /api/auth/login" {
    Invoke-Json POST "/api/auth/login" @{ username = $username; password = $password } | Out-Null
} | Out-Null

Step "GET /api/user/info" { Invoke-Json GET "/api/user/info" $null $token | Out-Null } | Out-Null

$today = Get-Date
$start = $today.ToString("yyyy-MM-dd")
$end = $today.AddDays(6).ToString("yyyy-MM-dd")

$plan = Step "POST /api/plan/create" {
    Invoke-Json POST "/api/plan/create" @{
        name = "冒烟测试计划"
        startDate = $start
        endDate = $end
        dailyTasks = "高数 1 小时 + 英语阅读 2 篇"
        knowledgeTags = "导数, 积分"
    } $token
}
$planId = $plan.id

Step "GET /api/checkin/today" { Invoke-Json GET "/api/checkin/today" $null $token | Out-Null } | Out-Null

Step "POST /api/task/create" {
    Invoke-Json POST "/api/task/create" @{ planId = $planId; title = "刷 20 道导数题"; taskDate = $start; sortOrder = 1 } $token | Out-Null
} | Out-Null

Step "GET /api/task/list" { Invoke-Json GET "/api/task/list?planId=$planId" $null $token | Out-Null } | Out-Null

Step "POST /api/checkin/submit" {
    Invoke-Json POST "/api/checkin/submit" @{
        planId = $planId
        status = "completed"
        studyDuration = 90
        weakPoints = "导数, 极限"
        remark = "冒烟测试打卡"
    } $token | Out-Null
} | Out-Null

Step "POST /api/checkin/submit（覆盖更新）" {
    Invoke-Json POST "/api/checkin/submit" @{
        planId = $planId
        status = "completed"
        studyDuration = 120
        weakPoints = "导数, 积分"
        remark = "覆盖更新"
    } $token | Out-Null
} | Out-Null

$weak = Step "GET /api/data/weak-point（导数=1 极限=0 积分=1）" {
    Invoke-Json GET "/api/data/weak-point" $null $token
}
if ($weak) {
    $weak.items | ForEach-Object { Write-Host ("   weak: {0} freq={1} level={2}" -f $_.name, $_.frequency, $_.level) }
}

$dash = Step "GET /api/data/dashboard" { Invoke-Json GET "/api/data/dashboard" $null $token }
if ($dash) { Write-Host ("   dashboard: todo={0} completed={1} overdue={2} warning={3}" -f $dash.todoToday, $dash.completedToday, $dash.overdueTasks, $dash.warningCount) }

$prog = Step "GET /api/data/progress/{planId}" { Invoke-Json GET "/api/data/progress/$planId" $null $token }
if ($prog) { Write-Host ("   progress: theoretical={0}% actual={1}% days={2}" -f $prog.theoreticalProgress, $prog.actualProgress, $prog.totalDays) }

Step "GET /api/checkin/history" { Invoke-Json GET "/api/checkin/history" $null $token | Out-Null } | Out-Null
Step "GET /api/message/list" { Invoke-Json GET "/api/message/list" $null $token | Out-Null } | Out-Null

if (-not $SkipAi) {
    $chat = Step "POST /api/ai/chat/send（AI 答疑，先查知识库）" {
        Invoke-Json POST "/api/ai/chat/send" @{ content = "什么是导数？请用两句话解释。"; knowledgePoint = "导数" } $token
    }
    if ($chat) {
        Write-Host ("   grounded={0} citations={1} answer_chars={2}" -f $chat.grounded, $chat.assistant.citations.Count, $chat.assistant.content.Length)
    }

    $diagnosis = Step "POST /api/ai/diagnosis/create（AI 诊断）" {
        Invoke-Json POST "/api/ai/diagnosis/create" @{ planId = $planId } $token
    }
    if ($diagnosis) { Write-Host ("   diagnosis: {0} chars, title={1}" -f $diagnosis.content.Length, $diagnosis.title) }

    Step "GET /api/ai/chat/history" { Invoke-Json GET "/api/ai/chat/history" $null $token | Out-Null } | Out-Null
    Step "GET /api/ai/diagnosis/history" { Invoke-Json GET "/api/ai/diagnosis/history" $null $token | Out-Null } | Out-Null
}

Step "DELETE /api/plan/delete/{id}" { Invoke-Json DELETE "/api/plan/delete/$planId" $null $token | Out-Null } | Out-Null

if ($script:Failures -eq 0) {
    Write-Host "ALL PASSED" -ForegroundColor Green
    exit 0
} else {
    Write-Host "$($script:Failures) step(s) FAILED" -ForegroundColor Red
    exit 1
}