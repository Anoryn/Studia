import { LazyStore } from "@tauri-apps/plugin-store";
import { create } from "zustand";
import { getAuthToken } from "../lib/http";
import {
  deleteServerSession,
  listServerSessions,
  putServerSession,
  type ServerSessionRow,
} from "../lib/studyApi";
import type { ChatMessage } from "../types/message";
import {
  KEY_CURRENT,
  KEY_SESSIONS,
  STORE_FILE,
  newSession,
  normalizeSessions,
  titleFromMessages,
  type Session,
} from "../types/session";

/** 会话持久化：本地 Tauri plugin-store（离线可用）+ 登录态下同步到服务端 SQLite（跨设备 / 重装不丢）。 */
const store = new LazyStore(STORE_FILE, { autoSave: false });

const SAVE_DEBOUNCE_MS = 300;
const SERVER_SYNC_DEBOUNCE_MS = 1200;

let saveTimer: ReturnType<typeof setTimeout> | null = null;
/** 一旦确认落盘不可用（例如跑在浏览器里），后续不再重试，免得刷屏。 */
let storageDisabled = false;

async function writeNow(
  sessions: Session[],
  currentSessionId: string | null,
): Promise<void> {
  if (storageDisabled) return;
  try {
    await store.set(KEY_SESSIONS, sessions);
    await store.set(KEY_CURRENT, currentSessionId);
    await store.save();
  } catch (error) {
    storageDisabled = true;
    console.warn("[history] 会话落盘不可用，本次运行只在内存保留：", error);
  }
}

// ---- 服务端同步 ----

const pendingUpserts = new Set<string>();
const pendingDeletes = new Set<string>();
let serverSyncTimer: ReturnType<typeof setTimeout> | null = null;
let serverSyncing = false;

/** 空会话（刚点「新对话」还没提问）不上传，避免在服务端堆积空壳。 */
function isSyncable(session: Session): boolean {
  return session.messages.length > 0;
}

function queueServerSync(upsertId?: string, deleteId?: string) {
  if (!getAuthToken()) return;
  if (upsertId) pendingUpserts.add(upsertId);
  if (deleteId) {
    pendingDeletes.add(deleteId);
    pendingUpserts.delete(deleteId);
  }
  if (serverSyncTimer !== null) clearTimeout(serverSyncTimer);
  serverSyncTimer = setTimeout(() => {
    serverSyncTimer = null;
    void flushServerSync();
  }, SERVER_SYNC_DEBOUNCE_MS);
}

async function flushServerSync(): Promise<void> {
  if (serverSyncing || !getAuthToken()) return;
  serverSyncing = true;
  try {
    // 先删后写：已删除的会话不能被待写队列重新写回。
    const deletes = [...pendingDeletes];
    pendingDeletes.clear();
    for (const id of deletes) {
      try {
        await deleteServerSession(id);
      } catch {
        // 离线等失败直接放弃：下次登录时做整体对比同步会重新对齐。
      }
    }
    const upserts = [...pendingUpserts];
    pendingUpserts.clear();
    const { sessions } = useHistoryStore.getState();
    for (const id of upserts) {
      const session = sessions.find((item) => item.id === id);
      if (!session || !isSyncable(session)) continue;
      try {
        await putServerSession({
          id: session.id,
          title: session.title,
          pinned: session.pinned,
          updatedAt: session.updatedAt,
          data: JSON.stringify(session),
        });
      } catch {
        // 放回队列，等下一次变更触发的防抖周期再试。
        pendingUpserts.add(id);
        break;
      }
    }
  } finally {
    serverSyncing = false;
  }
}

