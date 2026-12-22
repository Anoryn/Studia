import { afterEach, describe, expect, it, vi } from "vitest";
import { getAuthToken, setAuthToken } from "../lib/http";
import { useAuthStore } from "./authStore";

function jsonResponse(status: number, body: unknown): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: { "Content-Type": "application/json" },
  });
}

describe("authStore.refresh", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
    setAuthToken(null);
    useAuthStore.setState({ token: null, user: null });
  });

  it("后端暂时不可达（网络错误）时保留本地令牌，不把用户踢下线", async () => {
    vi.stubGlobal("fetch", vi.fn().mockRejectedValue(new TypeError("Failed to fetch")));
    setAuthToken("keep-me");
    useAuthStore.setState({ token: "keep-me", user: null });

    await useAuthStore.getState().refresh();

    expect(getAuthToken()).toBe("keep-me");
    expect(useAuthStore.getState().token).toBe("keep-me");
  });

  it("令牌确实失效（401）时清除登录态", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(jsonResponse(401, { error: "登录已过期，请重新登录" })),
    );
    setAuthToken("expired");
    useAuthStore.setState({ token: "expired", user: null });

    await useAuthStore.getState().refresh();

    expect(getAuthToken()).toBeNull();
    expect(useAuthStore.getState().token).toBeNull();
  });

  it("成功时恢复用户信息", async () => {
    const user = { userId: "u1", username: "alice", nickname: "Alice", avatarUrl: null };
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(jsonResponse(200, user)));
    setAuthToken("good");
    useAuthStore.setState({ token: "good", user: null });

    await useAuthStore.getState().refresh();

    expect(useAuthStore.getState().user).toEqual(user);
    expect(useAuthStore.getState().token).toBe("good");
  });
});