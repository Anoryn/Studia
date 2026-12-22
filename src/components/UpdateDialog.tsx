import { Alert, Button, Modal, Progress } from "@mantine/core";
import {
  IconAlertCircle,
  IconCheck,
  IconDownload,
  IconRefresh,
  IconSparkles,
} from "@tabler/icons-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { UPDATE_ANNOUNCEMENTS } from "../lib/changelog";
import { parseReleaseNotes } from "../lib/releaseNotes";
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

function Notes({ markdown }: { markdown: string }) {
  const sections = useMemo(() => parseReleaseNotes(markdown), [markdown]);
  if (sections.length === 0) return null;
  return (
    <div className="ls-release-notes">
      {sections.map((section) => (
        <section key={section.title} className="ls-release-section">
          <div className="ls-release-section-title">{section.title}</div>
          <ul className="ls-release-list">
            {section.items.map((item, index) => (
              <li key={`${section.title}-${index}`}>{item}</li>
            ))}
          </ul>
        </section>
      ))}
    </div>
  );
}

/** 检查更新弹窗：先看「这一版改了什么」，再决定是否下载安装。 */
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
      setState(info ? { status: "available", info } : { status: "uptodate" });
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
        setState(info ? { status: "available", info } : { status: "uptodate" });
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
  const latestLocal = UPDATE_ANNOUNCEMENTS[0];
  const fallbackNotes = latestLocal
    ? `## ${latestLocal.title}\n${latestLocal.summary}\n${latestLocal.highlights.map((item) => `- ${item}`).join("\n")}`
    : "";

  return (
    <Modal
      opened={opened}
      onClose={() => {
        if (!installing) onClose();
      }}
      title="软件更新"
      centered
      size="lg"
      classNames={{ content: "ls-update-dialog", header: "ls-update-dialog-header" }}
    >
      <div className="ls-update-body">
        <div className="ls-update-version-row">
          <div>
            <div className="ls-update-version-label">当前版本</div>
            <div className="ls-update-version-value">Studia v{version ?? "—"}</div>
          </div>
          {state.status === "available" && (
            <span className="ls-update-badge">
              <IconSparkles size={13} stroke={2} />
              新版本 v{state.info.version}
            </span>
          )}
        </div>

        {state.status === "checking" && (
          <div className="ls-update-checking">
            <IconRefresh size={16} stroke={1.9} className="ls-update-spin" />
            正在获取最新版本信息…
          </div>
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
            <div className="ls-update-release-head">
              <div className="ls-update-release-title">v{state.info.version} 更新内容</div>
              <div className="ls-update-release-sub">
                当前 v{state.info.currentVersion}
                {state.info.date ? ` · 发布于 ${state.info.date.slice(0, 10)}` : ""}
              </div>
            </div>
            <Notes markdown={state.info.body?.trim() ? state.info.body : fallbackNotes} />
            <div className="ls-update-actions">
              <Button variant="default" size="sm" onClick={onClose}>
                稍后再说
              </Button>
              <Button
                radius="xl"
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
            <div className="ls-update-release-head">
              <div className="ls-update-release-title">正在更新到 v{state.info.version}</div>
              <div className="ls-update-release-sub">
                {state.progress.phase === "downloading" &&
                  (state.progress.percent !== undefined
                    ? `已下载 ${state.progress.percent}%`
                    : "正在下载安装包…")}
                {state.progress.phase === "installing" && "下载完成，正在安装，应用即将自动重启…"}
                {state.progress.phase === "done" && "安装完成，正在重启应用…"}
              </div>
            </div>
            <Progress
              value={state.progress.percent ?? 100}
              animated={state.progress.percent === undefined}
              size="sm"
              radius="xl"
            />
            <div className="ls-update-hint">
              安装时应用会自动退出并重新打开，请保持网络畅通，不要手动关闭窗口。
            </div>
          </>
        )}

        {state.status === "uptodate" && (
          <>
            <Alert
              color="green"
              variant="light"
              icon={<IconCheck size={16} />}
              className="ls-update-ok"
            >
              当前已是最新版本{version ? ` v${version}` : ""}。
            </Alert>
            {latestLocal && (
              <>
                <div className="ls-update-release-head">
                  <div className="ls-update-release-title">
                    最近更新 · v{latestLocal.version} {latestLocal.title}
                  </div>
                  <div className="ls-update-release-sub">{latestLocal.summary}</div>
                </div>
                <Notes markdown={fallbackNotes} />
              </>
            )}
          </>
        )}

        {state.status === "idle" && (
          <Button
            radius="xl"
            size="sm"
            leftSection={<IconRefresh size={14} stroke={1.9} />}
            onClick={() => void runCheck()}
          >
            检查更新
          </Button>
        )}

        {!supported && (
          <div className="ls-update-hint">浏览器预览不提供应用内更新，请安装桌面版后使用。</div>
        )}
      </div>
    </Modal>
  );
}