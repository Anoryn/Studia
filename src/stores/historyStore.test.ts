import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { Session } from "../types/session";

/**
 * 本地内存 Map 充当 Tauri plugin-store：LazyStore 的 get / set / save 全部落在这里。
 * 每个用例前清空，保证磁盘分区断言互不串扰。
 */
const mockStoreMap = new Map<string, unknown>();

vi.mock("@tauri-apps/plugin-store", () => {
  class LazyStore {
    async get<T>(key: string): Promise<T | undefined> {
      return mockStoreMap.get(key) as T | undefined;
    }
    async set(key: string, value: unknown): Promise<void> {
      mockStoreMap.set(key, value);
    }
    async save(): Promise<void> {
      // 内存 Map 无需持久化。
    }
  }
  return { LazyStore };
});

const mockNotifications = { show: vi.fn() };
vi.mock("@mantine/notifications", () => ({ notifications: mockNotifications }));

const mockStudyApi = {
  listServerSessions: vi.fn(),
  putServerSession: vi.fn(),
  deleteServerSession: vi.fn(),
};
vi.mock("../lib/studyApi", () => mockStudyApi);

function memoryLocalStorage(): Storage {
  const data = new Map<string, string>();
  return {
    getItem: (key: string) => (data.has(key) ? (data.get(key) as string) : null),
    setItem: (key: string, value: string) => void data.set(key, value),
    removeItem: (key: string) => void data.delete(key),
    clear: () => data.clear(),
    key: () => null,
    length: 0,
  };
}

function buildSession(id: string, title: string, updatedAt: number): Session {
  return {
    id,
    title,
    createdAt: 1000,
    updatedAt,
    pinned: false,
    messages: [{ id: `${id}-m1`, role: "user", text: title, status: "done", collectionId: null }],
  };
}

