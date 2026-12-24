import { ActionIcon, Alert, Button, Collapse, Loader, Textarea } from "@mantine/core";
import {
  IconAlertCircle,
  IconArrowUp,
  IconChevronDown,
  IconChevronUp,
  IconMessageDots,
  IconPlayerStop,
  IconRefresh,
  IconSparkles,
  IconTrash,
} from "@tabler/icons-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import MarkdownBody from "../components/message/MarkdownBody";
import QaHistoryRail from "../components/qa/QaHistoryRail";
import { aiChatStream, type AiChatStreamHandle } from "../lib/api";
import { buildQaTurns, pickActiveTurnId } from "../lib/qaHistory";
import { aiChatClearHistory, aiChatHistory, type AiChatItem, type ChatCitation } from "../lib/studyApi";
import type { Citation } from "../types/citation";

interface DisplayMessage {
  id: string;
  role: "user" | "assistant";
  content: string;
  knowledgePoint: string | null;
  citations: ChatCitation[];
  createdAt: string;
  pending?: boolean;
  stopped?: boolean;
  grounded?: boolean;
}

/** scrollIntoView 贴底后会保留列表底部内边距，留出余量才能把这种位置识别为「已到底」。 */
const BOTTOM_EPSILON_PX = 16;

function toDisplay(item: AiChatItem): DisplayMessage {
  return {
    id: item.id,
    role: item.role,
    content: item.content,
    knowledgePoint: item.knowledgePoint,
    citations: item.citations ?? [],
    createdAt: item.createdAt,
  };
}

function toCitations(items: ChatCitation[]): Citation[] {
  return items.map((item) => ({
    index: item.index,
    id: item.id,
    chunk_path: item.chunkPath,
    source: item.source,
    rerank_score: item.rerankScore,
  }));
}

