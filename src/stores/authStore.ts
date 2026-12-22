import { create } from "zustand";
import { ApiError, request, setAuthToken } from "../lib/http";
import {
  login as apiLogin,
  logout as apiLogout,
  register as apiRegister,
  type AuthUser,
} from "../lib/studyApi";

/** 本地账号状态：token 通过 http.ts 写入 localStorage（key `studia:auth`）。 */

interface AuthStoreState {
  token: string | null;
  user: AuthUser | null;
  busy: boolean;
  error: string | null;
  login: (username: string, password: string) => Promise<void>;
  register: (username: string, password: string, nickname?: string) => Promise<void>;
  logout: () => Promise<void>;
  refresh: () => Promise<void>;
  clearError: () => void;
}

/**
 * 把本地会话存储切到当前账号分区并触发服务端同步。
 * 动态导入避免浏览器 / 单测环境加载本地存储插件；失败不影响登录流程。
 */
async function applyHistoryScope(userId: string | null): Promise<void> {
  try {
    const mod = await import("./historyStore");
    await mod.setHistoryScope(userId);
  } catch {
    // 本地存储插件不可用时继续使用内存态。
  }
}

function readStoredToken(): string | null {
  try {
    return localStorage.getItem("studia:auth");
  } catch {
    return null;
  }
}

export const useAuthStore = create<AuthStoreState>((set, get) => ({
  token: readStoredToken(),
  user: null,
  busy: false,
  error: null,

  login: async (username, password) => {
    set({ busy: true, error: null });
    try {
      const result = await apiLogin(username, password);
      setAuthToken(result.token);
      set({ token: result.token, user: result.user, busy: false });
      await applyHistoryScope(result.user.userId);
    } catch (error) {
      set({ busy: false, error: error instanceof Error ? error.message : String(error) });
      throw error;
    }
  },

  register: async (username, password, nickname) => {
    set({ busy: true, error: null });
    try {
      const result = await apiRegister(username, password, nickname);
      setAuthToken(result.token);
      set({ token: result.token, user: result.user, busy: false });
      await applyHistoryScope(result.user.userId);
    } catch (error) {
      set({ busy: false, error: error instanceof Error ? error.message : String(error) });
      throw error;
    }
  },

  logout: async () => {
    try {
      if (get().token) await apiLogout();
    } catch {
      // 令牌已失效也照常清理本地状态。
    }
    setAuthToken(null);
    set({ token: null, user: null, error: null });
    await applyHistoryScope(null);
  },

  refresh: async () => {
    if (!get().token) return;
    try {
      const user = await request<AuthUser>("/api/user/info");
      set({ user });
      await applyHistoryScope(user.userId);
    } catch (error) {
      // 只有令牌确实失效（401 / 403，或服务端明确返回账号被禁用）才清登录态。
      // 后端尚未就绪、网络抖动（status=0）时保留本地令牌，等后端恢复后下一次刷新即可续上。
      if (error instanceof ApiError && (error.status === 401 || error.status === 403)) {
        setAuthToken(null);
        set({ token: null, user: null });
        await applyHistoryScope(null);
      }
    }
  },

  clearError: () => set({ error: null }),
}));

/** 启动时恢复一次用户信息（有 token 才会发请求）；若后端比窗口晚就绪，稍后自动重试一次。 */
export function hydrateAuth(): void {
  if (!useAuthStore.getState().token) return;
  void useAuthStore.getState().refresh().then(() => {
    const next = useAuthStore.getState();
    if (next.token && !next.user) {
      setTimeout(() => void useAuthStore.getState().refresh(), 1500);
    }
  });
}