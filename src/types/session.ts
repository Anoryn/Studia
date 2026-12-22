import type { ChatMessage } from "./message";

/** 会话（持久化单位），落盘于 `app_data_dir/sessions.json`。 */
export interface Session {
  id: string;
  title: string;
  createdAt: number;
  updatedAt: number;
  pinned: boolean;
  messages: ChatMessage[];
}

export interface SessionGroup {
  label: string;
  sessions: Session[];
}

export const STORE_FILE = "sessions.json";
export const KEY_SESSIONS = "sessions";
export const KEY_CURRENT = "currentSessionId";

export const TITLE_MAX = 20;

export function createId(): string {
  if (
    typeof crypto !== "undefined" &&
    typeof crypto.randomUUID === "function"
  ) {
    return crypto.randomUUID();
  }
  return `s-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

export function newSession(now: number = Date.now()): Session {
  return {
    id: createId(),
    title: "",
    createdAt: now,
    updatedAt: now,
    pinned: false,
    messages: [],
  };
}

/** 标题 = 首条 user 消息前 20 字；无 user 消息返回空串。 */
export function titleFromMessages(messages: ChatMessage[]): string {
  const first = messages.find((message) => message.role === "user");
  if (first === undefined) return "";
  const text = first.text.replace(/\s+/g, " ").trim();
  return text.length > TITLE_MAX ? `${text.slice(0, TITLE_MAX)}…` : text;
}

/** 旧数据兼容：缺字段归一为 null（全库）。只内存归一，不回写磁盘。 */
export function normalizeMessage(message: ChatMessage): ChatMessage {
  let next = message;
  if (next.collectionId === undefined) {
    next = { ...next, collectionId: null };
  }
  // 上次运行中退出 / 崩溃时遗留的进行中状态：重启后已没有对应流，必须转为已中断，
  // 否则输入框会被永久禁用，且无法重新生成。
  if (
    next.role === "assistant" &&
    (next.status === "streaming" || next.status === "reconnecting")
  ) {
    next = {
      ...next,
      status: "error",
      error: next.error ?? "生成已中断，请重新生成",
    };
    if (next.retryCount !== undefined) delete next.retryCount;
  }
  return next;
}

export function normalizeSessions(sessions: Session[]): Session[] {
  return sessions.map((session) => {
    const normalized = session.messages.map(normalizeMessage);
    // 引用不变说明这条会话无需迁移，避免无谓的重渲染。
    const changed = normalized.some(
      (message, index) => message !== session.messages[index],
    );
    return changed ? { ...session, messages: normalized } : session;
  });
}

/** 一个会话里用户消息的集合归属分布。 */
export type SessionCollectionScope =
  /** 没有用户消息（新建会话）：不干预顶栏选择。 */
  | { kind: "empty" }
  /** 所有用户消息同属一个集合（`null` = 全库）。 */
  | { kind: "single"; collectionId: string | null }
  /** 同一会话里跨了多个集合：无法判断"该继续哪个"，不自动跟随。 */
  | { kind: "mixed" };

/** 归纳会话集合归属。只看 user 消息（与 assistant 成对共享 collectionId）。 */
export function sessionCollectionScope(
  messages: ChatMessage[],
): SessionCollectionScope {
  let seen: string | null | undefined;
  let hasUser = false;

  for (const message of messages) {
    if (message.role !== "user") continue;
    const value = message.collectionId ?? null;
    if (!hasUser) {
      hasUser = true;
      seen = value;
      continue;
    }
    if (seen !== value) return { kind: "mixed" };
  }

  if (!hasUser) return { kind: "empty" };
  return { kind: "single", collectionId: seen ?? null };
}

function startOfDay(ts: number): number {
  const date = new Date(ts);
  date.setHours(0, 0, 0, 0);
  return date.getTime();
}

const MINUTE = 60_000;
const HOUR = 60 * MINUTE;
const DAY = 24 * HOUR;

export function formatRelativeTime(ts: number, now: number = Date.now()): string {
  const diff = Math.max(0, now - ts);
  if (diff < MINUTE) return "刚刚";
  if (diff < HOUR) return `${Math.floor(diff / MINUTE)} 分钟前`;

  const dayDiff = Math.round((startOfDay(now) - startOfDay(ts)) / DAY);
  if (dayDiff <= 0) return `${Math.floor(diff / HOUR)} 小时前`;
  if (dayDiff === 1) return "昨天";
  if (dayDiff < 7) return `${dayDiff} 天前`;

  const date = new Date(ts);
  return `${date.getMonth() + 1}/${date.getDate()}`;
}

/**
 * 抽屉分组：置顶 / 今天 / 更早。空会话不进列表；`query` 按标题模糊匹配；组内按 updatedAt 倒序。
 */
export function groupSessions(
  sessions: Session[],
  query: string = "",
): SessionGroup[] {
  const keyword = query.trim().toLowerCase();
  const visible = sessions.filter((session) => session.messages.length > 0);
  const matched =
    keyword === ""
      ? visible
      : visible.filter(
          (session) =>
            session.title.toLowerCase().includes(keyword) ||
            session.messages.some((message) => message.text.toLowerCase().includes(keyword)),
        );

  const sorted = [...matched].sort((a, b) => {
    if (a.pinned !== b.pinned) return a.pinned ? -1 : 1;
    return b.updatedAt - a.updatedAt;
  });

  const groups: SessionGroup[] = [];
  const pinned = sorted.filter((session) => session.pinned);
  if (pinned.length > 0) groups.push({ label: "置顶", sessions: pinned });

  const todayStart = startOfDay(Date.now());
  const today: Session[] = [];
  const earlier: Session[] = [];
  for (const session of sorted) {
    if (session.pinned) continue;
    (session.updatedAt >= todayStart ? today : earlier).push(session);
  }
  if (today.length > 0) groups.push({ label: "今天", sessions: today });
  if (earlier.length > 0) groups.push({ label: "更早", sessions: earlier });

  return groups;
}
