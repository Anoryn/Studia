import { create } from "zustand";
import {
  DEFAULT_SETTINGS,
  SETTINGS_KEY,
  TOP_K_MAX,
  TOP_K_MIN,
  type Settings,
} from "../types/settings";

/** 应用设置（topK），存 localStorage，每次 set 立即写盘。 */

function normalizeTopK(value: unknown): number {
  if (typeof value !== "number" || !Number.isFinite(value)) {
    return DEFAULT_SETTINGS.topK;
  }
  return Math.min(TOP_K_MAX, Math.max(TOP_K_MIN, Math.round(value)));
}

function loadSettings(): Settings {
  try {
    const raw = localStorage.getItem(SETTINGS_KEY);
    if (raw === null) return { ...DEFAULT_SETTINGS };

    const parsed: unknown = JSON.parse(raw);
    const topK = (parsed as Partial<Settings> | null)?.topK;
    return { topK: normalizeTopK(topK) };
  } catch (error) {
    console.warn("[settings] 读取本地设置失败，使用默认值：", error);
    return { ...DEFAULT_SETTINGS };
  }
}

function persist(settings: Settings): void {
  try {
    localStorage.setItem(SETTINGS_KEY, JSON.stringify(settings));
  } catch (error) {
    console.warn("[settings] 写入本地设置失败：", error);
  }
}

interface SettingsState extends Settings {
  setTopK: (value: number) => void;
  reset: () => void;
}

export const useSettingsStore = create<SettingsState>((set) => ({
  // 启动即读：模块求值时就把磁盘上的值灌进初始状态，避免首帧闪默认值。
  ...loadSettings(),

  setTopK: (value) => {
    const topK = normalizeTopK(value);
    set({ topK });
    persist({ topK });
  },

  reset: () => {
    set({ ...DEFAULT_SETTINGS });
    persist({ ...DEFAULT_SETTINGS });
  },
}));

/**
 * 组件订阅用的选择器。返回原始值，zustand 用 `Object.is` 比较，不会多余重渲染。
 */
export const selectTopK = (state: SettingsState): number => state.topK;
