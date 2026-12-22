/** 应用设置类型与默认值。存 localStorage（量小、扁平、读频繁）。 */

export interface Settings {
  topK: number;
}

export const DEFAULT_SETTINGS: Settings = { topK: 5 };

export const SETTINGS_KEY = "studia:settings";

export const TOP_K_MIN = 1;

/**
 * 上界是 10：后端 `RERANK_CANDIDATES = 10`，top_k > 10 拿不到更多引用，放 20 就是假开关。
 */
export const TOP_K_MAX = 10;
