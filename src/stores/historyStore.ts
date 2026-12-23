import { LazyStore } from "@tauri-apps/plugin-store";
import { notifications } from "@mantine/notifications";
import { create } from "zustand";
import { ApiError, getAuthToken } from "../lib/http";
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
const SCOPE_REGISTRY_LS_KEY = "studia:history-scopes";

/**
 * 本地会话按账号分区：游客与每个 userId 各自一组存储 key，
 * 避免同一台机器切换账号时把上一个账号的会话合并/上传到新账号。
 * `activeScope === null` 表示游客（沿用旧的 `sessions` / `currentSessionId` key）。
 */
let activeScope: string | null = null;

/**
 * 分区代次：每次切换账号 / 清理分区 / 恢复备份都递增。
 * 所有异步任务在发起时捕获代次，任何 await 之后、写入状态或落盘之前都要重新校验，
 * 防止旧账号在途的同步结果污染新账号的分区。
 */
let scopeEpoch = 0;

/** 恢复备份后置位：阻止在页面刷新前把内存里的旧会话重新落盘 / 合并回服务端。 */
let historyLocked = false;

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

/** 记录本机出现过的账号分区，恢复数据库时据此清理所有账号的本地副本。 */
function readKnownScopes(): string[] {
  try {
    const raw = localStorage.getItem(SCOPE_REGISTRY_LS_KEY);
    if (!raw) return [];
    const parsed = JSON.parse(raw) as unknown;
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((item): item is string => typeof item === "string" && item !== "");
  } catch {
    return [];
  }
}

function rememberScope(scope: string | null): void {
  if (scope === null) return;
  try {
    const known = readKnownScopes();
    if (!known.includes(scope)) {
      known.push(scope);
      localStorage.setItem(SCOPE_REGISTRY_LS_KEY, JSON.stringify(known.slice(-50)));
    }
  } catch {
    // localStorage 不可用时忽略。
  }
}

function persistScope(scope: string | null): void {
  try {
    if (scope !== null) localStorage.setItem(SCOPE_LS_KEY, scope);
    else localStorage.removeItem(SCOPE_LS_KEY);
  } catch {
    // localStorage 不可用时只在内存保留分区状态。
  }
  rememberScope(scope);
}

let saveTimer: ReturnType<typeof setTimeout> | null = null;
/** 一旦确认落盘不可用（例如跑在浏览器里 / 无窗口测试环境），后续不再重试，免得刷屏。 */
let storageDisabled = typeof window === "undefined";

async function writeNow(
  keys: ScopeKeys,
  sessions: Session[],
  currentSessionId: string | null,
): Promise<void> {
  if (storageDisabled || historyLocked) return;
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
  // 旧数据归一（缺 collectionId / 上次异常退出遗留的 streaming 状态），不回写磁盘。
  sessions = normalizeSessions(sessions);
  const keep = current !== null && sessions.some((s) => s.id === current);
  return { sessions, current: keep ? current : sessions[0].id };
}

// ---- 服务端同步 ----

const pendingUpserts = new Set<string>();
const pendingDeletes = new Set<string>();
/** 本地已删除、但服务端可能还没删掉的会话 id（持久化到当前分区，用于离线删除/失败重试）。 */
let deletedIds = new Set<string>();
/**
 * 服务端按 4 MiB 上限拒绝的会话快照：key = 会话 id，value = 被拒时的 updatedAt。
 * 快照未变化前跳过重试、不重新入队；updatedAt / 内容变化后才允许再次上传。
 */
const oversizedSessions = new Map<string, number>();
let serverSyncTimer: ReturnType<typeof setTimeout> | null = null;
let syncRetryTimer: ReturnType<typeof setTimeout> | null = null;
let serverSyncing = false;
let syncAgain = false;
let fullSyncInFlight = false;
let fullSyncQueued = false;

const SYNC_FAILED_NOTIFICATION_ID = "studia-history-sync-failed";