/** 服务端行 → 前端会话；损坏的 JSON 丢弃（返回 null）。 */
function parseServerSession(row: ServerSessionRow): Session | null {
  try {
    const parsed = JSON.parse(row.data) as Partial<Session>;
    if (!parsed || typeof parsed.id !== "string" || !Array.isArray(parsed.messages)) {
      return null;
    }
    const session: Session = {
      id: parsed.id,
      title: typeof parsed.title === "string" ? parsed.title : row.title,
      createdAt: typeof parsed.createdAt === "number" ? parsed.createdAt : row.updatedAt,
      updatedAt: typeof parsed.updatedAt === "number" ? parsed.updatedAt : row.updatedAt,
      pinned: typeof parsed.pinned === "boolean" ? parsed.pinned : row.pinned,
      messages: parsed.messages as ChatMessage[],
    };
    return normalizeSessions([session])[0];
  } catch {
    return null;
  }
}

/**
 * 登录后 / 启动时与服务端合并：同一会话取 updatedAt 较新的一份；
 * 本地更新或服务端没有的会话上传；空会话草稿只留在本地。
 * 未登录或服务端不可达时静默跳过，完全不影响本地使用。
 */
export async function syncSessionsWithServer(): Promise<void> {
  if (!getAuthToken()) return;
  const { sessions: localSessions, currentSessionId, hydrated } = useHistoryStore.getState();
  if (!hydrated) return;

  let rows: ServerSessionRow[];
  try {
    rows = await listServerSessions();
  } catch {
    return;
  }

  const serverById = new Map<string, Session>();
  for (const row of rows) {
    const session = parseServerSession(row);
    if (session && isSyncable(session)) serverById.set(session.id, session);
  }

  const merged = new Map<string, Session>();
  for (const session of localSessions) {
    if (isSyncable(session)) merged.set(session.id, session);
  }
  const push: Session[] = [];
  for (const remote of serverById.values()) {
    const local = merged.get(remote.id);
    if (!local || remote.updatedAt > local.updatedAt) merged.set(remote.id, remote);
  }
  for (const session of localSessions) {
    if (!isSyncable(session)) continue;
    const remote = serverById.get(session.id);
    if (!remote || session.updatedAt > remote.updatedAt) push.push(session);
  }

  const emptyDrafts = localSessions.filter((session) => !isSyncable(session));
  const mergedSessions = [...merged.values()].sort((a, b) => b.updatedAt - a.updatedAt);
  const next = [...emptyDrafts, ...mergedSessions];
  if (next.length === 0) next.push(newSession());

  // 仅当合并结果与本地不同时才回写本地，避免无谓抖动。
  const changed =
    next.length !== localSessions.length ||
    next.some((session, index) => {
      const before = localSessions[index];
      return (
        before === undefined ||
        before.id !== session.id ||
        before.updatedAt !== session.updatedAt ||
        before.title !== session.title ||
        before.pinned !== session.pinned
      );
    });
  if (changed) {
    const keepCurrent =
      currentSessionId !== null && next.some((session) => session.id === currentSessionId);
    useHistoryStore.setState({
      sessions: next,
      currentSessionId: keepCurrent ? currentSessionId : next[0].id,
    });
    await writeNow(next, keepCurrent ? currentSessionId : next[0].id);
  }

  // 把本地较新的会话推给服务端（顺序执行，失败即停，后续由防抖队列兜底）。
  for (const session of push) {
    try {
      await putServerSession({
        id: session.id,
        title: session.title,
        pinned: session.pinned,
        updatedAt: session.updatedAt,
        data: JSON.stringify(session),
      });
    } catch {
      break;
    }
  }
}

interface HistoryState {
  sessions: Session[];
  currentSessionId: string | null;
  hydrated: boolean;
  hydrate: () => Promise<void>;
  createSession: () => void;
  selectSession: (id: string) => void;
  renameSession: (id: string, title: string) => void;
  togglePin: (id: string) => void;
  deleteSession: (id: string) => void;
  patchMessages: (
    sessionId: string,
    updater: (messages: ChatMessage[]) => ChatMessage[],
  ) => void;
  flush: () => Promise<void>;
}

