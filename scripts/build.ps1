# Studia 构建脚本：前端 npm build → Rust release（server + studia）→ 复制到 bin/ → 清理 target/
#
# 用法：
#   .\scripts\build.ps1              完整构建，产物放 bin\，完成后删除 target\ 释放空间
#   .\scripts\build.ps1 -KeepTarget  构建后保留 target\（连续开发调试时用）
#   .\scripts\build.ps1 -SkipFrontend  跳过 npm run build（沿用已有 dist\）
#   .\scripts\build.ps1 -ServerOnly    仅重编后端 server.exe（增量编译，保留 target\）

param(
    [switch]$KeepTarget,
    [switch]$SkipFrontend,
    [switch]$ServerOnly
)

$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }

$Root = Split-Path -Parent $PSScriptRoot
$BinDir = Join-Path $Root 'bin'
New-Item -ItemType Directory -Path $BinDir -Force | Out-Null

Write-Host '=============================================='
Write-Host '  Studia 构建'
Write-Host '=============================================='

# 1) 前端
Write-Host '[1/3] 前端构建 (npm run build → dist\)'
if ($ServerOnly) {
    Write-Host '  （-ServerOnly，跳过）'
} elseif ($SkipFrontend) {
    Write-Host '  （-SkipFrontend，跳过）'
    if (-not (Test-Path -LiteralPath (Join-Path $Root 'dist\index.html'))) {
        throw 'dist\index.html 不存在，无法跳过前端构建'
    }
} else {
    $npm = Get-Command npm -ErrorAction SilentlyContinue
    if ($npm) {
        if (-not (Test-Path -LiteralPath (Join-Path $Root 'node_modules'))) {
            Write-Host '  [安装] 缺少 node_modules，正在执行 npm install …'
            Push-Location $Root
            try { npm install } finally { Pop-Location }
        }
        Push-Location $Root
        try { npm run build } finally { Pop-Location }
        if ($LASTEXITCODE -ne 0) {
            throw '前端构建失败'
        }
    } elseif (Test-Path -LiteralPath (Join-Path $Root 'dist\index.html')) {
        Write-Host '  [提示] 未找到 npm，沿用已有 dist\'
    } else {
        throw '未找到 npm 且没有 dist\，无法构建前端'
    }
}

# 2) Rust release
Write-Host '[2/3] Rust release 构建（server + studia，首次编译需要几分钟）'
Push-Location $Root
try {
    # 2.1 先编后端 server（安装包的 sidecar 需要它先存在）
    cargo build --release -p server --offline
    if ($LASTEXITCODE -ne 0) {
        Write-Host '  [提示] 离线构建失败，改为联网构建 …'
        cargo build --release -p server
    }
    if ($LASTEXITCODE -ne 0) { throw 'server release 构建失败' }

    # sidecar：src-tauri\binaries\server-<target-triple>.exe（tauri-build 校验 externalBin 需要它存在）
    $SidecarDir = Join-Path $Root 'src-tauri\binaries'
    New-Item -ItemType Directory -Path $SidecarDir -Force | Out-Null
    Copy-Item -LiteralPath (Join-Path $Root 'target\release\server.exe') -Destination (Join-Path $SidecarDir 'server-x86_64-pc-windows-msvc.exe') -Force

    # 2.2 再编桌面壳：必须带 custom-protocol feature，release 版内嵌 dist 前端资源，不再依赖 Vite 的 localhost:1420
    if (-not $ServerOnly) {
        cargo build --release -p studia --features studia/custom-protocol --offline
        if ($LASTEXITCODE -ne 0) {
            Write-Host '  [提示] 离线构建失败，改为联网构建 …'
            cargo build --release -p studia --features studia/custom-protocol
        }
        if ($LASTEXITCODE -ne 0) { throw 'studia release 构建失败' }
    }
} finally {
    Pop-Location
}

# 3) 复制到 bin/
Write-Host '[3/3] 复制产物到 bin\'
$serverSrc = Join-Path $Root 'target\release\server.exe'
$appSrc = Join-Path $Root 'target\release\studia.exe'
if (-not (Test-Path -LiteralPath $serverSrc) -or (-not $ServerOnly -and -not (Test-Path -LiteralPath $appSrc))) {
    throw "未找到构建产物：$serverSrc / $appSrc"
}
Copy-Item -LiteralPath $serverSrc -Destination (Join-Path $BinDir 'server.exe') -Force
if (-not $ServerOnly) {
    Copy-Item -LiteralPath $appSrc -Destination (Join-Path $BinDir 'Studia.exe') -Force
}
# 安装包的 sidecar 约定：src-tauri\binaries\server-<target-triple>.exe（Tauri externalBin 会把它装到主程序同目录）
$SidecarDir = Join-Path $Root 'src-tauri\binaries'
New-Item -ItemType Directory -Path $SidecarDir -Force | Out-Null
Copy-Item -LiteralPath $serverSrc -Destination (Join-Path $SidecarDir 'server-x86_64-pc-windows-msvc.exe') -Force
Get-ChildItem -LiteralPath $BinDir -Filter '*.exe' | ForEach-Object {
    Write-Host ("  {0}  {1:N1} MB" -f $_.Name, ($_.Length / 1MB))
}

# 4) 清理 target\
if ($KeepTarget -or $ServerOnly) {
    Write-Host '  （保留 target\）'
} else {
    $target = Join-Path $Root 'target'
    if (Test-Path -LiteralPath $target) {
        $size = (Get-ChildItem -LiteralPath $target -Recurse -File -Force -ErrorAction SilentlyContinue | Measure-Object Length -Sum).Sum
        try {
            Remove-Item -LiteralPath $target -Recurse -Force -ErrorAction Stop
            Write-Host ("  [清理] 已删除 target\，释放 {0:N2} GB" -f ($size / 1GB))
        } catch {
            Write-Host ("  [提示] target\ 清理失败（可能仍有进程占用）：{0}" -f $_.Exception.Message) -ForegroundColor Yellow
        }
    }
}

Write-Host ''
Write-Host '构建完成：双击「Studia.bat」（直接回车）即可运行（直接使用 bin\ 下的 release 程序）。' -ForegroundColor Green