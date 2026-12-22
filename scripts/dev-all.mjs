#!/usr/bin/env node
/** 开发环境一键启动：后端 (Axum @ 3001) + 前端 (Vite @ 1420)。`npm run tauri dev` 调用。 */

import { spawn, spawnSync } from "node:child_process";
import net from "node:net";
import path from "node:path";
import { fileURLToPath } from "node:url";

const IS_WIN = process.platform === "win32";

/** 后端监听地址，与 `server/src/main.rs` 的 BIND_ADDR 保持一致。 */
const SERVER_PORT = 3001;
const SERVER_HOST = "127.0.0.1";

/** 仓库根。开发期把数据目录钉在仓库根，避免 exe 在 target/debug/ 下锚到不同库。 */
const REPO_ROOT = fileURLToPath(new URL("..", import.meta.url));

/** 开发期后端环境变量：把数据目录钉在仓库根（SQLite 与 LanceDB）。 */
const SERVER_ENV = {
  LANCEDB_PATH: path.join(REPO_ROOT, "data", "lancedb"),
  STUDIA_DB_PATH: path.join(REPO_ROOT, "data", "studia.db"),
};

/** 子进程来源前缀配色（仅 TTY 下启用）。 */
const COLORS = { server: "\x1b[36m", web: "\x1b[35m", dev: "\x1b[90m" };
const RESET = "\x1b[0m";
const USE_COLOR = Boolean(process.stdout.isTTY);

/** 运行中的子进程登记表，用于统一清理。 */
const children = new Map();
let shuttingDown = false;

/** 统一格式的日志前缀，如 `[server] `。 */
function prefixOf(name) {
  const label = `[${name.padEnd(6)}]`;
  const color = COLORS[name];
  return USE_COLOR && color ? `${color}${label}${RESET}` : label;
}

function say(name, message) {
  process.stdout.write(`${prefixOf(name)} ${message}\n`);
}

/** 按行转发子进程输出，并补上前缀；跨 chunk 的残行做缓冲。 */
function forward(name, stream) {
  let rest = "";
  stream.setEncoding("utf8");
  stream.on("data", (chunk) => {
    rest += chunk;
    const lines = rest.split(/\r?\n/);
    rest = lines.pop() ?? "";
    for (const line of lines) {
      if (line.trim() === "") continue;
      process.stdout.write(`${prefixOf(name)} ${line}\n`);
    }
  });
  stream.on("end", () => {
    if (rest.trim() !== "") process.stdout.write(`${prefixOf(name)} ${rest}\n`);
    rest = "";
  });
}

/** 启动一个长驻子进程并纳入托管。`env` 为附加环境变量（覆盖同名项）。 */
function start(name, command, env = {}) {
  const child = spawn(command, {
    cwd: process.cwd(),
    env: { ...process.env, ...env },
    // Windows 下需要 shell 解析 `npm` / `cargo` 这类 .cmd 包装器。
    shell: true,
    stdio: ["ignore", "pipe", "pipe"],
    windowsHide: true,
    // POSIX 下独立进程组，便于整组发送信号；Windows 走 taskkill /T。
    detached: !IS_WIN,
  });

  children.set(name, child);
  forward(name, child.stdout);
  forward(name, child.stderr);

  child.on("error", (err) => {
    say(name, `启动失败：${err.message}`);
    children.delete(name);
    void shutdown(`无法启动 ${name}`);
  });

  child.on("exit", (code, signal) => {
    children.delete(name);
    if (shuttingDown) return;
    const how = signal ? `信号 ${signal}` : `退出码 ${code}`;
    say(name, `进程已结束（${how}）`);
    void shutdown(`${name} 退出`);
  });

  return child;
}

/** 终止子进程及其后代。 */
function killTree(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  if (IS_WIN) {
    spawnSync("taskkill", ["/pid", String(child.pid), "/T", "/F"], { stdio: "ignore" });
    return;
  }
  try {
    process.kill(-child.pid, "SIGTERM");
  } catch {
    try {
      child.kill("SIGTERM");
    } catch {
      /* 进程已退出 */
    }
  }
}

/** 关停全部子进程并退出。 */
async function shutdown(reason) {
  if (shuttingDown) return;
  shuttingDown = true;
  say("dev", `正在停止（${reason}）…`);
  for (const child of children.values()) killTree(child);
  children.clear();
  // 给 POSIX 下 SIGTERM 留出优雅退出的窗口；Windows 的 taskkill /F 已即时生效。
  await new Promise((resolve) => setTimeout(resolve, IS_WIN ? 0 : 800));
  process.exit(0);
}

/** 探测端口是否已被监听。 */
function isPortInUse(port, host) {
  return new Promise((resolve) => {
    const probe = net.createServer();
    probe.unref();
    probe.once("error", (err) => resolve(err.code === "EADDRINUSE"));
    probe.once("listening", () => probe.close(() => resolve(false)));
    probe.listen(port, host);
  });
}

async function main() {
  if (await isPortInUse(SERVER_PORT, SERVER_HOST)) {
    say("dev", `端口 ${SERVER_PORT} 已被占用，跳过后端启动（复用已有实例）`);
  } else {
    say("dev", `启动后端：cargo run -p server → http://${SERVER_HOST}:${SERVER_PORT}`);
    say("dev", `数据目录固定为仓库根：${SERVER_ENV.LANCEDB_PATH}`);
    start("server", "cargo run -p server", SERVER_ENV);
  }

  say("dev", "启动前端：npm run dev → http://localhost:1420");
  start("web", "npm run dev");
}

for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
  process.on(signal, () => {
    void shutdown(`收到 ${signal}`);
  });
}

// 父进程（Tauri CLI 或 shell）被强杀时可能不触发信号，用轮询兜底。
const parentPid = process.ppid;
setInterval(() => {
  try {
    process.kill(parentPid, 0);
  } catch {
    void shutdown("父进程已退出");
  }
}, 3000).unref();

// 最后一道保险：退出前同步清理残留子进程。
process.on("exit", () => {
  for (const child of children.values()) killTree(child);
});

main().catch((err) => {
  say("dev", `启动失败：${err?.message ?? err}`);
  process.exit(1);
});
