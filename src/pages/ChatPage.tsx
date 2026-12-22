import { Button } from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconArrowDown,
  IconBook2,
  IconChecklist,
  IconColumns2,
  IconPlus,
  IconWand,
} from "@tabler/icons-react";
import { useCallback, useEffect, useMemo, useRef, useState, type ComponentType } from "react";
import BrandMark from "../components/BrandMark";
import Composer from "../components/composer/Composer";
import ChunkDrawer from "../components/message/ChunkDrawer";
import MessageAI from "../components/message/MessageAI";
import MessageUser from "../components/message/MessageUser";
import { MSG_GAP, useChatVirtualizer } from "../components/chat/useChatVirtualizer";
import { useQueryStream } from "../hooks/useQueryStream";
import { createMistake, weakPoints } from "../lib/studyApi";
import { useAuthStore } from "../stores/authStore";
import { useHistoryStore } from "../stores/historyStore";

/** 距底部多近算「贴着底」（px）：此范围内流式更新才跟随滚底。 */
const NEAR_BOTTOM_PX = 100;

interface Suggestion {
  icon: ComponentType<{ size?: number; stroke?: number }>;
  title: string;
  sub: string;
  prompt: string;
}

const SUGGESTIONS: Suggestion[] = [
  {
    icon: IconBook2,
    title: "总结这份资料的核心概念",
    sub: "快速建立知识框架",
    prompt: "请总结当前知识库资料的核心概念，并列出关键要点。",
  },
  {
    icon: IconColumns2,
    title: "对比两个容易混淆的知识点",
    sub: "找出差异与适用条件",
    prompt: "帮我对比资料中两个容易混淆的知识点，说明它们的区别和各自适用的条件。",
  },
  {
    icon: IconChecklist,
    title: "出 3 道练习题并附答案解析",
    sub: "检验是否真的掌握",
    prompt: "根据当前知识库内容出 3 道练习题，并给出答案和解析。",
  },
];

/** 登录后按「未掌握薄弱点」定制建议问题：前两张按薄弱点出题，第三张保留通用总结。 */
function suggestionsFromWeakPoints(names: string[]): Suggestion[] {
  if (names.length === 0) return SUGGESTIONS;
  const personalized: Suggestion[] = names.slice(0, 2).map((name) => ({
    icon: IconWand,
    title: `针对「${name}」出 3 道练习题`,
    sub: "按你的薄弱点生成，附答案解析",
    prompt: `请针对我的薄弱点「${name}」出 3 道由易到难的练习题，并给出答案和详细解析。若知识库中有相关资料，请优先依据资料并标注引用。`,
  }));
  return [...personalized, SUGGESTIONS[0]].slice(0, 3);
}

