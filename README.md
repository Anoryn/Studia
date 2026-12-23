# Studia

<img src="./brand/studia-logo.svg" alt="Studia Logo" width="300" />

[![License](https://img.shields.io/badge/license-MIT-blue.svg)](./LICENSE)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-0078D6.svg)]()
[![Latest Release](https://img.shields.io/github/v/release/Anoryn/Studia)](https://github.com/Anoryn/Studia/releases/latest)

Studia 是一款本地优先的 AI 学习桌面应用：资料和对话都留在你的电脑上，帮你用知识库问答、学习计划、每日打卡、错题本和间隔复习把学习真正坚持下去。

## 功能

- **知识库问答**：导入 Markdown、TXT、PDF、Word、PowerPoint、Excel 和图片，基于混合检索（向量 + 关键词）与重排进行带引用的流式回答，支持图片提问、多轮追问和会话导出。
- **学习空间**：学习计划、任务清单、每日打卡与补卡、专注计时、学习数据总览和薄弱点分析。
- **错题本与复习**：错题记录与 CSV 导入导出，基于 SM-2 间隔重复自动安排复习时间。
- **AI 助手**：智能答疑与学习诊断报告，均会参考你的知识库与学习记录。
- **本地账号与备份**：本地账号体系、数据快照与手动备份，可随时导出或恢复，恢复时不丢失游客会话。
- **桌面体验**：系统托盘常驻、开机自启、学习提醒、全局搜索，以及应用内自动更新。

## 下载安装

前往 [GitHub Releases](https://github.com/Anoryn/Studia/releases/latest) 下载最新版 Windows 安装包（`.exe`）并运行。

> 安装包暂未进行代码签名，首次运行时 Windows SmartScreen 可能给出提示，选择“仍要运行”即可。安装后可在应用内自动检查并安装更新。

## 快速开始

1. 首次启动后按引导完成初始化：选择或配置对话、嵌入、重排模型服务（支持本地 `llama.cpp` 或任意 OpenAI 兼容 API）。
2. 在「知识库」中新建集合并导入学习资料。
3. 在「对话」中基于知识库提问，或到「学习空间」制定计划、开始打卡。
4. 建议定期在「设置」中导出数据备份；应用也会自动保留每日、每周快照。

## 开发

### 环境要求

- Windows 10 / 11
- [Node.js](https://nodejs.org/) 22+
- [Rust](https://rustup.rs/)（stable 工具链）
- （可选）`llama.cpp` 及 GGUF 模型文件，用于本地运行对话、嵌入与重排模型

### 本地运行

```powershell
npm install

# 启动前端开发服务器
npm run dev

# 构建并运行 Rust 后端
cargo run -p server

# 或直接以桌面应用方式启动
npm run tauri dev
```

也可以双击根目录的 `Studia.bat`，通过菜单完成启动、停止、状态查看、构建和打包。

### 常用命令

| 命令 | 说明 |
| --- | --- |
| `npm run dev` | 启动 Vite 前端开发服务器 |
| `npm run build` | TypeScript 类型检查并构建前端 |
| `npm run typecheck` | 仅做 TypeScript 类型检查 |
| `npm test` | 运行前端单元测试（Vitest） |
| `npm run smoke` | 运行无头浏览器冒烟测试 |
| `cargo run -p server` | 启动本地后端服务（默认端口 3001） |
| `cargo test -p server` | 运行后端单元测试 |
| `npm run tauri dev` | 以 Tauri 桌面应用方式运行 |

## 技术栈

- **桌面端**：Tauri 2
- **前端**：React 19 · TypeScript · Mantine · zustand · Vite
- **后端**：Rust · Axum · SQLite（rusqlite / sqlite-vec）· jieba-rs
- **模型服务**：llama.cpp / OpenAI 兼容接口

## 项目结构

```text
Studia/
├─ src/             前端页面、组件、状态与接口封装
├─ src-tauri/       Tauri 2 桌面壳与配置
├─ server/src/      Rust 本地后端（知识库、对话、学习数据等）
├─ scripts/         启动、构建、打包与发布脚本
├─ public/          静态资源（字体与图标）
├─ brand/           品牌 Logo 矢量文件
├─ release-notes/   各版本发布说明
└─ Studia.bat       Windows 一键启动 / 构建 / 打包入口
```

## 参与贡献

欢迎提交 Issue 反馈问题或建议新功能；提交 Pull Request 前请先运行 `npm run typecheck`、`npm test` 和 `cargo test -p server`，确保检查与测试全部通过。

## 许可证

本项目基于 [MIT License](./LICENSE) 开源，© 2026 Anoryn。