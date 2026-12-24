import { Button } from "@mantine/core";
import {
  IconArrowDown,
  IconBook2,
  IconChecklist,
  IconColumns2,
  IconPlus,
} from "@tabler/icons-react";
import { useEffect, useMemo, useRef, useState, type ComponentType } from "react";
import { Link, useLocation, useNavigate } from "react-router-dom";
import Composer from "../components/composer/Composer";
import ChunkDrawer from "../components/message/ChunkDrawer";
import MessageAI from "../components/message/MessageAI";
import MessageUser from "../components/message/MessageUser";
import { MSG_GAP, useChatVirtualizer } from "../components/chat/useChatVirtualizer";
import { useQueryStream } from "../hooks/useQueryStream";
import { homeQuestions } from "../lib/homeQuestions";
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
    title: "总结核心概念",
    sub: "快速建立知识框架",
    prompt: "请总结当前知识库资料的核心概念，并列出关键要点。",
  },
  {
    icon: IconColumns2,
    title: "对比易混知识点",
    sub: "找出差异与适用条件",
    prompt: "帮我对比资料中两个容易混淆的知识点，说明它们的区别和各自适用的条件。",
  },
  {
    icon: IconChecklist,
    title: "出 3 道练习题",
    sub: "检验是否真的掌握",
    prompt: "根据当前知识库内容出 3 道练习题，并给出答案和解析。",
  },
];

/** 对话页：顶部集合选择 + 空态引导 + 虚拟滚动消息 + 底部输入区。 */
export default function ChatPage() {
  const { messages, streaming, reconnecting, ready, send, abort, retry } = useQueryStream();
  const scrollParentRef = useRef<HTMLDivElement>(null);
  const [openChunkId, setOpenChunkId] = useState<string | null>(null);
  const [showJump, setShowJump] = useState(false);
  const currentSessionId = useHistoryStore((state) => state.currentSessionId);
  const createSession = useHistoryStore((state) => state.createSession);
  const selectSession = useHistoryStore((state) => state.selectSession);
  const historyReady = useHistoryStore((state) => state.hydrated);
  const location = useLocation();
  const navigate = useNavigate();
  const handledSearch = useRef<string | null>(null);
  const [draftPrompt, setDraftPrompt] = useState<string | undefined>();

  useEffect(() => {
    if (!location.search) {
      handledSearch.current = null;
      return;
    }
    if (!historyReady || handledSearch.current === location.search) return;
    const params = new URLSearchParams(location.search);
    const sessionId = params.get("session");
    const example = params.get("example");
    const legacyPrompt = params.get("prompt");
    const prompt = homeQuestions.find((question) => question.id === example)?.text
      ?? legacyPrompt?.trim().slice(0, 1000);
    const chunkId = params.get("chunk");
    const startNew = params.get("new") === "1";
    if (!sessionId && example === null && legacyPrompt === null && chunkId === null && !startNew) return;

    handledSearch.current = location.search;
    if (sessionId !== null) selectSession(sessionId);
    if (startNew) createSession();
    if (prompt) setDraftPrompt(prompt);
    if (chunkId !== null) setOpenChunkId(chunkId);
    navigate(location.pathname, { replace: true });
  }, [createSession, historyReady, location.pathname, location.search, navigate, selectSession]);

  // 打开引用抽屉时带上触发它的引用文本，抽屉内据此高亮原文位置。
  const openCitationText = useMemo(() => {
    if (!openChunkId) return null;
    for (const message of messages) {
      const hit = message.citations?.find((citation) => citation.id === openChunkId);
      if (hit) return hit.snippet ?? null;
    }
    return null;
  }, [openChunkId, messages]);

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
    return "本地知识库";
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
    <div className="ls-chat" data-empty={messages.length === 0}>
      <div className="ls-chat-top">
        <span data-tour="new-chat-btn">
          <Button
            variant="default"
            size="sm"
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
                    />
                  )}
                </div>
              );
            })}
          </div>
        </div>
      </div>

      <div className="ls-composer-wrap">
      {showJump && messages.length > 0 && (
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

        <div className="ls-composer-in">
          {messages.length === 0 && (
            <header className="ls-chat-empty">
              <h1>今天想学点什么？</h1>
              <p>从<Link to="/documents">本地知识库</Link>中查找答案，点击引用即可回看原文。</p>
            </header>
          )}
          <Composer
            streaming={streaming}
            reconnecting={reconnecting}
            disabled={!ready}
            onSend={send}
            onStop={abort}
            focusToken={currentSessionId}
            initialValue={draftPrompt}
          />
          {ready && messages.length === 0 ? (
            <div className="ls-suggest" aria-label="试着提问">
              {SUGGESTIONS.map(({ icon: Icon, title, sub, prompt }) => (
                <button key={prompt} type="button" title={sub} onClick={() => ask(prompt)}>
                  <Icon size={17} stroke={1.75} /><span>{title}</span>
                </button>
              ))}
            </div>
          ) : (
          <div className="ls-chat-status">
            <span className="ls-chat-status-left">
              <IconBook2 size={15} />
              {kbMeta}
            </span>
            <span>{hint}</span>
          </div>
          )}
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