/** 对话页：顶部集合选择 + 空态引导 + 虚拟滚动消息 + 底部输入区。 */
export default function ChatPage() {
  const { messages, streaming, reconnecting, ready, send, abort, retry } = useQueryStream();
  const scrollParentRef = useRef<HTMLDivElement>(null);
  const [openChunkId, setOpenChunkId] = useState<string | null>(null);
  const [showJump, setShowJump] = useState(false);
  const [suggestions, setSuggestions] = useState<Suggestion[]>(SUGGESTIONS);
  const currentSessionId = useHistoryStore((state) => state.currentSessionId);
  const createSession = useHistoryStore((state) => state.createSession);
  const token = useAuthStore((state) => state.token);

  // 空态建议：登录后读取未掌握薄弱点，把「出练习题」换成针对性的问题。
  useEffect(() => {
    if (!token) {
      setSuggestions(SUGGESTIONS);
      return;
    }
    let cancelled = false;
    weakPoints()
      .then((items) => {
        if (cancelled) return;
        const names = items
          .filter((item) => item.status !== "resolved")
          .map((item) => item.name)
          .filter(Boolean);
        setSuggestions(suggestionsFromWeakPoints(names));
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, [token]);

  // 打开引用抽屉时带上触发它的引用文本，抽屉内据此高亮原文位置。
  const openCitationText = useMemo(() => {
    if (!openChunkId) return null;
    for (const message of messages) {
      const hit = message.citations?.find((citation) => citation.id === openChunkId);
      if (hit) return hit.snippet ?? null;
    }
    return null;
  }, [openChunkId, messages]);

  /** 对话里一键收录错题：问题作题目、AI 回答作答案与解析。 */
  const collectMistake = useCallback(async (question: string, answer: string) => {
    const title = question.length > 40 ? `${question.slice(0, 40)}…` : question;
    try {
      await createMistake({ title, content: question, answer, tags: "对话收录" });
      notifications.show({ message: "已收录到错题本", color: "green" });
    } catch (error) {
      notifications.show({
        message: `收录失败：${error instanceof Error ? error.message : String(error)}`,
        color: "red",
      });
      throw error;
    }
  }, []);

  const { virtualizer, virtualItems, measureElement, scrollToBottom } = useChatVirtualizer(
    messages,
    scrollParentRef,
  );

  const last = messages.length > 0 ? messages[messages.length - 1] : undefined;

  const isNearBottom = () => {
    const el = scrollParentRef.current;
    if (el === null) return true;
    return el.scrollHeight - el.scrollTop - el.clientHeight < NEAR_BOTTOM_PX;
  };

  // 新消息（含历史恢复首屏）进来就贴底。
  useEffect(() => {
    scrollToBottom();
  }, [messages.length, scrollToBottom]);

  // 流式 / 重连期间仅贴近底部时跟滚；done / error 也跟一次。
  useEffect(() => {
    if (last === undefined) return;
    const status = last.status;
    const live =
      status === "streaming" ||
      status === "reconnecting" ||
      status === "done" ||
      status === "error";
    if (!live) return;
    if (isNearBottom()) scrollToBottom();
  }, [last?.text, last?.status, scrollToBottom]);

  const kbMeta = useMemo(() => {
    const answered = [...messages]
      .reverse()
      .find(
        (message) =>
          message.role === "assistant" &&
          message.citations !== undefined &&
          message.citations.length > 0,
      );
    const citations = answered?.citations;
    if (citations !== undefined && citations.length > 0) {
      const chunks = answered?.trace?.rerank_count ?? citations.length;
      const sources: string[] = [];
      const seen = new Set<string>();
      for (const c of citations) {
        if (!seen.has(c.source)) {
          seen.add(c.source);
          sources.push(c.source);
        }
      }
      if (sources.length === 1) return `${sources[0]} · ${chunks} 处引用`;
      return `${sources.join(" + ")} · 共 ${chunks} 处引用`;
    }
    return "本地知识库 · 已连接";
  }, [messages]);

  const busy = streaming || reconnecting;
  const hint = reconnecting
    ? "重连中 · 点停止可中断"
    : streaming
      ? "生成中 · 点停止可中断"
      : ready
        ? "Enter 发送 · Shift + Enter 换行"
        : "正在载入会话…";

  const ask = (text: string) => {
    if (!ready || busy) return;
    send(text);
  };

  return (
    <div className="ls-chat">
      <div className="ls-chat-top">
        <span data-tour="new-chat-btn">
          <Button
            variant="default"
            size="compact-sm"
            leftSection={<IconPlus size={14} stroke={2} />}
            onClick={createSession}
          >
            新对话
          </Button>
        </span>
      </div>

      <div
        ref={scrollParentRef}
        className="ls-scroll ls-chat-scroll"
        onScroll={(event) => {
          const el = event.currentTarget;
          const distance = el.scrollHeight - el.scrollTop - el.clientHeight;
          setShowJump(distance > 240 && messages.length > 0);
        }}
      >
        <div className="ls-chat-col">
          {ready && messages.length === 0 && (
            <div className="ls-chat-empty">
              <BrandMark size={44} radius={12} className="ls-chat-empty-mark" />
              <h2>今天想学点什么？</h2>
              <p>基于你本地知识库里的资料检索并回答，每个结论都能点开引用核对原文。</p>
              <div className="ls-suggest">
                {suggestions.map(({ icon: Icon, title, sub, prompt }) => (
                  <button
                    key={title}
                    type="button"
                    className="ls-suggest-item"
                    onClick={() => ask(prompt)}
                  >
                    <span className="sug-icon">
                      <Icon size={16} stroke={1.8} />
                    </span>
                    <span>{title}</span>
                    <span className="sug-sub">{sub}</span>
                  </button>
                ))}
              </div>
            </div>
          )}

          <div
            style={{
              height: virtualizer.getTotalSize(),
              position: "relative",
              width: "100%",
            }}
          >
            {virtualItems.map((virtualItem) => {
              const message = messages[virtualItem.index];
              const previous =
                virtualItem.index > 0 ? messages[virtualItem.index - 1] : undefined;
              const userQuery =
                previous !== undefined && previous.role === "user" ? previous.text : undefined;

              return (
                <div
                  key={virtualItem.key}
                  data-index={virtualItem.index}
                  ref={measureElement}
                  style={{
                    position: "absolute",
                    top: 0,
                    left: 0,
                    width: "100%",
                    transform: `translateY(${virtualItem.start}px)`,
                    paddingBottom: MSG_GAP,
                  }}
                >
                  {message.role === "user" ? (
                    <MessageUser text={message.text} image={message.image} />
                  ) : (
                    <MessageAI
                      message={message}
                      userQuery={userQuery}
                      onRetry={retry}
                      onOpen={(id) => setOpenChunkId(id)}
                      onCollect={collectMistake}
                    />
                  )}
                </div>
              );
            })}
          </div>
        </div>
      </div>

      {showJump && (
        <button
          type="button"
          className="ls-jump"
          aria-label="回到底部"
          onClick={() => {
            scrollToBottom();
            setShowJump(false);
          }}
        >
          <IconArrowDown size={14} stroke={2} />
          回到底部
        </button>
      )}

      <div className="ls-composer-wrap">
        <div className="ls-composer-in">
          <Composer
            streaming={streaming}
            reconnecting={reconnecting}
            disabled={!ready}
            onSend={send}
            onStop={abort}
            focusToken={currentSessionId}
          />
          <div className="ls-chat-status">
            <span className="ls-chat-status-left">
              <span
                className="ls-kb-dot"
                style={busy ? { background: "var(--warn)" } : undefined}
              />
              {kbMeta}
            </span>
            <span>{hint}</span>
          </div>
        </div>
      </div>

      <ChunkDrawer
        chunkId={openChunkId}
        highlight={openCitationText}
        onClose={() => setOpenChunkId(null)}
      />
    </div>
  );
}