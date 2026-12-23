#!/usr/bin/env node
// 前端冒烟检查：无头 Chrome 逐页打开并断言页面标题、无未捕获异常、无错误边界卡片。
//
// 前置条件：
//   1) 后端已启动（默认 http://127.0.0.1:3001）；
//   2) 前端 dev server 已启动（默认 http://localhost:1420；CORS 白名单只允许 1420，不能用 preview）；
//   3) 如需检查登录后的学习页面，设置环境变量 SMOKE_USER / SMOKE_PASS（测试账号）。
//
// 用法：npm run smoke        （可选环境变量：STUDIA_SMOKE_BASE / STUDIA_SMOKE_API / CHROME_PATH）

import { spawn } from "node:child_process";
import fs from "node:fs";
import os from "node:os";
import path from "node:path";

const BASE = (process.env.STUDIA_SMOKE_BASE || "http://localhost:1420").replace(/\/$/, "");
const API = (process.env.STUDIA_SMOKE_API || "http://127.0.0.1:3001").replace(/\/$/, "");
const USER = process.env.SMOKE_USER || "";
const PASS = process.env.SMOKE_PASS || "";
const DEBUG_PORT = 9334;
const PROFILE = fs.mkdtempSync(path.join(os.tmpdir(), "ls-smoke-"));
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

function findChrome() {
  const candidates = [
    process.env.CHROME_PATH,
    "C:\\Program Files\\Google\\Chrome\\Application\\chrome.exe",
    "C:\\Program Files (x86)\\Google\\Chrome\\Application\\chrome.exe",
    "C:\\Program Files (x86)\\Microsoft\\Edge\\Application\\msedge.exe",
    "C:\\Program Files\\Microsoft\\Edge\\Application\\msedge.exe",
    "/usr/bin/google-chrome",
    "/usr/bin/chromium",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
  ].filter(Boolean);
  return candidates.find((candidate) => fs.existsSync(candidate));
}

const AUTH_ROUTES = [
  { path: "/", title: null, expect: null },
  { path: "/documents", title: "知识库", expect: "知识库" },
  { path: "/papers", title: "创作论文", expect: "创作论文" },
  { path: "/study", title: null, expect: "学习节奏" },
  { path: "/plans", title: "学习计划", expect: "学习计划" },
  { path: "/checkin", title: "学习打卡", expect: "学习打卡" },
  { path: "/mistakes", title: "错题本", expect: "导出 CSV" },
  { path: "/review", title: "复习计划", expect: "复习计划" },
  { path: "/assistant?tab=qa", title: "智能答疑", expect: "智能答疑" },
  { path: "/assistant?tab=diagnosis", title: "学习诊断", expect: "学习诊断" },
  { path: "/messages", title: "消息中心", expect: "消息中心" },
  { path: "/settings", title: "设置", expect: "设置" },
  { path: "/settings?tab=general", title: "设置", expect: "数据与备份" },
  { path: "/qa", title: "智能答疑", expect: "智能答疑" }, // 兼容旧路由 → /assistant?tab=qa
];
const GUEST_ROUTES = [{ path: "/login", title: null, expect: "登录" }];

