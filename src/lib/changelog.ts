export interface UpdateAnnouncement {
  version: string;
  date: string;
  title: string;
  summary: string;
  highlights: string[];
}

/**
 * 应用内「更新公告 / 更新历史」展示数据。
 * 发布新版本时在这里追加一条，和 GitHub Release 的说明保持同步；
 * 即使离线或还没拉到最新 latest.json，用户也能在设置页看到版本变更。
 */
export const UPDATE_ANNOUNCEMENTS: UpdateAnnouncement[] = [
  {
    version: "1.0.1",
    date: "2026-12-22",
    title: "设置中心全新改版",
    summary: "参考豆包的分组设置风格重构设置页：左侧分区导航，关于页新增版本 Hero 与更新公告。",
    highlights: [
      "设置中心重构为模型与 API / 通用 / 数据与备份 / 账号与安全 / 关于与更新五个分区",
      "「关于与更新」页新增版本 Hero 卡片，右侧胶囊按钮一键检查更新或安装新版本",
      "新增「更新公告」与版本时间线，离线也能查看每个版本的更新内容",
      "个人资料、账号安全与数据备份独立成区，设置项更容易查找",
    ],
  },
  {
    version: "1.0.0",
    date: "2026-12-22",
    title: "Studia 1.0 正式版",
    summary: "首个正式版本：新增侧栏公共检查更新入口，应用内即可完成新版本下载与安装。",
    highlights: [
      "侧边栏新增「检查更新」公共按钮，可随时查看新版本、更新说明与下载进度",
      "应用内一键下载、签名校验、安装并自动重启",
      "更新源托管在 GitHub Releases，无需自购服务器",
      "修复多账号会话隔离、打卡与错题编辑、中文流式输出、目录摄入覆盖等问题",
    ],
  },
  {
    version: "0.1.1",
    date: "2026-12-22",
    title: "应用内自动更新上线",
    summary: "接入 Tauri Updater 与 GitHub Releases，无需购买服务器即可推送更新。",
    highlights: [
      "启动时自动检查新版本并提示，也支持在设置中手动检查",
      "更新包使用签名校验，下载完成后自动安装",
      "修复设置保存事务、学习诊断完成率口径、中文章节标题识别等后端问题",
    ],
  },
  {
    version: "0.1.0",
    date: "2026-12-22",
    title: "Studia 初始版本",
    summary: "本地 AI 学习工作台：知识库问答、学习计划、错题本、复习与 AI 助手。",
    highlights: [
      "知识库混合检索（向量 + BM25 + RRF）与流式问答",
      "学习计划、每日打卡、薄弱点、错题本与 SM-2 间隔复习",
      "本地账号、数据备份与系统托盘常驻",
    ],
  },
];