export const useHistoryStore = create<HistoryState>((set, get) => {
  const scheduleSave = () => {
    if (storageDisabled) return;
    if (saveTimer !== null) clearTimeout(saveTimer);
    saveTimer = setTimeout(() => {
      saveTimer = null;
      const { sessions, currentSessionId } = get();
      void writeNow(sessions, currentSessionId);
    }, SAVE_DEBOUNCE_MS);
  };

  const commit = (
    patch: Partial<Pick<HistoryState, "sessions" | "currentSessionId">>,
    immediate: boolean,
  ) => {
    set(patch);
    if (immediate) void get().flush();
    else scheduleSave();
  };

  return {
    sessions: [],
    currentSessionId: null,
    hydrated: false,

    hydrate: async () => {
      if (get().hydrated) return;

      let sessions: Session[] = [];
      let current: string | null = null;
      try {
        const saved = await store.get<Session[]>(KEY_SESSIONS);
        if (Array.isArray(saved)) sessions = saved;
        const savedCurrent = await store.get<string | null>(KEY_CURRENT);
        if (typeof savedCurrent === "string") current = savedCurrent;
      } catch (error) {
        storageDisabled = true;
        console.warn("[history] 读取会话失败，本次运行只在内存保留：", error);
      }

      if (sessions.length === 0) sessions = [newSession()];
      // 旧数据（消息无 `collectionId`）只在内存归一为 `null`（全库），不回写磁盘。
      sessions = normalizeSessions(sessions);
      const keep = current !== null && sessions.some((s) => s.id === current);
      set({
        sessions,
        currentSessionId: keep ? current : sessions[0].id,
        hydrated: true,
      });
      // 已登录时在后台与服务端对齐（不阻塞首屏）。
      void syncSessionsWithServer();
    },

    createSession: () => {
      // 空会话没有内容可回看，直接丢掉，避免「新对话」点几次堆几个空壳。
      const kept = get().sessions.filter((s) => s.messages.length > 0);
      const fresh = newSession();
      commit({ sessions: [fresh, ...kept], currentSessionId: fresh.id }, true);
    },

    selectSession: (id) => {
      if (!get().sessions.some((s) => s.id === id)) return;
      commit({ currentSessionId: id }, true);
    },

    renameSession: (id, title) => {
      const value = title.trim();
      if (value === "") return;
      commit(
        {
          sessions: get().sessions.map((s) =>
            s.id === id ? { ...s, title: value, updatedAt: Date.now() } : s,
          ),
        },
        true,
      );
      queueServerSync(id);
    },

    togglePin: (id) => {
      commit(
        {
          sessions: get().sessions.map((s) =>
            s.id === id ? { ...s, pinned: !s.pinned, updatedAt: Date.now() } : s,
          ),
        },
        true,
      );
      queueServerSync(id);
    },

    deleteSession: (id) => {
      const { sessions, currentSessionId } = get();
      const kept = sessions.filter((s) => s.id !== id);
      queueServerSync(undefined, id);
      if (kept.length === 0) {
        const fresh = newSession();
        commit({ sessions: [fresh], currentSessionId: fresh.id }, true);
        return;
      }
      commit(
        {
          sessions: kept,
          currentSessionId: currentSessionId === id ? kept[0].id : currentSessionId,
        },
        true,
      );
    },

    patchMessages: (sessionId, updater) => {
      const now = Date.now();
      commit(
        {
          sessions: get().sessions.map((session) => {
            if (session.id !== sessionId) return session;
            const messages = updater(session.messages);
            return {
              ...session,
              messages,
              // 标题只自动补一次：空标题时才根据首条提问生成，用户改过的不覆盖。
              title:
                session.title === ""
                  ? titleFromMessages(messages)
                  : session.title,
              updatedAt: now,
            };
          }),
        },
        false,
      );
      // 流式输出期间每个 token 都会调用，这里只重置 1.2s 防抖：生成告一段落后整包上传一次。
      queueServerSync(sessionId);
    },

    flush: async () => {
      if (saveTimer !== null) {
        clearTimeout(saveTimer);
        saveTimer = null;
      }
      const { sessions, currentSessionId } = get();
      await writeNow(sessions, currentSessionId);
    },
  };
});