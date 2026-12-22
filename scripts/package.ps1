# Studia 打包脚本：构建 release → 用 Tauri CLI 生成 NSIS 安装包 → 复制到 installer\
#
# 用法：
#   .\scripts\package.ps1              完整打包：前端 + Rust + NSIS 安装包 → installer\Studia_<版本>_x64-setup.exe
#   .\scripts\package.ps1 -KeepTarget  打包后保留 target\
#
# 说明：
#   - 复用 build.ps1（前端 + server + studia），并保留 target\ 给 Tauri CLI 增量编译；
#   - server.exe 会复制为 src-tauri\binaries\server-x86_64-pc-windows-msvc.exe（externalBin sidecar），
#     NSIS 安装包会把它安装到 Studia.exe 同目录，桌面壳启动时自动拉起后端；
#   - 安装包为「当前用户」安装（无需管理员权限），未做代码签名，首次运行可能出现 Windows SmartScreen 提示（点「更多信息 → 仍要运行」）。

param(
    [switch]$KeepTarget
)

$ErrorActionPreference = 'Stop'
try { [Console]::OutputEncoding = [System.Text.Encoding]::UTF8 } catch { }

$Root = Split-Path -Parent $PSScriptRoot
$BinDir = Join-Path $Root 'bin'
$InstallerDir = Join-Path $Root 'installer'

Write-Host '=============================================='
Write-Host '  Studia 打包（NSIS 安装包）'
Write-Host '=============================================='

# 1) 先走一键构建，拿到 release server / 前端 dist，并保留 target 供 Tauri CLI 复用
& (Join-Path $PSScriptRoot 'build.ps1') -KeepTarget
if ($LASTEXITCODE -ne 0) { throw 'build.ps1 执行失败' }

# 2) sidecar
$SidecarDir = Join-Path $Root 'src-tauri\binaries'
New-Item -ItemType Directory -Path $SidecarDir -Force | Out-Null
Copy-Item -LiteralPath (Join-Path $BinDir 'server.exe') -Destination (Join-Path $SidecarDir 'server-x86_64-pc-windows-msvc.exe') -Force

# 3) Tauri CLI 打包 NSIS 安装包（显式带 custom-protocol，确保内嵌 dist 前端资源）
#    开启 createUpdaterArtifacts 后打包必须提供更新签名私钥；本地默认读取 %USERPROFILE%\.tauri\studia-updater.key。
if (-not $env:TAURI_SIGNING_PRIVATE_KEY) {
    $defaultUpdaterKey = Join-Path $env:USERPROFILE '.tauri\studia-updater.key'
    if (Test-Path -LiteralPath $defaultUpdaterKey) {
        $env:TAURI_SIGNING_PRIVATE_KEY = $defaultUpdaterKey
        if (-not $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD) {
            $env:TAURI_SIGNING_PRIVATE_KEY_PASSWORD = ''
        }
        Write-Host "[打包] 使用更新签名密钥：$defaultUpdaterKey"
    } else {
        throw "未找到更新签名密钥：$defaultUpdaterKey。请先生成密钥（npx tauri signer generate --ci --write-keys $defaultUpdaterKey），或设置 TAURI_SIGNING_PRIVATE_KEY。"
    }
}
Write-Host '[打包] tauri build --bundles nsis …'
Push-Location $Root
try {
    npx tauri build --features custom-protocol --bundles nsis
} finally {
    Pop-Location
}
if ($LASTEXITCODE -ne 0) { throw 'tauri build 失败（NSIS 安装包未生成）' }

# 4) 收集安装包
$nsisDir = Join-Path $Root 'target\release\bundle\nsis'
$setup = Get-ChildItem -LiteralPath $nsisDir -Filter '*-setup.exe' -ErrorAction SilentlyContinue |
    Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $setup) { throw "未找到 NSIS 安装包（期望目录：$nsisDir）" }

New-Item -ItemType Directory -Path $InstallerDir -Force | Out-Null
Copy-Item -LiteralPath $setup.FullName -Destination (Join-Path $InstallerDir $setup.Name) -Force
# 更新签名文件（供 GitHub Releases / latest.json 校验使用）
$setupSig = "$($setup.FullName).sig"
if (Test-Path -LiteralPath $setupSig) {
    Copy-Item -LiteralPath $setupSig -Destination (Join-Path $InstallerDir "$($setup.Name).sig") -Force
}

# Tauri CI 重新编译了带 custom-protocol 的主程序，同步回 bin\（与安装包内一致）
$tauriApp = Join-Path $Root 'target\release\Studia.exe'
if (Test-Path -LiteralPath $tauriApp) {
    Copy-Item -LiteralPath $tauriApp -Destination (Join-Path $BinDir 'Studia.exe') -Force
}
Get-ChildItem -LiteralPath $InstallerDir -Filter '*-setup.exe' | ForEach-Object {
    Write-Host ("  {0}  {1:N1} MB" -f $_.Name, ($_.Length / 1MB))
}

# 5) 清理 target
if ($KeepTarget) {
    Write-Host '  （-KeepTarget，保留 target\）'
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
Write-Host '打包完成：安装包在 installer\ 目录，发给别人双击安装即可（首次启动会打开首启向导）。' -ForegroundColor Green