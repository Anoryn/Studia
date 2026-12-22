# Studia

<img src="./brand/studia-logo.svg" alt="Studia Logo" width="320" />

本地 AI 学习桌面应用（Windows，Tauri 2 桌面端 + 本地 Rust 后端）。数据全部留在本机：知识库问答、学习计划 / 打卡 / 错题 / 复习、AI 答疑与学习诊断。

**技术栈**：Tauri 2 · React 19 + TypeScript + Mantine 9 + zustand + Vite 8 · Rust（Axum 0.8、rusqlite、sqlite-vec、jieba-rs） · llama.cpp（OpenAI 兼容接口，不使用 Ollama）。

---

## 1. 功能概览

| 模块 | 能力 |
|---|---|
| 知识库问答（对话） | 混合检索（向量 + BM25 → RRF）→ 重排 → 流式生成；多轮追问（携带最近 6 条历史）、上标引用与原文定位、KaTeX 公式、图片提问（Ctrl+V / 选图）、会话历史（本地 + 登录后同步到服务端，支持全文搜索、导出为 Markdown） |
| 知识库管理 | 摄入 `.md / .txt / .pdf / .docx / .pptx / .xlsx / .png / .jpg / .jpeg / .webp`；集合筛选；后台导入任务（进度 / 取消 / 失败重试）；按 `(source, 集合)` 覆盖写入 |
| 学习平台 | 学习计划、任务清单（勾选 / 上下移排序）、每日打卡 / 补卡、专注计时（番茄钟）、学习数据总览、薄弱点、错题本（CSV 导出 / 导入）、复习计划（SM-2 间隔重复：忘了 / 模糊 / 记住 / 简单自动排下次复习）、消息中心（到期提醒；应用内 + 系统通知，可在设置中开关与调整时间） |
| AI 助手 | 智能答疑（先查知识库，带引用，SSE 流式可停止）；学习诊断（基于计划 / 打卡 / 薄弱点 / 任务生成报告） |
| 其它 | 本地账号（Argon2id + 会话令牌、修改密码、注销账号）、设置中心（学习提醒与专注时长、开机自启、外观；模型配置与向量重建走后端 `PUT /api/settings` / `POST /api/kb/reindex` 接口，前端暂未提供可视化入口）、数据备份（在线恢复 / 导出）、全局搜索（知识库 / 错题 / 复习 / 计划 / 消息 / 对话）、系统托盘（关窗最小化到托盘、右键退出）、单实例锁、端口冲突提示 |

---

## 2. 系统架构

```
┌──────────────────────────── 桌面端（src-tauri + src） ───────────────────────────┐
│  Tauri 2 壳：单实例锁；启动时按需拉起 llama.cpp 模型服务（端口已监听则复用），再拉起  │
│  同目录 server.exe 并等待 3001 就绪；托盘常驻（关窗最小化），退出时回收自己拉起的进程  │
│  React 19 SPA：页面（对话 / 知识库 / 学习 / AI 助手 / 设置 / 首启向导 / 登录）         │
│  前端直接 fetch http://127.0.0.1:3001（无自定义 IPC command）                        │
└───────────────────────────────────┬───────────────────────────────────────────────┘
                                    │ HTTP + SSE（CORS 白名单 + Origin 守卫）
┌───────────────────────────────────▼───────────────────────────────────────────────┐
│                        Rust 后端 server（Axum，127.0.0.1:3001）                        │
│  路由层   auth / chat / documents / ingest / retrieve / rank / query / ai / study /   │
│           mistake / review / settings / setup / services / health                    │
│  检索层   chunker（≤400 字）→ embedder（1024 维）→ store（sqlite-vec KNN）            │
│           + BM25（jieba 分词，按集合缓存）→ RRF(k=60) → reranker                      │
│  生成层   generator（/v1/chat/completions，非流式 + SSE，超时 180s）                   │
└───────┬───────────────────────────────────────────────┬───────────────────────────┘
        │                                               │ OpenAI 兼容 /v1/*
┌───────▼────────────────────┐              ┌───────────▼────────────────────────────┐
│ SQLite data/studia.db  │              │ llama.cpp llama-server（三个端口）       │
│ 知识库 + 账号 + 学习数据 + 设置 │              │ 9931 聊天 · 9932 嵌入 · 9933 重排          │
│ WAL；1 写连接 + 4 只读连接    │              └────────────────────────────────────────┘
└────────────────────────────┘
```

### 后端模块（`server/src`）

