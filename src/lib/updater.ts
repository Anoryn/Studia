import type { Update } from "@tauri-apps/plugin-updater";

export interface AvailableUpdate {
  currentVersion: string;
  version: string;
  date?: string;
  body?: string;
}

export interface UpdateProgress {
  phase: "downloading" | "installing" | "done";
  downloaded: number;
  total?: number;
  percent?: number;
}

/** 是否运行在 Tauri 桌面壳内（浏览器里没有原生更新插件）。 */
export function isUpdaterSupported(): boolean {
  return (
    typeof window !== "undefined" &&
    ("__TAURI_INTERNALS__" in window || "__TAURI__" in window)
  );
}

let pendingUpdate: Update | null = null;
let startupCheck: Promise<AvailableUpdate | null> | null = null;

function toAvailable(update: Update): AvailableUpdate {
  return {
    currentVersion: update.currentVersion,
    version: update.version,
    ...(update.date ? { date: update.date } : {}),
    ...(update.body ? { body: update.body } : {}),
  };
}

/** 检查 GitHub Releases 上是否有新版本（latest.json 由 tauri-action 发布）。 */
export async function checkForUpdate(): Promise<AvailableUpdate | null> {
  if (!isUpdaterSupported()) return null;
  const { check } = await import("@tauri-apps/plugin-updater");
  const update = await check({ timeout: 20_000 });
  pendingUpdate = update;
  return update ? toAvailable(update) : null;
}

/** 应用启动时只自动检查一次，避免 React 严格模式重复请求 GitHub。 */
export function checkForUpdateOnStartup(): Promise<AvailableUpdate | null> {
  if (!startupCheck) {
    startupCheck = checkForUpdate().catch((error) => {
      startupCheck = null;
      throw error;
    });
  }
  return startupCheck;
}

/** 下载并安装已发现的更新；Windows 安装阶段应用会自动退出并重新拉起。 */
export async function installPendingUpdate(
  onProgress: (progress: UpdateProgress) => void,
): Promise<void> {
  const update = pendingUpdate ?? (await checkForUpdate().then(() => pendingUpdate));
  if (!update) throw new Error("没有可安装的更新，请重新检查更新");

  let downloaded = 0;
  let total: number | undefined;
  onProgress({ phase: "downloading", downloaded: 0 });

  await update.download((event) => {
    if (event.event === "Started") {
      total = event.data.contentLength;
      onProgress({ phase: "downloading", downloaded, total, percent: 0 });
    } else if (event.event === "Progress") {
      downloaded += event.data.chunkLength;
      const percent =
        total && total > 0 ? Math.min(99, Math.round((downloaded / total) * 100)) : undefined;
      onProgress({
        phase: "downloading",
        downloaded,
        ...(total !== undefined ? { total } : {}),
        ...(percent !== undefined ? { percent } : {}),
      });
    } else {
      onProgress({
        phase: "installing",
        downloaded,
        ...(total !== undefined ? { total } : {}),
        percent: 100,
      });
    }
  });

  // 安装前先停掉本机后端与模型进程：Windows 上它们会锁住 server.exe，导致安装包无法覆盖文件。
  try {
    const { invoke } = await import("@tauri-apps/api/core");
    await invoke("prepare_for_update");
  } catch {
    // 旧版壳没有该 command 时继续尝试安装（安装包自身也有兜底清理）。
  }

  onProgress({
    phase: "installing",
    downloaded,
    ...(total !== undefined ? { total } : {}),
    percent: 100,
  });

  try {
    await update.install();
  } catch (error) {
    // 安装前已停掉后端与模型进程：安装失败时必须尝试恢复本地服务，否则界面会一直连不上后端。
    let resumed = false;
    try {
      const { invoke } = await import("@tauri-apps/api/core");
      resumed = Boolean(await invoke<boolean>("resume_services_after_update_failure"));
    } catch {
      // 旧版壳没有恢复命令时只能提示手动重启。
    }
    const detail = error instanceof Error ? error.message : String(error);
    throw new Error(
      resumed
        ? `安装更新失败：${detail}（已恢复本地服务）`
        : `安装更新失败：${detail}（请手动重启应用）`,
    );
  }

  pendingUpdate = null;
  onProgress({
    phase: "done",
    downloaded,
    ...(total !== undefined ? { total } : {}),
    percent: 100,
  });

  // Windows 安装时应用通常已被退出；非 Windows / 未自动退出时手动重启。
  try {
    const { relaunch } = await import("@tauri-apps/plugin-process");
    await relaunch();
  } catch {
    // 应用已退出或正处于退出流程，忽略重启错误。
  }
}