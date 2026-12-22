import { Button, Collapse, Loader } from "@mantine/core";
import {
  IconCheck,
  IconCopy,
  IconListSearch,
  IconNotebook,
  IconPlugConnected,
  IconRefresh,
  IconSparkles,
} from "@tabler/icons-react";
import { useState } from "react";
import { MAX_RETRIES, type ChatMessage } from "../../types/message";
import DebugPanel from "../chat/DebugPanel";
import CitationList from "./CitationList";
import MarkdownBody from "./MarkdownBody";
import RetrievalTrace from "./RetrievalTrace";

export interface MessageAIProps {
  message: ChatMessage;
  /** 重新生成该条回答（传入本条消息 id）；错误态「重试」同样走这里。 */
  onRetry?: (messageId?: string) => void;
  onOpen?: (id: string) => void;
  /** 该条 AI 消息对应的用户提问；取不到则不渲染检索调试。 */
  userQuery?: string;
  /** 一键把「提问 + 本回答」收录进错题本；未提供则不显示该操作。 */
  onCollect?: (question: string, answer: string) => Promise<void>;
}

/** AI 消息：头像 + 正文 + 上标引用 + 底部操作行（来源 / 复制 / 收录错题 / 重新生成 / 检索详情）。 */
export default function MessageAI({ message, onRetry, onOpen, userQuery, onCollect }: MessageAIProps) {
  const streaming = message.status === "streaming";
  const reconnecting = message.status === "reconnecting";
  const failed = message.status === "error";
  const done = message.status === "done";

  const debugQuery = done ? (userQuery ?? "").trim() : "";
  const citations = message.citations ?? [];
  const hasCitations = citations.length > 0;

  const [sourcesOpen, setSourcesOpen] = useState(false);
  const [detailsOpen, setDetailsOpen] = useState(false);
  const [debugMounted, setDebugMounted] = useState(false);
  const [copied, setCopied] = useState(false);
  const [collecting, setCollecting] = useState(false);
  const [collected, setCollected] = useState(false);

  const collect = async () => {
    if (!onCollect || debugQuery === "" || collecting || collected) return;
    setCollecting(true);
    try {
      await onCollect(debugQuery, message.text);
      setCollected(true);
    } catch {
      // 失败提示由 onCollect 的调用方负责（notifications）。
    } finally {
      setCollecting(false);
    }
  };

  const copy = () => {
    if (!message.text) return;
    void navigator.clipboard?.writeText(message.text).then(
      () => {
        setCopied(true);
        window.setTimeout(() => setCopied(false), 1600);
      },
      () => undefined,
    );
  };

  return (
    <div className="ls-msg ls-msg-ai">
      <div className="ls-ai-avatar" aria-hidden>
        <IconSparkles size={15} stroke={1.9} />
      </div>

      <div className="ls-ai-main">
        {failed ? (
          <div className="ls-error">
            <div className="ls-error-msg">{message.error}</div>
            <Button
              variant="light"
              color="red"
              size="compact-xs"
              mt={8}
              leftSection={<IconRefresh size={13} stroke={2} />}
              onClick={() => onRetry?.(message.id)}
            >
              重试
            </Button>
          </div>
        ) : reconnecting ? (
          <div className="ls-body">
            <span style={{ display: "inline-flex", alignItems: "center", gap: 8 }}>
              <IconPlugConnected size={14} color="var(--ink-3)" />
              <Loader size={14} />
              <span style={{ fontSize: 13.5, color: "var(--ink-2)" }}>
                连接中断，正在重连（{message.retryCount ?? 1}/{MAX_RETRIES}）…
              </span>
            </span>
          </div>
        ) : streaming && message.text === "" ? (
          <div className="ls-body" aria-label="正在生成回答">
            <span className="ls-typing" aria-hidden>
              <i />
              <i />
              <i />
            </span>
          </div>
        ) : (
          <div className="ls-body">
            <MarkdownBody content={message.text} citations={message.citations} onOpen={onOpen} />
            {streaming && <span className="ls-caret" aria-hidden />}
          </div>
        )}

        {done && (
          <div className="ls-answer-foot">
            {hasCitations && (
              <button
                type="button"
                className="ls-act"
                data-open={sourcesOpen}
                onClick={() => setSourcesOpen((v) => !v)}
              >
                <IconListSearch size={14} stroke={1.8} />
                来源 {citations.length}
              </button>
            )}
            <button type="button" className="ls-act" onClick={copy}>
              {copied ? <IconCheck size={14} stroke={1.8} /> : <IconCopy size={14} stroke={1.8} />}
              {copied ? "已复制" : "复制"}
            </button>
            {onCollect && debugQuery !== "" && (
              <button
                type="button"
                className="ls-act"
                data-open={collected}
                disabled={collecting || collected}
                onClick={() => void collect()}
              >
                {collected ? (
                  <IconCheck size={14} stroke={1.8} />
                ) : (
                  <IconNotebook size={14} stroke={1.8} />
                )}
                {collected ? "已收录错题" : collecting ? "收录中…" : "收录错题"}
              </button>
            )}
            {onRetry && (
              <button type="button" className="ls-act" onClick={() => onRetry?.(message.id)}>
                <IconRefresh size={14} stroke={1.8} />
                重新生成
              </button>
            )}
            {debugQuery !== "" && (
              <button
                type="button"
                className="ls-act"
                data-open={detailsOpen}
                onClick={() => {
                  setDetailsOpen((v) => !v);
                  setDebugMounted(true);
                }}
              >
                <IconListSearch size={14} stroke={1.8} />
                检索详情
              </button>
            )}
          </div>
        )}

        {done && hasCitations && (
          <Collapse expanded={sourcesOpen}>
            <CitationList citations={citations} onOpen={onOpen} />
          </Collapse>
        )}

        {done && debugQuery !== "" && (
          <Collapse expanded={detailsOpen}>
            <div className="ls-card ls-card-pad-sm" style={{ marginTop: 8 }}>
              {message.trace !== undefined && <RetrievalTrace trace={message.trace} />}
              {debugMounted && (
                <DebugPanel
                  query={debugQuery}
                  collectionId={message.collectionId ?? null}
                  onOpenChunk={(id) => onOpen?.(id)}
                />
              )}
            </div>
          </Collapse>
        )}
      </div>
    </div>
  );
}