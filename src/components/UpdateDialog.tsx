import { Alert, Button, Modal, Progress } from "@mantine/core";
import {
  IconAlertCircle,
  IconCheck,
  IconDownload,
  IconRefresh,
} from "@tabler/icons-react";
import { useCallback, useEffect, useState } from "react";
import {
  checkForUpdate,
  installPendingUpdate,
  isUpdaterSupported,
  type AvailableUpdate,
  type UpdateProgress,
} from "../lib/updater";

type UpdateState =
  | { status: "idle" }
  | { status: "checking" }
  | { status: "uptodate" }
  | { status: "available"; info: AvailableUpdate }
  | { status: "installing"; info: AvailableUpdate; progress: UpdateProgress }
  | { status: "error"; message: string };

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** 全局检查更新弹窗：由侧栏公共按钮打开，检查 GitHub Releases 并安装新版本。 */
export default function UpdateDialog({
  opened,
  onClose,
}: {
  opened: boolean;
  onClose: () => void;
}) {
  const [version, setVersion] = useState<string | null>(null);
  const [state, setState] = useState<UpdateState>({ status: "idle" });
  const supported = isUpdaterSupported();

  useEffect(() => {
    let cancelled = false;
    void (async () => {
      try {
        const { getVersion } = await import("@tauri-apps/api/app");
        const value = await getVersion();
        if (!cancelled) setVersion(value);
      } catch {
        if (!cancelled) setVersion(null);
      }
    })();
    return () => {
      cancelled = true;
    };
  }, []);

  const runCheck = useCallback(async () => {
    if (!supported) {
      setState({ status: "error", message: "仅安装后的桌面应用支持应用内更新" });
      return;
    }
    setState({ status: "checking" });
    try {
      const info = await checkForUpdate();
      if (info) {
        setState({ status: "available", info });
      } else {
        setState({ status: "uptodate" });
      }
    } catch (error) {
      setState({ status: "error", message: describe(error) });
    }
  }, [supported]);

  // 每次打开弹窗都重新检查一次，保证能看到刚刚发布的新版本。
  useEffect(() => {
    if (!opened) return;
    setState((prev) => (prev.status === "installing" ? prev : { status: "checking" }));
    if (!supported) {
      setState({ status: "error", message: "仅安装后的桌面应用支持应用内更新" });
      return;
    }
    let cancelled = false;
    void (async () => {
      try {
        const info = await checkForUpdate();
        if (cancelled) return;
        if (info) {
          setState({ status: "available", info });
        } else {
          setState({ status: "uptodate" });
        }
      } catch (error) {
        if (!cancelled) setState({ status: "error", message: describe(error) });
      }
    })();
    return () => {
      cancelled = true;
    };
  }, [opened, supported]);

  const install = async (info: AvailableUpdate) => {
    setState({
      status: "installing",
      info,
      progress: { phase: "downloading", downloaded: 0 },
    });
    try {
      await installPendingUpdate((progress) => {
        setState({ status: "installing", info, progress });
      });
    } catch (error) {
      setState({ status: "error", message: describe(error) });
    }
  };

  const installing = state.status === "installing";

  return (
    <Modal
      opened={opened}
      onClose={() => {
        if (!installing) onClose();
      }}
      title="检查更新"
      centered
      size="md"
    >
      <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
        <div
          style={{
            display: "flex",
            alignItems: "center",
            justifyContent: "space-between",
            gap: 12,
            padding: "10px 12px",
            borderRadius: 10,
            background: "var(--surface-2, rgba(127,127,127,0.06))",
            fontSize: 13,
          }}
        >
          <span className="ls-muted">当前版本</span>
          <strong style={{ color: "var(--ink)" }}>v{version ?? "—"}</strong>
        </div>

        {state.status === "checking" && (
          <div className="ls-muted" style={{ display: "flex", alignItems: "center", gap: 8 }}>
            <IconRefresh size={15} stroke={1.9} />
            正在连接 GitHub 检查最新版本…
          </div>
        )}

        {state.status === "uptodate" && (
          <Alert color="green" variant="light" icon={<IconCheck size={16} />}>
            当前已是最新版本{version ? ` v${version}` : ""}。
          </Alert>
        )}

        {state.status === "error" && (
          <>
            <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
              检查或更新失败：{state.message}
            </Alert>
            <Button
              variant="default"
              size="sm"
              leftSection={<IconRefresh size={14} stroke={1.9} />}
              onClick={() => void runCheck()}
            >
              重新检查
            </Button>
          </>
        )}

        {state.status === "available" && (
          <>
            <Alert color="blue" variant="light" icon={<IconDownload size={16} />}>
              <div style={{ fontWeight: 600, fontSize: 13.5 }}>
                发现新版本 v{state.info.version}
              </div>
              <div className="ls-muted" style={{ fontSize: 12, marginTop: 2 }}>
                当前版本 v{state.info.currentVersion}
              </div>
              {state.info.body && (
                <div
                  style={{
                    marginTop: 8,
                    fontSize: 12.5,
                    lineHeight: 1.6,
                    whiteSpace: "pre-wrap",
                    maxHeight: 160,
                    overflow: "auto",
                  }}
                >
                  {state.info.body}
                </div>
              )}
            </Alert>
            <div style={{ display: "flex", gap: 8, justifyContent: "flex-end" }}>
              <Button variant="default" size="sm" onClick={onClose}>
                稍后
              </Button>
              <Button
                size="sm"
                leftSection={<IconDownload size={14} stroke={1.9} />}
                onClick={() => void install(state.info)}
              >
                下载并安装
              </Button>
            </div>
          </>
        )}

        {state.status === "installing" && (
          <>
            <div style={{ fontSize: 13, color: "var(--ink)" }}>
              {state.progress.phase === "downloading" &&
                (state.progress.percent !== undefined
                  ? `正在下载 v${state.info.version}：${state.progress.percent}%`
                  : `正在下载 v${state.info.version}…`)}
              {state.progress.phase === "installing" &&
                `v${state.info.version} 下载完成，正在安装，应用即将自动重启…`}
              {state.progress.phase === "done" &&
                `v${state.info.version} 已安装，正在重启应用…`}
            </div>
            <Progress
              value={state.progress.percent ?? 100}
              animated={state.progress.percent === undefined}
              size="sm"
              radius="xl"
            />
            <div className="ls-muted" style={{ fontSize: 12 }}>
              下载期间请保持网络畅通，安装时应用会自动退出并重新打开，请不要手动关闭窗口。
            </div>
          </>
        )}

        {state.status === "idle" && (
          <Button
            size="sm"
            leftSection={<IconRefresh size={14} stroke={1.9} />}
            onClick={() => void runCheck()}
          >
            检查更新
          </Button>
        )}

        {!supported && (
          <div className="ls-muted" style={{ fontSize: 12 }}>
            浏览器预览不提供应用内更新，请安装桌面版后使用。
          </div>
        )}
      </div>
    </Modal>
  );
}