/** 同步失败（非账号切换 / 取消 / 离线）时给出可见提示；固定 id 去重，避免刷屏。 */
function notifySyncFailure(detail: string): void {
  if (typeof navigator !== "undefined" && !navigator.onLine) return;
  notifications.show({
    id: SYNC_FAILED_NOTIFICATION_ID,
    title: "会话同步失败",
    message: `${detail}，本地记录已保留，网络恢复或下次会话变更后会自动重试。`,
    color: "red",
    autoClose: 10000,
  });
}

/** 同步期间本地会话发生变化时，安排下一轮完整合并，避免本轮跳过回写后漏掉服务端会话。 */
function scheduleResync(): void {
  if (syncRetryTimer !== null) clearTimeout(syncRetryTimer);
  syncRetryTimer = setTimeout(() => {
    syncRetryTimer = null;
    void syncSessionsWithServer();
  }, SERVER_SYNC_DEBOUNCE_MS);
}

/** 账号分区切换串行化：避免并发登录 / 刷新交错写同一组 key。 */
let scopeOpChain: Promise<void> = Promise.resolve();

/** 空会话（刚点「新对话」还没提问）不上传，避免在服务端堆积空壳。 */
function isSyncable(session: Session): boolean {
  return session.messages.length > 0;
}

/** 判断是否为「会话超出 4 MiB 上限」的服务端拒绝（400 + 固定错误文案）。 */
function isSessionTooLargeError(error: unknown): boolean {
  return (
    error instanceof ApiError &&
    error.status === 400 &&
    (error.message.includes("会话数据过大") || error.message.includes("4 MiB"))
  );
}

/** 记录被拒会话快照；之后内容变化（updatedAt 推进）才会解除跳过。 */
function markOversized(session: Session): void {
  oversizedSessions.set(session.id, session.updatedAt);
}

/** 被拒后快照未变化：跳过本轮，避免超大会话堵在队首反复重试。 */
function isOversizedSnapshotUnchanged(session: Session): boolean {
  const rejectedAt = oversizedSessions.get(session.id);
  return rejectedAt !== undefined && rejectedAt === session.updatedAt;
}

/** 超大会话被拒时的点名提示：明确标题与上限，说明其他会话继续同步、修改后自动重试。 */
function notifySessionTooLarge(session: Session): void {
  notifications.show({
    id: `studia-history-session-too-large-${session.id}`,
    title: "会话超出大小上限",
    message: `会话「${session.title || "未命名会话"}」已超过 4 MiB 上限，本次未能同步；其他会话会继续同步，修改该会话后会自动重试。`,
    color: "orange",
    autoClose: 10000,
  });
}

function clearScheduledSync(): void {
  if (serverSyncTimer !== null) {
    clearTimeout(serverSyncTimer);
    serverSyncTimer = null;
  }
  if (syncRetryTimer !== null) {
    clearTimeout(syncRetryTimer);
    syncRetryTimer = null;
  }
  pendingUpserts.clear();
  pendingDeletes.clear();
  syncAgain = false;
  fullSyncQueued = false;
  serverSyncing = false;
}

/** 作废所有在途异步任务并清空定时器 / 队列（切换账号、注销、恢复备份共用）。 */
function invalidateAsyncWork(): void {
  scopeEpoch += 1;
  if (saveTimer !== null) {
    clearTimeout(saveTimer);
    saveTimer = null;
  }
  clearScheduledSync();
  // 切换账号 / 恢复备份 / 注销后，旧账号的过大标记一并作废。
  oversizedSessions.clear();
}

function rememberDeleted(id: string): void {
  deletedIds.add(id);
  const snapshot = [...deletedIds];
  const scope = activeScope;
  void persistDeleted(scope, snapshot);
}

async function persistDeleted(scope: string | null, ids: string[]): Promise<void> {
  if (storageDisabled || historyLocked) return;
  try {
    await store.set(scopeKeys(scope).deleted, ids);
    await store.save();
  } catch (error) {
    storageDisabled = true;
    console.warn("[history] 删除墓碑落盘失败：", error);
  }
}