| 文件 | 职责 |
|---|---|
| `main.rs` | 入口、路由组装、CORS / Origin 守卫、日志 |
| `db.rs` | SQLite 建表、连接池、迁移（`PRAGMA user_version`）、自动备份、日期工具 |
| `store.rs` | 知识库三层读写：`documents` / `chunks` / `chunk_vectors(vec0)`；向量 KNN；重建向量 |
| `chunker.rs` | 分块：Markdown 按标题、纯文本按段落，块上限 400 字 |
| `embedder.rs` / `reranker.rs` / `generator.rs` / `llm.rs` | 三类模型客户端（查询 / 重排结果有缓存） |
| `retrieve.rs` / `bm25.rs` / `rank.rs` / `tokenizer.rs` | 混合检索、BM25 索引、重排接口、中文分词 |
| `ingest.rs` / `documents.rs` / `collections.rs` | 文档摄入（解析 → 分块 → 批量嵌入 → 覆盖写入）、后台任务、元数据（sha256 / 大小 / MIME）、文档与集合接口 |
| `query.rs` | `/api/query` 与 `/api/query/stream`（trace → citations → token* → done） |
| `ai.rs` | 答疑（同步 + SSE 流式）与学习诊断 |
| `auth.rs` / `settings.rs` / `setup.rs` / `services.rs` / `health.rs` | 账号（含改密码 / 注销）、设置与备份（含在线恢复 / 导出）、首启检测、服务探活、健康检查 |
| `chat.rs` | 对话会话服务端持久化（`chat_sessions`，按用户隔离） |
| `study.rs` / `mistake.rs` / `review.rs` | 计划 / 任务 / 打卡 / 薄弱点 / 消息（惰性生成到期提醒）、错题本、复习 |

### 前端结构（`src`）

- `pages/`：对话、知识库、学习空间、学习计划、打卡、错题本、复习、消息中心、AI 助手（答疑 + 诊断）、设置、首启向导、登录
- `components/`：侧栏外壳、输入区、消息与引用渲染、文档列表 / 拖拽区、骨架屏等
- `hooks/useQueryStream.ts`：对话流式状态（自动重连、可停止、切页不中断、多轮上下文）
- `lib/`：HTTP / SSE 封装（`api.ts`、`studyApi.ts`、`http.ts`）、格式化与高亮工具
- `stores/`、`styles/`（`tokens.css` + `theme.css`）、`theme/`、`types/`

---

## 3. 数据存储

- **单文件 SQLite** `data/studia.db`（WAL）：知识库、账号、学习数据、设置、对话会话同库。
- **连接**：1 条写连接（串行写）+ 4 条只读连接（`query_only`）。
- **知识库三层**：`documents`（`(source, collection_id)` 唯一，含 sha256 / size / mime / embedding_dim）→ `chunks`（外键级联删除）→ `chunk_vectors`（sqlite-vec `vec0`，按 `collection_id` 分区，`float[1024]`）。
- **迁移与备份**：`user_version` 编号迁移（当前 v4）；迁移前备份 `pre-migrate-v*.db`；每次启动生成每日快照（保留 7 份）与每周快照（保留 4 份），手动备份 `manual-*.db` 保留最近 10 份，统一在 `data/backups/`。设置页可在线从快照恢复（先自动留 `pre-restore-*.db`，保留 3 份）或导出到任意位置。
- **数据库路径**：`STUDIA_DB_PATH` 优先；否则 release 用 `exe 同目录/data/studia.db`，debug 用仓库根 `data/studia.db`（一键启动脚本会显式指向 `data/studia.db`）。

---

## 4. 模型服务与配置

| 服务 | 默认端口 | 默认模型 | 环境变量 |
|---|---|---|---|
| 对话 / 多模态 | 9931 | `google/gemma-4-12B-it-qat-q4_0-gguf:Q4_0` | `CHAT_BASE_URL` / `CHAT_MODEL` / `CHAT_API_KEY` |
| 嵌入（1024 维） | 9932 | `bge-m3` | `EMBED_BASE_URL` / `EMBED_MODEL` / `EMBED_API_KEY` |
| 重排 | 9933 | `bge-reranker-v2-m3` | `RERANK_BASE_URL` / `RERANK_MODEL` / `RERANK_API_KEY` |