describe("historyStore 恢复重置与超大会话同步", () => {
  beforeEach(() => {
    vi.resetModules();
    mockStoreMap.clear();
    mockStudyApi.listServerSessions.mockReset();
    mockStudyApi.putServerSession.mockReset();
    mockStudyApi.deleteServerSession.mockReset();
    mockNotifications.show.mockReset();
    // node 环境没有 window：补一个空对象，让模块判定落盘可用（storageDisabled=false）。
    vi.stubGlobal("window", {});
    vi.stubGlobal("localStorage", memoryLocalStorage());
  });

  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("恢复备份时保留游客分区（磁盘 key 与内存态），只清空账号分区", async () => {
    const guestSession = buildSession("guest-1", "游客会话", 1000);
    const accountSession = buildSession("acc-1", "账号会话", 1000);
    mockStoreMap.set("sessions", [guestSession]);
    mockStoreMap.set("currentSessionId", guestSession.id);
    mockStoreMap.set("deletedSessionIds", ["guest-tomb"]);
    mockStoreMap.set("sessions:u1", [accountSession]);
    mockStoreMap.set("currentSessionId:u1", accountSession.id);
    mockStoreMap.set("deletedSessionIds:u1", ["acc-tomb"]);
    localStorage.setItem("studia:history-scopes", JSON.stringify(["u1"]));

    const http = await import("../lib/http");
    http.setAuthToken(null); // 走游客分区
    const mod = await import("./historyStore");
    await mod.useHistoryStore.getState().hydrate();

    await mod.resetLocalHistoryForRestore();

    // 游客分区磁盘 key 完整保留
    expect(mockStoreMap.get("sessions")).toEqual([guestSession]);
    expect(mockStoreMap.get("currentSessionId")).toBe(guestSession.id);
    expect(mockStoreMap.get("deletedSessionIds")).toEqual(["guest-tomb"]);
    // 游客内存态保留
    const state = mod.useHistoryStore.getState();
    expect(state.sessions.some((session) => session.id === guestSession.id)).toBe(true);
    expect(state.currentSessionId).toBe(guestSession.id);
    // 账号分区被清空
    expect(mockStoreMap.get("sessions:u1")).toEqual([]);
    expect(mockStoreMap.get("currentSessionId:u1")).toBeNull();
    expect(mockStoreMap.get("deletedSessionIds:u1")).toEqual([]);
  });

  it("登录态恢复备份时同样保留游客会话，只清空当前账号分区", async () => {
    const guestSession = buildSession("guest-1", "游客会话", 1000);
    const accountSession = buildSession("acc-1", "账号会话", 1000);
    mockStoreMap.set("sessions", [guestSession]);
    mockStoreMap.set("currentSessionId", guestSession.id);
    mockStoreMap.set("deletedSessionIds", ["guest-tomb"]);
    mockStoreMap.set("sessions:u1", [accountSession]);
    mockStoreMap.set("currentSessionId:u1", accountSession.id);
    mockStoreMap.set("deletedSessionIds:u1", ["acc-tomb"]);
    localStorage.setItem("studia:history-scopes", JSON.stringify(["u1"]));
    localStorage.setItem("studia:history-scope", "u1");

    const http = await import("../lib/http");
    http.setAuthToken("token");
    const mod = await import("./historyStore");
    await mod.useHistoryStore.getState().hydrate();
    expect(mod.useHistoryStore.getState().sessions[0]?.id).toBe(accountSession.id);

    await mod.resetLocalHistoryForRestore();

    // 游客分区不受登录态恢复影响
    expect(mockStoreMap.get("sessions")).toEqual([guestSession]);
    expect(mockStoreMap.get("currentSessionId")).toBe(guestSession.id);
    expect(mockStoreMap.get("deletedSessionIds")).toEqual(["guest-tomb"]);
    // 当前账号分区被清空，内存回到空白会话
    expect(mockStoreMap.get("sessions:u1")).toEqual([]);
    expect(mockStoreMap.get("currentSessionId:u1")).toBeNull();
    expect(mockStoreMap.get("deletedSessionIds:u1")).toEqual([]);
    expect(mod.useHistoryStore.getState().sessions[0]?.messages).toHaveLength(0);
  });

  it("超大会话被拒不阻塞后续会话；快照未变不重复请求，更新后再次尝试", async () => {
    const big = buildSession("big", "超长会话", 1000);
    const normalA = buildSession("na", "普通会话 A", 1000);
    const normalB = buildSession("nb", "普通会话 B", 1000);

    const http = await import("../lib/http");
    http.setAuthToken("token");
    localStorage.setItem("studia:history-scope", "u1");
    const mod = await import("./historyStore");
    await mod.useHistoryStore.getState().hydrate();
    mod.useHistoryStore.setState({
      sessions: [big, normalA, normalB],
      currentSessionId: big.id,
      hydrated: true,
    });

    mockStudyApi.listServerSessions.mockResolvedValue([]);
    mockStudyApi.deleteServerSession.mockResolvedValue({ message: "ok" });
    mockStudyApi.putServerSession
      .mockRejectedValueOnce(new http.ApiError("会话数据过大（上限 4 MiB）", 400))
      .mockResolvedValue({ id: "na" })
      .mockResolvedValue({ id: "nb" });

    await mod.syncSessionsWithServer();

    // 超大失败后其余会话仍被上传
    const firstIds = mockStudyApi.putServerSession.mock.calls.map((call) => call[0].id);
    expect(firstIds).toContain("big");
    expect(firstIds).toContain("na");
    expect(firstIds).toContain("nb");
    // 超大会话本轮只请求一次，没有被重新入队反复重试
    expect(firstIds.filter((id) => id === "big")).toHaveLength(1);

    // 点名提示包含会话标题与 4 MiB 上限说明
    const tooLargeCall = mockNotifications.show.mock.calls.find(
      (call) => call[0].title === "会话超出大小上限",
    );
    expect(tooLargeCall).toBeDefined();
    expect(String(tooLargeCall?.[0].message)).toContain("超长会话");
    expect(String(tooLargeCall?.[0].message)).toContain("4 MiB");

    // 第二轮：快照未变化，超大会话跳过，不重复请求
    mockStudyApi.putServerSession.mockClear();
    mockStudyApi.listServerSessions.mockResolvedValue([]);
    await mod.syncSessionsWithServer();
    const secondIds = mockStudyApi.putServerSession.mock.calls.map((call) => call[0].id);
    expect(secondIds).not.toContain("big");

    // 超大会话内容更新（updatedAt 推进）后再次尝试上传
    mockStudyApi.putServerSession.mockClear();
    const updatedBig: Session = {
      ...big,
      updatedAt: 2000,
      messages: [
        ...big.messages,
        { id: "big-m2", role: "assistant", text: "新回复", status: "done", collectionId: null },
      ],
    };
    mod.useHistoryStore.setState({ sessions: [updatedBig, normalA, normalB] });
    mockStudyApi.putServerSession.mockResolvedValue({ id: "big" });
    await mod.syncSessionsWithServer();
    const thirdIds = mockStudyApi.putServerSession.mock.calls.map((call) => call[0].id);
    expect(thirdIds).toContain("big");
  });
});
