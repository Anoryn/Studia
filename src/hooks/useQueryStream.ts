import { useCallback } from "react";
import { queryStream, type QueryHistoryItem, type QueryStreamHandle } from "../lib/api";
import { useHistoryStore } from "../stores/historyStore";
import { useSettingsStore } from "../stores/settingsStore";
import { MAX_RETRIES, type ChatMessage } from "../types/message";

/** 当前会话没有消息时复用同一个空数组，避免 zustand 选择器每次都返回新引用。 */
const EMPTY: ChatMessage[] = [];

const RETRY_DELAYS_MS = [1000, 2000, 4000] as const;
/** token 合并刷新间隔：把高频 SSE 增量攒成一帧再写 store，减少长回答期间的 React 更新与 Markdown 解析。 */
const TOKEN_FLUSH_MS = 40;

/** 多轮追问：最多带上最近 6 条已完成轮次，单条截断到 600 字（与后端上限一致）。 */
const HISTORY_MAX_TURNS = 6;
const HISTORY_MAX_CHARS = 600;

function collectHistory(messages: ChatMessage[]): QueryHistoryItem[] {
  const turns: QueryHistoryItem[] = [];
  for (const message of messages) {
    if (message.role === "user") {
      const content = message.text.trim().slice(0, HISTORY_MAX_CHARS);
      if (content) turns.push({ role: "user", content });
    } else if (message.status === "done") {
      const content = message.text.trim().slice(0, HISTORY_MAX_CHARS);
      if (content) turns.push({ role: "assistant", content });
    }
  }
  return turns.slice(-HISTORY_MAX_TURNS);
}

let messageSeq = 0;
const nextId = (role: "u" | "a") =>
  `${role}-${Date.now().toString(36)}-${(messageSeq += 1)}`;

type AssistantPatch =
  | Partial<ChatMessage>
  | ((message: ChatMessage) => Partial<ChatMessage>);

interface StreamTarget {
  sessionId: string;
  assistantId: string;
  query: string;
  /** 本次提问的检索范围（`null` = 全库）；自动重连必须复用，不能重读当前选择。 */
  collectionId: string | null;
  /** 随问题发送的图片（Data URL）；自动重连同样必须沿用。 */
  image?: string;
  /** 提问前的历史轮次（多轮追问）；自动重连同样必须沿用。 */
  history?: QueryHistoryItem[];
}

// 活动流状态放在模块级：切页（组件卸载）不中断生成；同一时刻最多一条活动流。
let activeHandle: QueryStreamHandle | null = null;
let activeTarget: StreamTarget | null = null;
let retryTimer: ReturnType<typeof setTimeout> | null = null;
let retryCount = 0;
let tokenBuffer = "";
let tokenTimer: ReturnType<typeof setTimeout> | null = null;

function patchAssistant(sessionId: string, assistantId: string, patch: AssistantPatch) {
  useHistoryStore.getState().patchMessages(sessionId, (list) =>
    list.map((message) =>
      message.id === assistantId
        ? {
            ...message,
            ...(typeof patch === "function" ? patch(message) : patch),
          }
        : message,
    ),
  );
}

function clearTokenTimer() {
  if (tokenTimer !== null) {
    clearTimeout(tokenTimer);
    tokenTimer = null;
  }
}

/** 把累计的 token 一次性写入消息；必须在该流结束 / 切换前调用，保证不丢尾部文本。 */
function flushTokens() {
  clearTokenTimer();
  if (tokenBuffer === "" || activeTarget === null) {
    tokenBuffer = "";
    return;
  }
  const chunk = tokenBuffer;
  tokenBuffer = "";
  const target = activeTarget;
  patchAssistant(target.sessionId, target.assistantId, (message) => ({
    text: message.text + chunk,
    ...(message.status === "reconnecting" ? { status: "streaming" as const } : {}),
  }));
}

function scheduleTokenFlush() {
  if (tokenTimer !== null) return;
  tokenTimer = setTimeout(() => {
    tokenTimer = null;
    flushTokens();
  }, TOKEN_FLUSH_MS);
}

function clearRetryTimer() {
  if (retryTimer !== null) {
    clearTimeout(retryTimer);
    retryTimer = null;
  }
  retryCount = 0;
}

function stopStream(markDone: boolean) {
  clearRetryTimer();
  flushTokens();
  const handle = activeHandle;
  const target = activeTarget;
  activeHandle = null;
  activeTarget = null;
  if (handle !== null) handle.abort();
  if (markDone && target !== null) {
    patchAssistant(target.sessionId, target.assistantId, (message) =>
      message.status === "streaming" || message.status === "reconnecting"
        ? { status: "done" }
        : {},
    );
  }
}

