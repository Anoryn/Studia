import { Button, Loader } from "@mantine/core";
import { IconFileUpload, IconFolderOpen } from "@tabler/icons-react";
import { useEffect, useRef, useState } from "react";

export interface DropZoneProps {
  onIngest: (paths: string[]) => void;
  busy?: boolean;
  busyLabel?: string;
  /** 当前集合展示名；不传则不显示该行。 */
  collectionLabel?: string;
  /** true：页面已有文档，收成一条紧凑工具栏；false：空态大拖拽区。 */
  compact?: boolean;
  /** 从首页入口导航时自动打开文件选择器。 */
  autoOpen?: boolean;
  onAutoOpen?: () => void;
}

const DOC_EXTENSIONS = ["md", "txt", "pdf", "docx", "pptx", "xlsx", "png", "jpg", "jpeg", "webp"];

/** 拖拽区 + 文件按钮，均产出绝对路径。Tauri 拦截 OS 拖拽，高亮走 Tauri 事件。 */
export default function DropZone({
  onIngest,
  busy,
  busyLabel,
  collectionLabel,
  compact = false,
  autoOpen = false,
  onAutoOpen,
}: DropZoneProps) {
  const [dragging, setDragging] = useState(false);
  const [dragUnavailable, setDragUnavailable] = useState(false);
  const [pickHint, setPickHint] = useState<string | null>(null);
  const autoOpened = useRef(false);

  const latest = useRef({ onIngest, busy });
  useEffect(() => {
    latest.current = { onIngest, busy };
  });

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;

    const attach = async () => {
      try {
        const { getCurrentWebview } = await import("@tauri-apps/api/webview");
        const stop = await getCurrentWebview().onDragDropEvent((event) => {
          const payload = event.payload;
          if (payload.type === "enter" || payload.type === "over") {
            setDragging(true);
            return;
          }
          setDragging(false);
          if (payload.type !== "drop") return;
          if (latest.current.busy) return;
          if (payload.paths.length > 0) latest.current.onIngest(payload.paths);
        });
        if (disposed) stop();
        else unlisten = stop;
      } catch {
        if (!disposed) setDragUnavailable(true);
      }
    };

    void attach();
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const pickFiles = async () => {
    if (busy) return;
    setPickHint(null);
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const picked = await open({
        multiple: true,
        filters: [{ name: "文档与图片", extensions: DOC_EXTENSIONS }],
      });
      if (picked === null) return;
      const paths: string[] = Array.isArray(picked) ? picked : [picked];
      if (paths.length > 0) onIngest(paths);
    } catch (error) {
      console.warn("[documents] 文件选择器不可用：", error);
      setPickHint("仅桌面端支持文件选择，请在 Studia 窗口内使用");
    }
  };

  useEffect(() => {
    if (!autoOpen) {
      autoOpened.current = false;
      return;
    }
    if (autoOpened.current) return;
    autoOpened.current = true;
    onAutoOpen?.();
    void pickFiles();
  }, [autoOpen]);

  if (compact) {
    return (
      <div className="ls-dropzone" data-dragging={dragging ? "true" : undefined}>
        <div className="ls-dropzone-bar">
          <IconFileUpload size={17} stroke={1.7} color={dragging ? "var(--brand)" : "var(--ink-3)"} />
          <div className="ls-dropzone-bar-text">
            {busy ? (
              <>正在索引：{busyLabel ?? "处理中…"}</>
            ) : dragging ? (
              "松开即开始索引"
            ) : (
              <>
                把 .md / .txt / .pdf / .docx / .pptx / .xlsx / 图片拖到这里，或点击右侧上传
                {collectionLabel !== undefined && (
                  <span style={{ color: "var(--ink-3)" }}> · 写入集合：{collectionLabel}</span>
                )}
              </>
            )}
          </div>
          <Button
            variant="default"
            size="compact-sm"
            disabled={busy}
            loading={busy}
            leftSection={<IconFolderOpen size={14} stroke={1.9} />}
            onClick={() => void pickFiles()}
          >
            上传资料
          </Button>
        </div>
        {(pickHint !== null || (dragUnavailable && !busy)) && (
          <div className="ls-muted" style={{ padding: "0 14px 10px" }}>
            {pickHint ?? "当前环境不支持系统拖拽，请点击「上传资料」选择文件"}
          </div>
        )}
      </div>
    );
  }

  return (
    <div className="ls-dropzone" data-dragging={dragging ? "true" : undefined}>
      <div className="ls-dropzone-hero">
        <div className="ls-dropzone-hero-icon">
          {busy ? <Loader size={18} /> : <IconFileUpload size={21} stroke={1.7} />}
        </div>
        <div className="ls-dropzone-hero-title">
          {busy
            ? `正在索引 ${busyLabel ?? ""}…`
            : dragging
              ? "松开即开始索引"
              : "把学习资料拖到这里"}
        </div>
        <div className="ls-dropzone-hero-sub">
          {busy
            ? "嵌入与写入是同步的，期间请勿重复拖入"
            : "支持 .md / .txt / .pdf / .docx / .pptx / .xlsx，以及 .png / .jpg / .webp 图片（用本地视觉模型识别图中文字）。也可以直接拖入整个目录，索引完成后就能在「对话」里检索引用。"}
        </div>
        {collectionLabel !== undefined && (
          <div className="ls-muted" style={{ marginTop: 2 }}>
            当前写入集合：{collectionLabel}
          </div>
        )}
        {!busy && (
          <Button
            variant="light"
            size="sm"
            mt={10}
            leftSection={<IconFolderOpen size={15} stroke={1.9} />}
            onClick={() => void pickFiles()}
          >
            选择文件
          </Button>
        )}
        {(pickHint !== null || dragUnavailable) && !busy && (
          <div className="ls-muted" style={{ marginTop: 6 }}>
            {pickHint ?? "当前环境不支持系统拖拽，请点击「选择文件」"}
          </div>
        )}
      </div>
    </div>
  );
}