function queueServerSync(upsertId?: string, deleteId?: string) {
  if (historyLocked || !getAuthToken() || activeScope === null) return;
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
  if (historyLocked || !getAuthToken() || activeScope === null) return;
  if (serverSyncing) {
    // 正在同步时又有新变更：等在途同步结束后再补一次，不能把这次调度吞掉。
    syncAgain = true;
    return;
  }
  const scope = activeScope;
  const epoch = scopeEpoch;
  const stillCurrent = () =>
    !historyLocked && activeScope === scope && scopeEpoch === epoch;
  serverSyncing = true;
  try {
    // 先删后写：已删除的会话不能被待写队列重新写回。
    // 同时带上本地墓碑里尚未删成功的 id，避免一次失败后永远不重试。
    const deletes = new Set([...pendingDeletes, ...deletedIds]);
    pendingDeletes.clear();
    for (const id of deletes) {
      if (!stillCurrent()) return;
      try {
        await deleteServerSession(id);
        if (!stillCurrent()) return;
        deletedIds.delete(id);
      } catch {
        if (!stillCurrent()) return;
        // 保留墓碑，下次登录整体同步或下一次变更时继续重试。
        deletedIds.add(id);
        notifySyncFailure("删除会话失败");
      }
    }
    if (deletes.size > 0) {
      if (!stillCurrent()) return;
      await persistDeleted(scope, [...deletedIds]);
    }

    const upserts = [...pendingUpserts].filter((id) => !deletedIds.has(id));
    pendingUpserts.clear();
    const { sessions } = useHistoryStore.getState();
    for (let i = 0; i < upserts.length; i += 1) {
      if (!stillCurrent()) return;
      const id = upserts[i];
      if (deletedIds.has(id)) continue;
      const session = sessions.find((item) => item.id === id);
      if (!session || !isSyncable(session)) continue;
      // 上次因超 4 MiB 被拒且快照未变化：跳过，不重新入队，等内容变更后再重试。
      if (isOversizedSnapshotUnchanged(session)) continue;
      try {
        await putServerSession({
          id: session.id,
          title: session.title,
          pinned: session.pinned,
          updatedAt: session.updatedAt,
          data: JSON.stringify(session),
        });
        oversizedSessions.delete(id);
      } catch (error) {
        if (isSessionTooLargeError(error)) {
          // 单条过大不阻塞队列：记录快照、点名提示，继续上传其余会话。
          if (stillCurrent()) {
            markOversized(session);
            notifySessionTooLarge(session);
          }
          continue;
        }
        // 其他失败：失败项与尚未处理的项全部重新入队，不能只放回失败的那一条。
        if (stillCurrent()) {
          for (let j = i; j < upserts.length; j += 1) {
            if (!deletedIds.has(upserts[j])) pendingUpserts.add(upserts[j]);
          }
          notifySyncFailure("上传会话失败");
        }
        break;
      }
    }
  } finally {
    if (epoch === scopeEpoch) {
      serverSyncing = false;
      if (syncAgain) {
        syncAgain = false;
        void flushServerSync();
      }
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
 * 未登录 / 游客分区静默跳过；服务端失败时会给出可见提示但不影响本地使用。
 */
export async function syncSessionsWithServer(): Promise<void> {
  if (fullSyncInFlight) {
    fullSyncQueued = true;
    return;
  }
  fullSyncInFlight = true;
  try {
    await runSyncSessionsWithServer();
  } finally {
    fullSyncInFlight = false;
    if (fullSyncQueued) {
      fullSyncQueued = false;
      void syncSessionsWithServer();
    }
  }
}

async function runSyncSessionsWithServer(): Promise<void> {
  if (historyLocked || !getAuthToken() || activeScope === null) return;
  const scope = activeScope;
  const epoch = scopeEpoch;
  const stillCurrent = () =>
    !historyLocked && activeScope === scope && scopeEpoch === epoch;
  const startSessions = useHistoryStore.getState().sessions;
  if (!useHistoryStore.getState().hydrated) return;

  let rows: ServerSessionRow[];
  try {
    const fetched = await listServerSessions();
    if (!Array.isArray(fetched)) return;
    rows = fetched;
  } catch {
    if (stillCurrent()) notifySyncFailure("拉取会话列表失败");
    return;
  }
  if (!stillCurrent()) return;

  // 先把本地删除墓碑落到服务端；删除失败的 id 保留在墓碑里，本次合并也不把它带回来。
  const blocked = new Set<string>([...deletedIds]);
  const tombstones = [...blocked];
  for (const id of tombstones) {
    if (!stillCurrent()) return;
    try {
      await deleteServerSession(id);
      if (!stillCurrent()) return;
      deletedIds.delete(id);
    } catch {
      if (!stillCurrent()) return;
      // 下次再试；blocked 里仍保留该 id，避免被本轮 rows 带回来。
      notifySyncFailure("删除会话失败");
    }
  }
  if (tombstones.length > 0) {
    if (!stillCurrent()) return;
    await persistDeleted(scope, [...deletedIds]);
  }
  if (!stillCurrent()) return;

  // 所有 await 后重新读取最新本地会话与墓碑：期间新增的消息 / 删除的会话必须以最新状态为准。
  const { sessions: localSessions, currentSessionId } = useHistoryStore.getState();
  const localChanged = startSessions !== localSessions;
  for (const id of deletedIds) blocked.add(id);

  const serverById = new Map<string, Session>();
  for (const row of rows) {
    const session = parseServerSession(row);
    // 本轮拉取前已删除的会话（blocked）即使服务端删除刚成功，也不能用旧列表把它合并回来。
    if (session && isSyncable(session) && !blocked.has(session.id)) {
      serverById.set(session.id, session);
    }
  }

  const merged = new Map<string, Session>();
  for (const session of localSessions) {
    if (!blocked.has(session.id) && isSyncable(session)) merged.set(session.id, session);
  }
  const push: Session[] = [];
  for (const remote of serverById.values()) {
    const local = merged.get(remote.id);
    if (!local || remote.updatedAt > local.updatedAt) merged.set(remote.id, remote);
  }
  for (const session of localSessions) {
    if (blocked.has(session.id) || !isSyncable(session)) continue;
    // 上次被拒且快照未变化的会话本轮不上传，等内容变更后再重试。
    if (isOversizedSnapshotUnchanged(session)) continue;
    const remote = serverById.get(session.id);
    if (!remote || session.updatedAt > remote.updatedAt) push.push(session);
  }

  const emptyDrafts = localSessions.filter(
    (session) => !isSyncable(session) && !blocked.has(session.id),
  );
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
  if (!stillCurrent()) return;
  if (changed && !localChanged) {
    const keepCurrent =
      currentSessionId !== null && next.some((session) => session.id === currentSessionId);
    const nextCurrent = keepCurrent ? currentSessionId : next[0].id;
    useHistoryStore.setState({
      sessions: next,
      currentSessionId: nextCurrent,
    });
    await writeNow(scopeKeys(scope), next, nextCurrent);
  } else if (localChanged) {
    // 同步期间本地有新消息 / 删除：跳过本次合并回写，避免旧 rows 覆盖新消息，下一轮再合并服务端变更。
    scheduleResync();
  }
  if (!stillCurrent()) return;

  // 把本地较新的会话推给服务端（顺序执行，失败即停，后续由防抖队列兜底）。
  // 每次上传前重新读取最新会话，避免长耗时上传期间新增消息被旧快照覆盖。
  for (const session of push) {
    if (!stillCurrent()) return;
    if (blocked.has(session.id) || deletedIds.has(session.id)) continue;
    const latest = useHistoryStore
      .getState()
      .sessions.find((item) => item.id === session.id);
    if (!latest || !isSyncable(latest) || deletedIds.has(latest.id)) continue;
    if (isOversizedSnapshotUnchanged(latest)) continue;
    try {
      await putServerSession({
        id: latest.id,
        title: latest.title,
        pinned: latest.pinned,
        updatedAt: latest.updatedAt,
        data: JSON.stringify(latest),
      });
      oversizedSessions.delete(latest.id);
    } catch (error) {
      if (isSessionTooLargeError(error)) {
        if (stillCurrent()) {
          markOversized(latest);
          notifySessionTooLarge(latest);
        }
        continue;
      }
      if (stillCurrent()) notifySyncFailure("上传会话失败");
      break;
    }
  }
}

async function applyHistoryScope(nextScope: string | null): Promise<void> {
  if (historyLocked) return;
  if (nextScope === activeScope) {
    if (nextScope !== null && getAuthToken()) void syncSessionsWithServer();
    return;
  }

  // 立即推进代次：旧账号在途的 list / put / delete 返回后会因代次不匹配而全部放弃。
  invalidateAsyncWork();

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

/**
 * 切换本地会话分区（登录 / 退出 / 启动恢复用户信息时调用）。
 * 切走前先同步落盘旧分区，切换后清空同步队列并加载目标分区；并发调用按顺序执行。
 */
export async function setHistoryScope(nextScope: string | null): Promise<void> {
  const run = scopeOpChain
    .catch(() => undefined)
    .then(() => applyHistoryScope(nextScope))
    .catch(() => undefined);
  scopeOpChain = run;
  await run;
}

/** 注销账号时清掉该账号留在本机的会话分区与墓碑（调用方通常先完成 logout 切到游客分区）。 */
export async function clearUserHistory(userId: string): Promise<void> {
  if (activeScope === userId) {
    invalidateAsyncWork();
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

/**
 * 数据库从快照恢复成功后调用（刷新页面前）：
 * 清空本机所有账号分区的会话副本与墓碑，并锁定写入，避免旧的本地记录在恢复后的首次同步里
 * 以「updatedAt 更新 / 服务端不存在」的方式重新上传、覆盖恢复结果。刷新后首个同步只从服务端拉取。
 * 游客分区（scope=null）从不入 SQLite，备份与自动快照都无法恢复，因此磁盘 key 与内存态完整保留。
 */
export async function resetLocalHistoryForRestore(): Promise<void> {
  historyLocked = true;
  invalidateAsyncWork();

  // 只清理账号分区（带 :userId 后缀）；游客分区的 sessions / currentSessionId / 删除墓碑原样保留。
  const accountScopes = new Set<string>(
    [...(activeScope !== null ? [activeScope] : [])].concat(readKnownScopes()),
  );
  for (const scope of accountScopes) {
    const keys = scopeKeys(scope);
    if (storageDisabled) continue;
    try {
      await store.set(keys.sessions, []);
      await store.set(keys.current, null);
      await store.set(keys.deleted, []);
    } catch {
      // 落盘失败也继续清理其他分区，并依赖页面刷新重置内存态。
    }
  }
  if (!storageDisabled) {
    try {
      await store.save();
    } catch {
      // 忽略落盘失败。
    }
  }

  if (activeScope === null) {
    // 游客分区：保留内存态与本地墓碑，不覆盖、不清理。
    return;
  }
  deletedIds = new Set<string>();
  const fresh = newSession();
  useHistoryStore.setState({
    sessions: [fresh],
    currentSessionId: fresh.id,
    hydrated: true,
  });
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
    if (storageDisabled || historyLocked) return;
    if (saveTimer !== null) clearTimeout(saveTimer);
    const scope = activeScope;
    const epoch = scopeEpoch;
    saveTimer = setTimeout(() => {
      saveTimer = null;
      if (historyLocked || activeScope !== scope || scopeEpoch !== epoch) return;
      const { sessions, currentSessionId } = get();
      void writeNow(scopeKeys(scope), sessions, currentSessionId);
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
      const scope = getAuthToken() ? storedScope : null;
      activeScope = scope;
      if (scope === null) persistScope(null);
      else rememberScope(scope);

      const epoch = scopeEpoch;
      const loaded = await loadScope(scope);
      // 加载期间分区已被切换（例如登录 / 退出先于 hydrate 完成）：丢弃本次结果。
      if (scopeEpoch !== epoch || activeScope !== scope) return;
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
      pendingUpserts.delete(id);
      oversizedSessions.delete(id);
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
      // 流式输出期间由 useQueryStream 按帧合并后再调用，这里只重置 1.2s 防抖：整包上传一次。
      queueServerSync(sessionId);
    },

    flush: async () => {
      if (saveTimer !== null) {
        clearTimeout(saveTimer);
        saveTimer = null;
      }
      if (historyLocked) return;
      const scope = activeScope;
      const { sessions, currentSessionId } = get();
      await writeNow(scopeKeys(scope), sessions, currentSessionId);
    },
  };
});