function startStream(
  sessionId: string,
  assistantId: string,
  query: string,
  collectionId: string | null,
  image?: string,
  history?: QueryHistoryItem[],
) {
  if (activeHandle !== null || retryTimer !== null) return;
  tokenBuffer = "";
  clearTokenTimer();
  activeTarget = { sessionId, assistantId, query, collectionId, image, history };

  const patch = (value: AssistantPatch) => patchAssistant(sessionId, assistantId, value);
  const topK = useSettingsStore.getState().topK;

  activeHandle = queryStream(query, topK, {
    onTrace: (trace) => patch({ trace }),
    onCitations: (citations) => patch({ citations }),
    onToken: (chunk) => {
      retryCount = 0;
      tokenBuffer += chunk;
      scheduleTokenFlush();
    },
    onDone: (done) => {
      clearRetryTimer();
      flushTokens();
      activeHandle = null;
      activeTarget = null;
      patch({ status: "done", done });
    },
    onError: (error, info) => {
      activeHandle = null;
      const target = activeTarget;
      // 只有首 token 前的失败才自动重连（最多 MAX_RETRIES 次）。
      if (info.beforeFirstToken && target !== null && retryCount < MAX_RETRIES) {
        const attempt = retryCount + 1;
        retryCount = attempt;
        patch({ status: "reconnecting", retryCount: attempt });
        retryTimer = setTimeout(() => {
          retryTimer = null;
          startStream(
            target.sessionId,
            target.assistantId,
            target.query,
            target.collectionId,
            target.image,
            target.history,
          );
        }, RETRY_DELAYS_MS[attempt - 1]);
        return;
      }
      flushTokens();
      clearRetryTimer();
      activeTarget = null;
      patch({ status: "error", error });
    },
  }, collectionId ?? undefined, image, history);
}

export interface UseQueryStreamResult {
  messages: ChatMessage[];
  streaming: boolean;
  reconnecting: boolean;
  ready: boolean;
  send: (text: string, image?: string) => void;
  abort: () => void;
  /** 重新生成：可指定目标 assistant 消息 id；不传时回退为最近一条失败消息。 */
  retry: (messageId?: string) => void;
}

/** 流式问答：首 token 前失败自动重连，已出 token 后中断不重连；streaming / reconnecting 由消息 status 推导。 */
export function useQueryStream(): UseQueryStreamResult {
  const ready = useHistoryStore((state) => state.hydrated);
  const messages = useHistoryStore(
    (state) =>
      state.sessions.find((session) => session.id === state.currentSessionId)
        ?.messages ?? EMPTY,
  );

  const send = useCallback(
    (text: string, image?: string) => {
      const trimmed = text.trim();
      const query = trimmed || (image !== undefined ? "请识别并解答图片中的问题。" : "");
      const sessionId = useHistoryStore.getState().currentSessionId;
      if (!query || sessionId === null) return;
      if (activeHandle !== null || retryTimer !== null) {
        // 当前会话自己还在生成：忽略重复发送。
        if (activeTarget?.sessionId === sessionId) return;
        // 另一个会话里还有后台流在跑：先把它收尾（标记为已完成，保留已生成的部分），再发新问题。
        stopStream(true);
      }

      // 对话始终检索整个知识库（全库），不再受知识库页面的集合筛选影响。
      // `null` 表示不传 collection_id；旧会话里保存过的集合范围在重试时仍按原值沿用。
      const collectionId = null;

      // 先收集提问前的历史（不含本次提问），供多轮追问使用。
      const before = useHistoryStore
        .getState()
        .sessions.find((session) => session.id === sessionId);
      const history = before ? collectHistory(before.messages) : [];

      const assistantId = nextId("a");
      useHistoryStore.getState().patchMessages(sessionId, (list) => [
        ...list,
        { id: nextId("u"), role: "user", text: query, image, collectionId },
        // 两条消息共享同一次提问的集合，重试与调试面板都从这里取。
        { id: assistantId, role: "assistant", text: "", status: "streaming", collectionId },
      ]);

      startStream(sessionId, assistantId, query, collectionId, image, history);
    },
    [],
  );

  const abort = useCallback(() => stopStream(true), []);

  const retry = useCallback((messageId?: string) => {
    if (activeHandle !== null || retryTimer !== null) return;
    clearRetryTimer();

    const { sessions, currentSessionId: activeId } = useHistoryStore.getState();
    const session = sessions.find((item) => item.id === activeId);
    if (session === undefined) return;

    let index = -1;
    if (messageId !== undefined) {
      // 「重新生成」按钮：针对被点击的那条助手消息（可以是已完成或失败消息），而不是全局最后一条错误。
      index = session.messages.findIndex(
        (message) => message.id === messageId && message.role === "assistant",
      );
    } else {
      for (let i = session.messages.length - 1; i >= 0; i -= 1) {
        const message = session.messages[i];
        if (message.role === "assistant" && message.status === "error") {
          index = i;
          break;
        }
      }
    }
    if (index <= 0) return;

    const failed = session.messages[index];
    const asked = session.messages[index - 1];
    if (asked === undefined || asked.role !== "user") return;

    // 重试 = 用同样条件再跑一次：集合取**被重试消息**的绑定，不取当前选择。
    // 旧数据归一后为 `null`（全库），也不退回当前选择。
    const collectionId = failed.collectionId ?? null;

    // 原地重置：id 不变，清掉上一轮的正文 / 轨迹 / 引用 / 错误 / 重连计数。
    // `collectionId` 必须保留，否则重试会把这条消息的检索范围抹成"未知"。
    useHistoryStore.getState().patchMessages(session.id, (list) =>
      list.map((message) =>
        message.id === failed.id
          ? {
              id: failed.id,
              role: "assistant",
              text: "",
              status: "streaming",
              collectionId,
            }
          : message,
      ),
    );

    startStream(
      session.id,
      failed.id,
      asked.text,
      collectionId,
      asked.image,
      collectHistory(session.messages.slice(0, index - 1)),
    );
  }, []);

  const streaming = messages.some((message) => message.status === "streaming");
  const reconnecting = messages.some((message) => message.status === "reconnecting");

  return { messages, streaming, reconnecting, ready, send, abort, retry };
}
