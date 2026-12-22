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
const SCOPE_LS_KEY = "studia:history-scope";

/**
 * 本地会话按账号分区：游客与每个 userId 各自一组存储 key，
 * 避免同一台机器切换账号时把上一个账号的会话合并/上传到新账号。
 * `activeScope === null` 表示游客（沿用旧的 `sessions` / `currentSessionId` key）。
 */
let activeScope: string | null = null;

interface ScopeKeys {
  sessions: string;
  current: string;
  deleted: string;
}

function scopeKeys(scope: string | null): ScopeKeys {
  if (scope === null) {
    return { sessions: KEY_SESSIONS, current: KEY_CURRENT, deleted: "deletedSessionIds" };
  }
  return {
    sessions: `${KEY_SESSIONS}:${scope}`,
    current: `${KEY_CURRENT}:${scope}`,
    deleted: `deletedSessionIds:${scope}`,
  };
}

function readStoredScope(): string | null {
  try {
    const value = localStorage.getItem(SCOPE_LS_KEY);
    return value !== null && value.trim() !== "" ? value : null;
  } catch {
    return null;
  }
}

function persistScope(scope: string | null): void {
  try {
    if (scope !== null) localStorage.setItem(SCOPE_LS_KEY, scope);
    else localStorage.removeItem(SCOPE_LS_KEY);
  } catch {
    // localStorage 不可用时只在内存保留分区状态。
  }
}

let saveTimer: ReturnType<typeof setTimeout> | null = null;
/** 一旦确认落盘不可用（例如跑在浏览器里 / 无窗口测试环境），后续不再重试，免得刷屏。 */
let storageDisabled = typeof window === "undefined";

async function writeNow(
  keys: ScopeKeys,
  sessions: Session[],
  currentSessionId: string | null,
): Promise<void> {
  if (storageDisabled) return;
  try {
    await store.set(keys.sessions, sessions);
    await store.set(keys.current, currentSessionId);
    await store.save();
  } catch (error) {
    storageDisabled = true;
    console.warn("[history] 会话落盘不可用，本次运行只在内存保留：", error);
  }
}

interface LoadedScope {
  sessions: Session[];
  current: string | null;
}

/** 读取某个分区的会话、当前选中会话与本地删除墓碑。 */
async function loadScope(scope: string | null): Promise<LoadedScope> {
  const keys = scopeKeys(scope);
  let sessions: Session[] = [];
  let current: string | null = null;
  deletedIds = new Set<string>();

  if (!storageDisabled) {
    try {
      const saved = await store.get<Session[]>(keys.sessions);
      if (Array.isArray(saved)) sessions = saved;
      const savedCurrent = await store.get<string | null>(keys.current);
      if (typeof savedCurrent === "string") current = savedCurrent;
      const savedDeleted = await store.get<string[]>(keys.deleted);
      if (Array.isArray(savedDeleted)) {
        deletedIds = new Set(savedDeleted.filter((id): id is string => typeof id === "string"));
      }
    } catch (error) {
      storageDisabled = true;
      console.warn("[history] 读取会话失败，本次运行只在内存保留：", error);
    }
  }

  if (sessions.length === 0) sessions = [newSession()];
  // 旧数据（消息无 `collectionId`）只在内存归一为 `null`（全库），不回写磁盘。
  sessions = normalizeSessions(sessions);
  const keep = current !== null && sessions.some((s) => s.id === current);
  return { sessions, current: keep ? current : sessions[0].id };
}

// ---- 服务端同步 ----

const pendingUpserts = new Set<string>();
const pendingDeletes = new Set<string>();
/** 本地已删除、但服务端可能还没删掉的会话 id（持久化到当前分区，用于离线删除/失败重试）。 */
let deletedIds = new Set<string>();
let serverSyncTimer: ReturnType<typeof setTimeout> | null = null;
let serverSyncing = false;
let syncAgain = false;

/** 空会话（刚点「新对话」还没提问）不上传，避免在服务端堆积空壳。 */
function isSyncable(session: Session): boolean {
  return session.messages.length > 0;
}

function rememberDeleted(id: string): void {
  deletedIds.add(id);
  void persistDeleted().catch(() => undefined);
}

async function persistDeleted(): Promise<void> {
  if (storageDisabled) return;
  try {
    await store.set(scopeKeys(activeScope).deleted, [...deletedIds]);
    await store.save();
  } catch (error) {
    storageDisabled = true;
    console.warn("[history] 删除墓碑落盘失败：", error);
  }
}