/** AI 答疑（嵌入 AI 助手页）：提问前先检索本地知识库，回答带引用来源；流式输出、可随时停止。 */
export default function QaPage() {
  const [messages, setMessages] = useState<DisplayMessage[]>([]);
  const [loadingHistory, setLoadingHistory] = useState(true);
  const [historyError, setHistoryError] = useState<string | null>(null);
  const [content, setContent] = useState("");
  const [sending, setSending] = useState(false);
  const [clearing, setClearing] = useState(false);
  const [sendError, setSendError] = useState<string | null>(null);
  const [expandedId, setExpandedId] = useState<string | null>(null);
  const [activeTurnId, setActiveTurnId] = useState<string | null>(null);
  const bottomRef = useRef<HTMLDivElement>(null);
  const listRef = useRef<HTMLDivElement>(null);
  const scrollFrameRef = useRef<number | null>(null);
  const scrollLockRef = useRef<{
    scroller: HTMLDivElement;
    timer: number;
    onEnd: () => void;
  } | null>(null);
  const handleRef = useRef<AiChatStreamHandle | null>(null);
  const pendingRef = useRef<{ userId: string; assistantId: string; question: string } | null>(null);
  /** 递增序号用于丢弃过期的 loadHistory 响应，避免与清屏竞态。 */
  const historySeqRef = useRef(0);
  const turns = useMemo(() => buildQaTurns(messages), [messages]);
  const turnIds = turns.map((turn) => turn.id).join("\n");

  const loadHistory = useCallback(async () => {
    const seq = ++historySeqRef.current;
    setLoadingHistory(true);
    setHistoryError(null);
    try {
      const items = await aiChatHistory();
      if (historySeqRef.current === seq) setMessages(items.map(toDisplay));
    } catch (err) {
      if (historySeqRef.current === seq) {
        setHistoryError(err instanceof Error ? err.message : String(err));
      }
    } finally {
      if (historySeqRef.current === seq) setLoadingHistory(false);
    }
  }, []);

  useEffect(() => {
    void loadHistory();
  }, [loadHistory]);

  /** 按当前滚动位置刷新高亮项：越过阅读线的最后一问，或贴底时的最新一问。 */
  const syncActiveTurn = useCallback(() => {
    const scroller = listRef.current;
    if (!scroller) return;
    const positions = Array.from(
      scroller.querySelectorAll<HTMLElement>("[data-qa-turn]"),
      (node) => ({
        id: node.dataset.qaTurn ?? "",
        top: node.getBoundingClientRect().top,
      }),
    ).filter((position) => position.id !== "");
    if (positions.length === 0) return;

    const atBottom =
      scroller.scrollHeight - scroller.scrollTop - scroller.clientHeight <= BOTTOM_EPSILON_PX;
    const anchor = scroller.getBoundingClientRect().top + Math.min(96, scroller.clientHeight * 0.22);
    const nextId = atBottom
      ? positions[positions.length - 1].id
      : pickActiveTurnId(positions, anchor);
    if (nextId) setActiveTurnId(nextId);
  }, []);

  useEffect(() => {
    if (turns.length === 0) {
      setActiveTurnId(null);
      return;
    }
    setActiveTurnId((current) =>
      current && turns.some((turn) => turn.id === current) ? current : null,
    );
    const frame = window.requestAnimationFrame(syncActiveTurn);
    return () => window.cancelAnimationFrame(frame);
    // 仅用户提问的 id 序列变化时重新定位；流式 token 更新不影响导航。
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [turnIds, syncActiveTurn]);

  useEffect(
    () => () => {
      if (scrollFrameRef.current !== null) {
        window.cancelAnimationFrame(scrollFrameRef.current);
        scrollFrameRef.current = null;
      }
      const lock = scrollLockRef.current;
      if (lock) {
        window.clearTimeout(lock.timer);
        lock.scroller.removeEventListener("scrollend", lock.onEnd);
        scrollLockRef.current = null;
      }
    },
    [],
  );

  /** 列表滚动时用 rAF 节流更新当前提问；点击跳转期间由 scrollend 接管，避免高亮中途乱跳。 */
  const trackScroll = () => {
    if (scrollLockRef.current || scrollFrameRef.current !== null) return;
    scrollFrameRef.current = window.requestAnimationFrame(() => {
      scrollFrameRef.current = null;
      if (scrollLockRef.current) return;
      syncActiveTurn();
    });
  };

  /** 点击导航横线或历史条目：把对应提问滚到阅读区顶部，并短暂锁定高亮。 */
  const scrollToTurn = (id: string) => {
    const scroller = listRef.current;
    if (!scroller) return;
    const target = Array.from(scroller.querySelectorAll<HTMLElement>("[data-qa-turn]")).find(
      (node) => node.dataset.qaTurn === id,
    );
    if (!target) return;

    const previous = scrollLockRef.current;
    if (previous) {
      window.clearTimeout(previous.timer);
      previous.scroller.removeEventListener("scrollend", previous.onEnd);
      scrollLockRef.current = null;
    }

    setActiveTurnId(id);
    const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const top =
      scroller.scrollTop +
      target.getBoundingClientRect().top -
      scroller.getBoundingClientRect().top -
      8;
    scroller.scrollTo({ top: Math.max(0, top), behavior: reduceMotion ? "auto" : "smooth" });
    if (reduceMotion) {
      window.requestAnimationFrame(syncActiveTurn);
      return;
    }

    const finish = () => {
      const lock = scrollLockRef.current;
      if (!lock || lock.onEnd !== finish) return;
      window.clearTimeout(lock.timer);
      lock.scroller.removeEventListener("scrollend", finish);
      scrollLockRef.current = null;
      syncActiveTurn();
    };
    scroller.addEventListener("scrollend", finish, { once: true });
    scrollLockRef.current = {
      scroller,
      timer: window.setTimeout(finish, 900),
      onEnd: finish,
    };
  };

  useEffect(() => {
    bottomRef.current?.scrollIntoView({ behavior: "smooth", block: "end" });
  }, [messages, sending]);

  // 离开页面时中止进行中的答疑：服务端会停止生成，未完成的回答不落库。
  useEffect(
    () => () => {
      handleRef.current?.abort();
      handleRef.current = null;
    },
    [],
  );

  const send = () => {
    const question = content.trim();
    if (!question || sending) return;

    setSendError(null);
    setSending(true);
    setContent("");

    const pendingUserId = `pending-u-${Date.now()}`;
    const pendingAssistantId = `pending-a-${Date.now()}`;
    pendingRef.current = { userId: pendingUserId, assistantId: pendingAssistantId, question };

    setMessages((prev) => [
      ...prev,
      {
        id: pendingUserId,
        role: "user",
        content: question,
        knowledgePoint: null,
        citations: [],
        createdAt: new Date().toISOString(),
      },
      {
        id: pendingAssistantId,
        role: "assistant",
        content: "",
        knowledgePoint: null,
        citations: [],
        createdAt: new Date().toISOString(),
        pending: true,
      },
    ]);

    const patchPending = (patch: Partial<DisplayMessage>) => {
      setMessages((prev) =>
        prev.map((item) => (item.id === pendingAssistantId ? { ...item, ...patch } : item)),
      );
    };

    handleRef.current = aiChatStream(question, undefined, {
      onCitations: (citations) => patchPending({ citations }),
      onToken: (text) => {
        setMessages((prev) =>
          prev.map((item) =>
            item.id === pendingAssistantId ? { ...item, content: item.content + text } : item,
          ),
        );
      },
      onDone: (result) => {
        handleRef.current = null;
        pendingRef.current = null;
        setSending(false);
        setMessages((prev) => [
          ...prev.filter((item) => item.id !== pendingUserId && item.id !== pendingAssistantId),
          { ...toDisplay(result.user as AiChatItem), id: `${result.user.id}-u` },
          {
            ...toDisplay(result.assistant as AiChatItem),
            id: `${result.assistant.id}-a`,
            grounded: result.grounded,
          },
        ]);
      },
      onError: (message) => {
        handleRef.current = null;
        pendingRef.current = null;
        setSending(false);
        setSendError(message);
        setMessages((prev) =>
          prev.filter((item) => item.id !== pendingUserId && item.id !== pendingAssistantId),
        );
        setContent(question);
      },
    });
  };

  const stop = () => {
    if (!handleRef.current) return;
    handleRef.current.abort();
    handleRef.current = null;
    pendingRef.current = null;
    setSending(false);
    // 已输出的部分保留在界面上并注明未保存（服务端不会保存半截回答），刷新历史后消失。
    setMessages((prev) =>
      prev.map((item) =>
        item.pending ? { ...item, pending: false, stopped: true } : item,
      ),
    );
  };

  const clearHistory = async () => {
    if (clearing) return;
    setClearing(true);
    setSendError(null);
    if (sending) {
      stop();
      handleRef.current = null;
      pendingRef.current = null;
      setSending(false);
    }
    // 使可能在途的 loadHistory 响应失效，避免清屏后又被旧数据覆盖。
    historySeqRef.current += 1;
    setLoadingHistory(false);
    try {
      await aiChatClearHistory();
      setMessages([]);
    } catch (err) {
      setSendError(`清空历史失败：${err instanceof Error ? err.message : String(err)}`);
    } finally {
      setClearing(false);
    }
  };

  return (
    <div className="ls-qa-page">
      <div className="ls-qa-toolbar">
        <span className="ls-muted">最近 6 条对话会作为上下文，支持连续追问</span>
        <div className="ls-qa-toolbar-actions">
          <Button
            variant="subtle"
            size="compact-xs"
            leftSection={<IconRefresh size={13} stroke={1.9} />}
            onClick={() => void loadHistory()}
          >
            刷新历史
          </Button>
          <Button
            variant="subtle"
            size="compact-xs"
            leftSection={<IconTrash size={13} stroke={1.9} />}
            disabled={clearing}
            onClick={() => void clearHistory()}
          >
            清屏
          </Button>
        </div>
      </div>

      {historyError && (
        <Alert className="ls-qa-alert" color="orange" variant="light" icon={<IconAlertCircle size={16} />}>
          读取历史失败：{historyError}
        </Alert>
      )}

      <div className="ls-qa-main" data-history={turns.length > 0 ? "true" : undefined}>
        {loadingHistory && messages.length === 0 ? (
          <div className="ls-qa-loading">
            <Loader size="sm" />
          </div>
        ) : messages.length === 0 ? (
          <div className="ls-card ls-qa-empty">
            <div className="ls-empty">
              <div className="ls-empty-icon">
                <IconMessageDots size={22} stroke={1.7} />
              </div>
              <div className="ls-empty-title">向 AI 助教提问</div>
              <div className="ls-qa-empty-copy">
                例如「二次型正定矩阵的判定方法」「英语阅读主旨题怎么定位」。系统会先在你的知识库中检索资料，再作答并标注引用编号。
              </div>
            </div>
          </div>
        ) : (
          <div ref={listRef} className="ls-qa-list" onScroll={trackScroll}>
          {messages.map((message) =>
            message.role === "user" ? (
              <div
                key={message.id}
                className="ls-msg ls-msg-user-row ls-qa-message ls-qa-message-user"
                data-qa-turn={message.id}
              >
                <div className="ls-bubble-user">
                  <div className="ls-qa-message-meta">
                    <span className="ls-qa-message-name">你</span>
                  </div>
                  {message.knowledgePoint && (
                    <div className="ls-qa-knowledge">
                      <span className="ls-chip" data-tone="brand">
                        知识点 · {message.knowledgePoint}
                      </span>
                    </div>
                  )}
                  {message.content}
                </div>
              </div>
            ) : (
              <div
                key={message.id}
                className="ls-msg ls-msg-ai ls-qa-message ls-qa-message-ai"
                data-pending={message.pending || undefined}
              >
                <div className="ls-ai-avatar" aria-hidden>
                  <IconSparkles size={15} stroke={1.9} />
                </div>
                <div className="ls-ai-main">
                  <div className="ls-qa-answer-head">
                    <span className="ls-qa-message-name">Studia AI</span>
                    {message.grounded === false && <span className="ls-qa-grounding">通用回答</span>}
                    {message.pending && <span className="ls-qa-grounding is-loading">正在思考</span>}
                  </div>
                  {message.grounded === false && (
                    <div className="ls-muted ls-qa-grounding-note">
                      本次未检索到知识库资料，回答来自通用知识
                    </div>
                  )}
                  {message.pending && message.content === "" ? (
                    <div className="ls-qa-thinking">
                      <Loader size={14} />
                      <span style={{ fontSize: 13, color: "var(--ink-2)" }}>
                        正在检索知识库并思考…
                      </span>
                    </div>
                  ) : (
                    <div className="ls-body">
                      <MarkdownBody
                        content={message.content}
                        citations={toCitations(message.citations)}
                        onOpen={() =>
                          setExpandedId((current) => (current === message.id ? null : message.id))
                        }
                      />
                      {message.pending && (
                        <div className="ls-muted ls-qa-message-note">
                          正在生成…
                        </div>
                      )}
                      {message.stopped && (
                        <div className="ls-muted ls-qa-message-note">
                          已停止生成，本次回答未保存（刷新历史后不再显示）
                        </div>
                      )}
                    </div>
                  )}

                  {message.citations.length > 0 && (
                    <div className="ls-qa-citations">
                      <button
                        type="button"
                        className="ls-act"
                        data-open={expandedId === message.id}
                        onClick={() =>
                          setExpandedId((current) => (current === message.id ? null : message.id))
                        }
                      >
                        参考来源 {message.citations.length}
                        {expandedId === message.id ? (
                          <IconChevronUp size={13} stroke={1.9} />
                        ) : (
                          <IconChevronDown size={13} stroke={1.9} />
                        )}
                      </button>
                      <Collapse expanded={expandedId === message.id}>
                        <div className="ls-stack-sm ls-qa-source-list">
                          {message.citations.map((citation) => (
                            <div key={citation.id} className="ls-source-card">
                              <span className="ls-source-num">{citation.index}</span>
                              <div style={{ minWidth: 0 }}>
                                <div className="ls-source-text">
                                  {citation.source} · {citation.chunkPath}
                                </div>
                                <div className="ls-source-card-text">{citation.text}</div>
                              </div>
                            </div>
                          ))}
                        </div>
                      </Collapse>
                    </div>
                  )}
                </div>
              </div>
            ),
          )}
          <div ref={bottomRef} />
          </div>
        )}
        <QaHistoryRail turns={turns} activeId={activeTurnId} onSelect={scrollToTurn} />
      </div>

      {sendError && (
        <Alert className="ls-qa-alert" color="red" variant="light" icon={<IconAlertCircle size={16} />}>
          {sendError}
        </Alert>
      )}

      <div className="ls-card ls-qa-composer">
        <div className="ls-qa-composer-row">
          <Textarea
            className="ls-qa-question-input"
            autosize
            minRows={2}
            maxRows={6}
            placeholder="输入你的问题，Enter 发送，Shift + Enter 换行"
            aria-label="答疑输入框"
            value={content}
            disabled={sending}
            onChange={(event) => setContent(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.shiftKey && !event.nativeEvent.isComposing) {
                event.preventDefault();
                send();
              }
            }}
          />
          {sending ? (
            <ActionIcon
              size={34}
              radius={8}
              variant="light"
              color="red"
              aria-label="停止生成"
              onClick={stop}
            >
              <IconPlayerStop size={15} stroke={2.2} />
            </ActionIcon>
          ) : (
            <ActionIcon
              size={34}
              radius={8}
              variant="filled"
              color="brand"
              aria-label="发送问题"
              disabled={!content.trim()}
              onClick={send}
            >
              <IconArrowUp size={16} stroke={2.4} />
            </ActionIcon>
          )}
        </div>
      </div>
    </div>
  );
}