- 配置优先级：**显式环境变量 > 后端保存值（`PUT /api/settings` 写入 `app_settings`，热生效）> 内置默认**；可改成任意 OpenAI 兼容 API（当前设置页仅提供学习偏好，模型配置与重建索引需调用接口）。
- 嵌入维度固定 1024（向量表结构写死）：保存新的嵌入配置前会试调一次，维度不符直接拒绝；换模型后每个文档会记录自己的嵌入指纹，未重建前持续标记为需要重建，需调用 `POST /api/kb/reindex` 用当前模型重算全部向量。
- 后端端口 `3001` 写死在前端 `src/lib/api.ts` 与 Tauri CSP 中，修改需两边同步。
- 启动器可用环境变量：`STUDIA_MODELS_DIR`、`STUDIA_LLAMA_EXE`、`CHAT_MODEL_PATH` / `EMBED_MODEL_PATH` / `RERANK_MODEL_PATH`、`STUDIA_CHAT_PORT` / `STUDIA_EMBED_PORT` / `STUDIA_RERANK_PORT`。
- **模型服务的自动启动**：桌面壳（`src-tauri/src/lib.rs`）与 `launch.ps1` 逻辑一致——按需拉起三个 llama-server（端口已监听则复用；缺 llama 或模型文件则跳过，后端照常启动，可在设置里改用外部 API）。退出桌面应用时只回收自己拉起的进程。模型日志写到 exe 同目录 `logs\chat.log / embed.log / rerank.log`。
- **模型与 llama 路径解析**（桌面壳与首启检测共用）：环境变量 > `%APPDATA%\Studia\config.json`（机器相关路径放这里，不进仓库；可用 `STUDIA_CONFIG` 指定其他路径）> exe 同目录 `models\` / 上级目录 `models\` > PATH / WindowsApps。示例：
  ```json
  { "modelsDir": "D:\\AIModels", "llamaExe": "C:\\Users\\you\\AppData\\Local\\Microsoft\\WindowsApps\\llama.exe" }
  ```
  模型目录内按文件名关键词（`gemma-4-12b` / `mmproj` / `bge-m3` / `bge-reranker`）最多向下查找两层 GGUF。

---

## 5. 接口速览

- **知识库**：`GET /health`、`GET /api/services/status`、`POST /api/ingest`、`/api/ingest/jobs`（+`/{id}`、`/<id>/cancel`）、`GET|DELETE /api/documents[/{source}]`、`GET|DELETE /api/collections[/{id}]`、`POST /api/retrieve`、`POST /api/rank`、`POST /api/query`、`POST /api/query/stream`、`GET /api/chunk/{id}`、`GET /api/debug/retrieve`、`POST /api/kb/reindex`
- **账号**：`POST /api/auth/register`、`/api/auth/login`、`GET /api/user/info`、`PUT /api/user/profile`、`POST /api/user/logout`、`PUT /api/user/password`、`DELETE /api/user/account`
- **对话会话**：`GET /api/chat/sessions`、`PUT|DELETE /api/chat/sessions/{id}`
- **学习**：`/api/plan/*`、`/api/task/*`（含 `PUT /api/task/sort`）、`/api/checkin/*`、`/api/data/*`（dashboard / overview / progress / weak-point / overdue）、`PUT /api/weak-point/{id}/status`、`/api/message/*`
- **错题 / 复习**：`/api/mistake/*`、`/api/review/*`（含 `POST /api/review/rate/{id}` SM-2 评分排期）
- **全局搜索 / 文件**：`GET /api/search?q=`（跨模块）、`POST /api/files/read|write`（会话导出 / CSV 导入，需登录）
- **AI**：`POST /api/ai/chat/send`、`POST /api/ai/chat/stream`、`GET /api/ai/chat/history`、`/api/ai/diagnosis/*`
- **设置与系统**：`GET|PUT /api/settings`（含 `study` 学习偏好）、`GET|POST /api/data/backups`、`POST /api/data/backups/restore`、`POST /api/data/backups/export`、`GET|PUT /api/system/autostart`、`GET /api/setup/detect`

**安全**：CORS 白名单 + Origin 守卫（非白名单来源 403）；知识库写入、设置保存、备份、重建索引、学习数据接口需要登录后的 `Authorization: Bearer <token>`；只读接口与对话可匿名使用。API Key 仅保存在本机 `app_settings`，接口只返回「是否已设置」。

---

## 6. 目录、构建与运行

```
Studia/
├─ src/            前端（React + TS）
├─ src-tauri/      Tauri 2 桌面壳 + 图标 + sidecar
├─ brand/          Logo 矢量源文件（图形标 / 横版锁标）
├─ server/src/     Rust 后端
├─ scripts/        launch.ps1 / build.ps1 / package.ps1 / dev-all.mjs / release-notes.mjs / smoke.mjs / smoke-test.ps1
├─ release-notes/  各版本更新说明（随 GitHub Release 同步）
├─ public/         浏览器页签图标
├─ data/           运行时数据库与 backups/（本地生成，不提交）
└─ Studia.bat  统一入口：启动 / 停止 / 状态 / 构建 / 打包
```

双击 `Studia.bat` 出现菜单（直接回车 = 启动）：

| 选项 | 作用 |
|---|---|
| `1` 启动 | 缺哪个模型服务就拉起哪个（已监听端口自动复用），随后启动 `bin\server.exe` 与 `bin\Studia.exe` |
| `2` 停止 | 停止启动器拉起的进程并清理 `target/` |
| `3` 状态 | 查看模型服务与后端端口当前是否在线 |
| `4` 仅构建 | `npm run build` → release 构建 server + 桌面壳 → 复制到 `bin/` → 清理 `target/` |
| `5` 打包 | 同构建 + `tauri build --bundles nsis` → 产物进 `installer/`（未签名，首次运行可能触发 SmartScreen 提示） |
| `6` 仅重编后端 | 只增量编译 `server.exe` 并更新 `bin/`（自动保留 `target/` 增量缓存） |

带参数时直接透传给 `scripts\launch.ps1`（如 `Studia.bat -NoApp` / `-Status` / `-Stop`）；开发模式用 `npm run tauri dev`（或分开：`cargo run -p server` + `npm run dev`）。

启动器日志写在 `logs/`。

---

## 7. 测试

| 命令 | 内容 |
|---|---|
| `cargo test -p server` | 后端单测（178 项 + 1 项 ignored 基准），临时目录自动清理 |
| `npm test` | 前端单测（Vitest，16 项） |
| `npm run typecheck` / `npm run build` | TypeScript 类型检查（`build` 含类型检查 + 产物打包） |
| `npm run smoke` | 无头 Chrome 逐页冒烟（14 条路由；需后端 + `npm run dev`，可设 `SMOKE_USER` / `SMOKE_PASS` 覆盖登录页） |
| `.\scripts\smoke-test.ps1` | PowerShell 接口级冒烟（需后端已启动，`-SkipAi` 可跳过模型生成） |

---

## 8. 应用内自动更新（GitHub Releases，无需自购服务器）

- **更新源**：`https://github.com/Anoryn/Studia/releases/latest/download/latest.json`，由 GitHub Releases 免费托管；客户端通过 `tauri-plugin-updater` 检查版本、下载并校验签名，安装完成后自动重启。
- **使用方式**：应用启动时静默检查一次并提示；也可在「设置 → 关于 → 检查更新」手动检查、查看更新说明与下载进度。
- **签名密钥**：更新包必须签名。本机密钥默认位于 `%USERPROFILE%\.tauri\studia-updater.key`（公钥已写入 `src-tauri/tauri.conf.json`，私钥切勿提交或泄露；丢失私钥后无法再向已安装用户推送更新）。
- **GitHub Secrets**（仓库 `Settings → Secrets and variables → Actions`）：
  - `TAURI_SIGNING_PRIVATE_KEY`：私钥文件的完整内容（或私钥路径）；
  - `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`：私钥密码；当前生成的密钥无密码，留空即可。
- **发布流程**：
  1. 升级版本号：`package.json`、`Cargo.toml`、`src-tauri/tauri.conf.json`（并同步 lockfile）；
  2. 提交后打标签并推送：`git tag v1.0.7 && git push origin v1.0.7`；
  3. `.github/workflows/release.yml` 在 GitHub Actions 上构建 `server.exe` sidecar、NSIS 安装包，签名并自动创建 Release，上传安装包、`.sig` 与 `latest.json`。
- **首次升级注意**：0.1.0 之前的安装包不包含更新模块，需要手动安装一次 1.0.0；从 1.0.0 起后续版本可在应用内自动升级（侧栏「检查更新」或「设置 → 关于 → 检查更新」）。
- **本地打包**：`scripts/package.ps1` 会自动读取上述默认私钥；也可手动设置环境变量 `TAURI_SIGNING_PRIVATE_KEY`。

---

## 9. 已知限制

- 提醒：登录后每 60 秒轮询，到点弹应用内通知 + Windows 系统通知（`tauri-plugin-notification`）；应用需处于运行状态（可缩到托盘常驻，支持设置里开启开机自启）；提醒由拉取消息时按当天状态惰性生成。
- PDF 仅做文本抽取（扫描版无 OCR，表格 / 公式可能丢失，建议截图后用图片提问或图片入库）；`.docx` 提取正文与表格文本；`.pptx` 按页提取文本、`.xlsx` 按工作表提取单元格文本（不含图片 / 图表 / 公式结果）。
- 向量索引固定 1024 维，不支持运行时切换为其他维度的嵌入模型；更换同维度嵌入模型后需手动调用 `POST /api/kb/reindex` 重建向量（目前无界面入口）。
- 尚未做 Windows 代码签名（首次运行可能出现 SmartScreen 提示）；自动更新依赖 GitHub Releases，国内网络下载可能较慢或需代理；知识库暂不支持批量删除与文件夹自动监听入库；前端样式令牌收敛未做（`theme.css` 字号档位与内联样式偏多）。

---

## 10. 许可证

[MIT](./LICENSE) © 2026 Anoryn
