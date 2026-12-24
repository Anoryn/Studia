import { ActionIcon, Textarea, Button } from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconArrowUp,
  IconPaperclip,
  IconPhoto,
  IconPlayerStop,
  IconX,
} from "@tabler/icons-react";
import { useEffect, useRef, useState, type ClipboardEvent } from "react";
import { ingestPath } from "../../lib/api";
import { fileToImageDataUrl } from "../../lib/image";


export interface ComposerProps {
  streaming: boolean;
  reconnecting?: boolean;
  disabled?: boolean;
  onSend: (text: string, image?: string) => void;
  onStop: () => void;
  /** 该值变化时把焦点拉回输入框（传 currentSessionId 即可）。 */
  focusToken?: string | null;
  /** 外部指定的草稿，例如首页的示例问题。 */
  initialValue?: string;
}

/** 输入区：上下两行分别用于编辑与附件操作。
 *  支持附一张图片（按钮选择或直接 Ctrl+V 粘贴截图），随问题一起发给本地视觉模型。 */
export default function Composer({
  streaming,
  reconnecting = false,
  disabled = false,
  onSend,
  onStop,
  focusToken,
  initialValue,
}: ComposerProps) {
  const [value, setValue] = useState("");
  const [image, setImage] = useState<string | null>(null);
  const [isUploading, setUploading] = useState(false);
  const [imageBusy, setImageBusy] = useState(false);
  const inputRef = useRef<HTMLTextAreaElement>(null);
  const fileInputRef = useRef<HTMLInputElement>(null);
  // 重连期间仍处于一次生成流程中：必须禁用输入与发送，并保留「停止」按钮，
  // 否则用户提交的内容会被 useQueryStream 直接忽略、输入框又被清空。
  const generating = streaming || reconnecting;
  const busy = generating || disabled || isUploading || imageBusy;
  const canSend = (value.trim().length > 0 || image !== null) && !busy;

  useEffect(() => {
    if (initialValue !== undefined) setValue(initialValue);
  }, [initialValue]);

  useEffect(() => {
    if (focusToken != null) inputRef.current?.focus();
  }, [focusToken]);

  const submit = () => {
    if (!canSend) return;
    onSend(value, image ?? undefined);
    setValue("");
    setImage(null);
  };

  const loadImageFile = async (file: File) => {
    if (imageBusy) return;
    setImageBusy(true);
    try {
      setImage(await fileToImageDataUrl(file));
    } catch (error) {
      notifications.show({
        title: "图片无法使用",
        message: error instanceof Error ? error.message : String(error),
        color: "red",
      });
    } finally {
      setImageBusy(false);
    }
  };

  /** 从剪贴板粘贴截图 / 图片。 */
  const handlePaste = (event: ClipboardEvent<HTMLDivElement>) => {
    if (busy || imageBusy) return;
    const items = event.clipboardData?.items;
    if (!items) return;
    for (const item of Array.from(items)) {
      if (item.kind === "file" && item.type.startsWith("image/")) {
        const file = item.getAsFile();
        if (file !== null) {
          event.preventDefault();
          void loadImageFile(file);
          break;
        }
      }
    }
  };

  /** 打开原生对话框 → 摄入 → 通知反馈。 */
  const handleAttach = async () => {
    if (isUploading) return;
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const selected = await open({
        multiple: false,
        filters: [
          { name: "文档或图片", extensions: ["md", "txt", "pdf", "docx", "pptx", "xlsx", "png", "jpg", "jpeg", "webp"] },
        ],
      });
      if (!selected) return;

      const filePath = typeof selected === "string" ? selected : selected[0];
      if (!filePath) return;

      setUploading(true);
      const result = await ingestPath(filePath);

      const failedCount = result.failed_files?.length ?? 0;
      if (result.chunks > 0) {
        notifications.show({
          message: `已索引 ${result.source} · ${result.chunks} 个片段`,
          color: "green",
        });
      }
      if (failedCount > 0) {
        const names = result.failed_files!.map((f) => f.source).join("、");
        notifications.show({
          message: `部分文件解析失败：${names}`,
          color: "yellow",
        });
      }
      if (result.chunks === 0 && failedCount === 0) {
        notifications.show({
          message: `${result.source} 没有可索引的内容`,
          color: "yellow",
        });
      }
    } catch (error) {
      console.error("[composer] attach failed:", error);
      notifications.show({
        title: "文件上传失败",
        message: error instanceof Error ? error.message : String(error),
        color: "red",
      });
    } finally {
      setUploading(false);
    }
  };

  return (
    <div className="ls-composer" onPaste={handlePaste}>
      {image !== null && (
        <div className="ls-composer-preview">
          <div className="ls-composer-thumb">
            <img src={image} alt="待发送图片预览" />
            <button
              type="button"
              className="ls-composer-thumb-remove"
              aria-label="移除图片"
              disabled={streaming}
              onClick={() => setImage(null)}
            >
              <IconX size={11} stroke={2.4} />
            </button>
          </div>
          <span className="ls-composer-preview-text">
            图片将随问题一起发送，AI 会先识别图中内容再作答
          </span>
        </div>
      )}

      <div data-tour="chat-input">
          <Textarea
            ref={inputRef}
            variant="unstyled"
            autosize
            minRows={1}
            maxRows={6}
            disabled={busy}
            placeholder={
              reconnecting
                ? "重连中…"
                : streaming
                  ? "生成中…"
                  : disabled
                    ? "正在载入会话…"
                    : image !== null
                      ? "补充你的问题（可留空，直接让 AI 识别并解答图片）…"
                      : "输入问题，或粘贴题目截图…"
            }
            aria-label="提问输入框"
            value={value}
            onChange={(event) => setValue(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                event.preventDefault();
                submit();
              }
            }}
            styles={{
              root: { flex: 1 },
              input: {
                fontSize: 16,
                lineHeight: 1.6,
                padding: "8px 0",
                maxHeight: 160,
                color: "var(--ink)",
              },
            }}
          />
        </div>

        <input
          ref={fileInputRef}
          type="file"
          accept="image/png,image/jpeg,image/webp"
          hidden
          onChange={(event) => {
            const file = event.currentTarget.files?.[0];
            event.currentTarget.value = "";
            if (file !== undefined) void loadImageFile(file);
          }}
        />

      <div className="ls-composer-row">
        <span data-tour="chat-attach">
          <Button
            variant="subtle"
            size="compact-sm"
            aria-label="上传文档或图片到知识库"
            title="上传文档或图片到知识库"
            leftSection={<IconPaperclip size={18} stroke={1.7} />}
            loading={isUploading}
            onClick={() => void handleAttach()}
          >添加资料</Button>
        </span>
        <Button
          variant="subtle"
          size="compact-sm"
          aria-label="添加图片（可粘贴截图）"
          title="随问题发送一张图片，也可以直接粘贴截图"
          leftSection={<IconPhoto size={18} stroke={1.7} />}
          loading={imageBusy}
          disabled={busy}
          onClick={() => fileInputRef.current?.click()}
        >图片提问</Button>
        <span className="enter-hint">Enter 发送</span>

        {generating ? (
          <ActionIcon
            className="ls-send"
            variant="default"
            size={38}
            radius="xl"
            aria-label="停止"
            onClick={onStop}
          >
            <IconPlayerStop size={14} stroke={2.2} />
          </ActionIcon>
        ) : (
          <ActionIcon
            className="ls-send"
            variant="filled"
            color="brand"
            size={38}
            radius="xl"
            aria-label="发送"
            onClick={submit}
            disabled={!canSend}
          >
            <IconArrowUp size={20} stroke={2.4} />
          </ActionIcon>
        )}
      </div>
    </div>
  );
}