async function main() {
  const chromePath = findChrome();
  if (!chromePath) {
    console.error("FAIL 未找到 Chrome / Edge，可通过 CHROME_PATH 指定浏览器路径");
    process.exit(1);
  }

  const baseOk = await fetch(BASE, { signal: AbortSignal.timeout(4000) }).then((r) => r.ok, () => false);
  if (!baseOk) {
    console.error(`FAIL 前端不可达：${BASE}（请先启动 npm run dev）`);
    process.exit(1);
  }

  let token = null;
  if (USER && PASS) {
    const response = await fetch(`${API}/api/auth/login`, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify({ username: USER, password: PASS }),
      signal: AbortSignal.timeout(4000),
    }).catch(() => null);
    if (!response || !response.ok) {
      console.error(`FAIL 登录接口不可用：${API}/api/auth/login`);
      process.exit(1);
    }
    token = (await response.json()).token;
  } else {
    console.warn("SKIP 未设置 SMOKE_USER / SMOKE_PASS，仅检查游客页面（/login）");
  }

  const chrome = spawn(
    chromePath,
    [
      "--headless=new",
      `--remote-debugging-port=${DEBUG_PORT}`,
      `--user-data-dir=${PROFILE}`,
      "--window-size=1440,920",
      "--no-first-run",
      "--no-default-browser-check",
      "--disable-extensions",
      "about:blank",
    ],
    { stdio: "ignore" },
  );

  let ws;
  try {
    let target = null;
    for (let i = 0; i < 60 && !target; i++) {
      try {
        const list = await (await fetch(`http://127.0.0.1:${DEBUG_PORT}/json/list`)).json();
        target = list.find((item) => item.type === "page") || null;
      } catch {
        /* 等待 Chrome 启动 */
      }
      if (!target) await sleep(200);
    }
    if (!target) throw new Error("Chrome 调试端口未就绪");

    ws = new WebSocket(target.webSocketDebuggerUrl);
    await new Promise((resolve, reject) => {
      ws.onopen = resolve;
      ws.onerror = reject;
    });

    let seq = 0;
    const pending = new Map();
    let exceptions = [];
    ws.onmessage = (event) => {
      const message = JSON.parse(event.data);
      if (message.id && pending.has(message.id)) {
        const { resolve, reject } = pending.get(message.id);
        pending.delete(message.id);
        if (message.error) reject(new Error(JSON.stringify(message.error)));
        else resolve(message.result);
        return;
      }
      if (message.method === "Runtime.exceptionThrown") {
        const detail = message.params.exceptionDetails;
        exceptions.push(detail.exception?.description || detail.text || "unknown exception");
      }
    };
    const send = (method, params = {}) => {
      const id = ++seq;
      ws.send(JSON.stringify({ id, method, params }));
      return new Promise((resolve, reject) => pending.set(id, { resolve, reject }));
    };
    const evaluate = async (expression) => {
      const result = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
      if (result.exceptionDetails) throw new Error(result.exceptionDetails.text || "evaluate failed");
      return result.result?.value;
    };

    await send("Page.enable");
    await send("Runtime.enable");
    await send("Emulation.setDeviceMetricsOverride", { width: 1440, height: 920, deviceScaleFactor: 1, mobile: false });

    // 写入测试前置状态：跳过首启向导与新手引导，注入登录令牌。
    await send("Page.navigate", { url: `${BASE}/login` });
    await sleep(900);
    const setup = [
      "localStorage.clear();",
      "localStorage.setItem('studia:onboarded','true');",
      "localStorage.setItem('studia:tour-completed','true');",
      "localStorage.setItem('studia:theme','light');",
      token ? `localStorage.setItem('studia:auth', ${JSON.stringify(token)});` : "",
    ].join(" ");
    await evaluate(setup);

    const routes = token ? [...AUTH_ROUTES, ...GUEST_ROUTES] : GUEST_ROUTES;
    let failed = 0;

    for (const route of routes) {
      exceptions = [];
      await send("Page.navigate", { url: `${BASE}${route.path}` });
      // 懒加载路由 + 数据请求需要一点时间：轮询直到主区域出现内容（最多 6s），避免冷启动误报。
      let info = null;
      for (let attempt = 0; attempt < 24; attempt += 1) {
        await sleep(250);
        info = await evaluate(`(() => {
          const main = document.querySelector('main');
          const text = (main ? main.innerText : document.body.innerText) || '';
          return {
            url: location.pathname + location.search,
            h1: document.querySelector('h1')?.textContent?.trim() || '',
            length: text.length,
            crashed: text.includes('这个页面出错了'),
            text,
          };
        })()`);
        if (info.crashed || info.length >= 40) break;
      }
      const problems = [];
      if (info.crashed) problems.push("出现错误边界卡片");
      if (exceptions.length > 0) problems.push(`未捕获异常: ${exceptions[0].split("\n")[0]}`);
      if (info.length < 40) problems.push(`页面内容过少(${info.length})`);
      if (route.expect && !info.text.includes(route.expect)) problems.push(`缺少文案「${route.expect}」`);
      if (route.title && !info.text.includes(route.title)) problems.push(`缺少标题「${route.title}」`);
      if (token && route.path !== "/qa" && !info.url.startsWith(route.path.split("?")[0])) {
        problems.push(`被重定向到 ${info.url}`);
      }
      if (problems.length > 0) {
        failed += 1;
        console.log(`FAIL ${route.path} → ${problems.join("；")}`);
      } else {
        console.log(`PASS ${route.path} → ${info.url} ${info.h1 ? `「${info.h1}」` : ""}`);
      }
    }

    console.log(`\n冒烟结果：${routes.length - failed}/${routes.length} 通过`);
    process.exitCode = failed === 0 ? 0 : 1;
  } finally {
    try {
      await ws?.close();
    } catch {
      /* ignore */
    }
    try {
      chrome.kill();
    } catch {
      /* ignore */
    }
    await sleep(250);
    fs.rmSync(PROFILE, { recursive: true, force: true });
  }
}

main().catch((error) => {
  console.error("FAIL 冒烟脚本异常：", error);
  process.exit(1);
});