function queueServerSync(upsertId?: string, deleteId?: string) {
  if (!getAuthToken() || activeScope === null) return;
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
  if (!getAuthToken() || activeScope === null) return;
  if (serverSyncing) {
    // 正在同步时又有新变更：等在途同步结束后再补一次，不能把这次调度吞掉。
    syncAgain = true;
    return;
  }
  serverSyncing = true;
  try {
    // 先删后写：已删除的会话不能被待写队列重新写回。
    // 同时带上本地墓碑里尚未删成功的 id，避免一次失败后永远不重试。
    const deletes = new Set([...pendingDeletes, ...deletedIds]);
    pendingDeletes.clear();
    for (const id of deletes) {
      try {
        await deleteServerSession(id);
        deletedIds.delete(id);
      } catch {
        // 保留墓碑，下次登录整体同步或下一次变更时继续重试。
        deletedIds.add(id);
      }
    }
    if (deletes.size > 0) await persistDeleted();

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
        // 放回队列，等下一次变更触发的防抖周期再重试。
        pendingUpserts.add(id);
        break;
      }
    }
  } finally {
    serverSyncing = false;
    if (syncAgain) {
      syncAgain = false;
      void flushServerSync();
    }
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
 * 登录后 / 启动时与当前账号的服务端会话合并：同一会话取 updatedAt 较新的一份；
 * 本地更新或服务端没有的会话上传；本地删除墓碑先同步删除；空会话草稿只留在本地。
 * 未登录、游客分区或服务端不可达时静默跳过，完全不影响本地使用。
 */
export async function syncSessionsWithServer(): Promise<void> {
  if (!getAuthToken() || activeScope === null) return;
  const { sessions: localSessions, currentSessionId, hydrated } = useHistoryStore.getState();
  if (!hydrated) return;

  let rows: ServerSessionRow[];
  try {
    const fetched = await listServerSessions();
    if (!Array.isArray(fetched)) return;
    rows = fetched;
  } catch {
    return;
  }

  // 先把本地删除墓碑落到服务端；删除失败的 id 保留在墓碑里，本次合并也不把它带回来。
  const tombstones = [...deletedIds];
  for (const id of tombstones) {
    try {
      await deleteServerSession(id);
      deletedIds.delete(id);
    } catch {
      // 下次再试
    }
  }
  if (tombstones.length > 0) await persistDeleted();

  const serverById = new Map<string, Session>();
  for (const row of rows) {
    const session = parseServerSession(row);
    if (session && isSyncable(session) && !deletedIds.has(session.id)) {
      serverById.set(session.id, session);
    }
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
    await writeNow(scopeKeys(activeScope), next, keepCurrent ? currentSessionId : next[0].id);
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

/**
 * 切换本地会话分区（登录 / 退出 / 启动恢复用户信息时调用）。
 * 切走前先同步落盘旧分区，切换后清空同步队列并加载目标分区。
 */
export async function setHistoryScope(nextScope: string | null): Promise<void> {
  if (nextScope === activeScope) {
    if (nextScope !== null && getAuthToken()) void syncSessionsWithServer();
    return;
  }

  if (saveTimer !== null) {
    clearTimeout(saveTimer);
    saveTimer = null;
  }
  if (serverSyncTimer !== null) {
    clearTimeout(serverSyncTimer);
    serverSyncTimer = null;
  }
  pendingUpserts.clear();
  pendingDeletes.clear();
  syncAgain = false;

  const state = useHistoryStore.getState();
  if (state.hydrated) {
    await writeNow(scopeKeys(activeScope), state.sessions, state.currentSessionId);
  }

  activeScope = nextScope;
  persistScope(nextScope);
  const loaded = await loadScope(nextScope);
  useHistoryStore.setState({
    sessions: loaded.sessions,
    currentSessionId: loaded.current,
    hydrated: true,
  });

  if (nextScope !== null && getAuthToken()) {
    void syncSessionsWithServer();
  }
}

/** 注销账号时清掉该账号留在本机的会话分区与墓碑（调用方通常先完成 logout 切到游客分区）。 */
export async function clearUserHistory(userId: string): Promise<void> {
  if (activeScope === userId) {
    if (saveTimer !== null) {
      clearTimeout(saveTimer);
      saveTimer = null;
    }
    if (serverSyncTimer !== null) {
      clearTimeout(serverSyncTimer);
      serverSyncTimer = null;
    }
    pendingUpserts.clear();
    pendingDeletes.clear();
    syncAgain = false;
    activeScope = null;
    persistScope(null);
    const loaded = await loadScope(null);
    useHistoryStore.setState({
      sessions: loaded.sessions,
      currentSessionId: loaded.current,
    });
  }

  const keys = scopeKeys(userId);
  if (!storageDisabled) {
    try {
      await store.set(keys.sessions, []);
      await store.set(keys.current, null);
      await store.set(keys.deleted, []);
      await store.save();
    } catch {
      // 落盘不可用时忽略，内存分区已切换。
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
      void writeNow(scopeKeys(activeScope), sessions, currentSessionId);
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

      // 有登录令牌时沿用上次的账号分区；否则使用游客分区。
      const storedScope = readStoredScope();
      activeScope = getAuthToken() ? storedScope : null;
      if (activeScope === null) persistScope(null);

      const loaded = await loadScope(activeScope);
      set({
        sessions: loaded.sessions,
        currentSessionId: loaded.current,
        hydrated: true,
      });
      // 登录态下的同步由 authStore 在拿到用户信息后调用 setHistoryScope 触发。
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
      // 离线 / 游客也记录删除墓碑，避免重新登录时已删除会话从服务端“复活”。
      rememberDeleted(id);
      if (pendingUpserts) pendingUpserts.delete(id);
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
      await writeNow(scopeKeys(activeScope), sessions, currentSessionId);
    },
  };
});