import { create } from "zustand";

/**
 * 专注计时器全局状态：切页（组件卸载）不丢计时，按「绝对结束时间 endAt」推算剩余秒数，
 * 休眠 / 后台节流后恢复也不会累积偏差；运行状态持久化到 localStorage，重启后续跑。
 */
const STORAGE_KEY = "studia:focus-timer";
const DEFAULT_SECONDS = 60 * 60;
const TICK_MS = 500;

interface TimerSnapshot {
  totalSeconds: number;
  remaining: number;
  running: boolean;
  endAt: number | null;
  /** 当前周期进行中修改时长时暂存的新总时长，待 reset / 下一周期开始时生效。 */
  pendingTotalSeconds: number | null;
}

interface FocusTimerState extends TimerSnapshot {
  applyDefaultMinutes: (minutes: number) => void;
  start: () => void;
  pause: () => void;
  toggle: () => void;
  reset: () => void;
  tick: () => void;
}

function computeRemaining(endAt: number): number {
  return Math.max(0, Math.ceil((endAt - Date.now()) / 1000));
}

function loadSnapshot(): TimerSnapshot {
  const fallback: TimerSnapshot = {
    totalSeconds: DEFAULT_SECONDS,
    remaining: DEFAULT_SECONDS,
    running: false,
    endAt: null,
    pendingTotalSeconds: null,
  };
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return fallback;
    const parsed = JSON.parse(raw) as Partial<TimerSnapshot>;
    const total = Number.isFinite(parsed.totalSeconds) && (parsed.totalSeconds as number) >= 60
      ? Math.floor(parsed.totalSeconds as number)
      : DEFAULT_SECONDS;
    const pending = Number.isFinite(parsed.pendingTotalSeconds) && (parsed.pendingTotalSeconds as number) >= 60
      ? Math.floor(parsed.pendingTotalSeconds as number)
      : null;
    let running = parsed.running === true;
    let endAt = running && typeof parsed.endAt === "number" && Number.isFinite(parsed.endAt)
      ? parsed.endAt
      : null;
    let remaining = Number.isFinite(parsed.remaining)
      ? Math.max(0, Math.min(total, Math.floor(parsed.remaining as number)))
      : total;
    if (running) {
      if (endAt === null) {
        running = false;
        remaining = Math.max(0, remaining);
      } else {
        remaining = Math.min(total, computeRemaining(endAt));
        if (remaining <= 0) {
          running = false;
          endAt = null;
        }
      }
    }
    return { totalSeconds: total, remaining, running, endAt, pendingTotalSeconds: pending };
  } catch {
    return fallback;
  }
}

/** 在 reset / 下一周期开始时应用暂存的新时长。 */
function resolvePending(state: TimerSnapshot): TimerSnapshot {
  const pending = state.pendingTotalSeconds;
  if (pending === null || pending === state.totalSeconds) {
    return { ...state, pendingTotalSeconds: null };
  }
  return { ...state, totalSeconds: pending, remaining: pending, pendingTotalSeconds: null };
}

function persist(snapshot: TimerSnapshot): void {
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify(snapshot));
  } catch {
    // localStorage 不可用时仅保留内存态。
  }
}

let tickHandle: ReturnType<typeof setInterval> | null = null;

function ensureTicker(): void {
  if (tickHandle !== null || typeof window === "undefined") return;
  tickHandle = setInterval(() => useFocusTimer.getState().tick(), TICK_MS);
}

function stopTicker(): void {
  if (tickHandle !== null) {
    clearInterval(tickHandle);
    tickHandle = null;
  }
}

const initialSnapshot = loadSnapshot();

export const useFocusTimer = create<FocusTimerState>((set, get) => ({
  ...initialSnapshot,

  applyDefaultMinutes: (minutes) => {
    const total = Math.max(1, Math.round(minutes)) * 60;
    const state = get();
    // 当前周期已开始（运行中或暂停中）时只暂存新时长，保持 totalSeconds / endAt 不变，
    // 避免进度环与结束提示失真；在 reset / 下一周期开始时再生效。
    const cycleActive = state.running || state.remaining < state.totalSeconds;
    const next: TimerSnapshot = cycleActive
      ? { ...state, pendingTotalSeconds: total }
      : { totalSeconds: total, remaining: total, running: false, endAt: null, pendingTotalSeconds: null };
    set(next);
    persist(next);
  },

  start: () => {
    if (get().running) return;
    const state = get();
    // 上一周期已结束（remaining === 0）：应用暂存时长后再开启下一周期。
    const base = state.remaining <= 0 ? resolvePending(state) : state;
    const remaining = base.remaining <= 0 ? base.totalSeconds : base.remaining;
    const endAt = Date.now() + remaining * 1000;
    const next: TimerSnapshot = {
      totalSeconds: base.totalSeconds,
      remaining,
      running: true,
      endAt,
      pendingTotalSeconds: base.pendingTotalSeconds,
    };
    set(next);
    ensureTicker();
    persist(next);
  },

  pause: () => {
    const { running, endAt, totalSeconds, remaining, pendingTotalSeconds } = get();
    if (!running) return;
    const left = endAt !== null
      ? Math.max(0, Math.min(totalSeconds, computeRemaining(endAt)))
      : remaining;
    stopTicker();
    const next: TimerSnapshot = {
      totalSeconds,
      remaining: left,
      running: false,
      endAt: null,
      pendingTotalSeconds,
    };
    set(next);
    persist(next);
  },

  toggle: () => {
    if (get().running) get().pause();
    else get().start();
  },

  reset: () => {
    stopTicker();
    const next = resolvePending(get());
    const applied: TimerSnapshot = {
      totalSeconds: next.totalSeconds,
      remaining: next.totalSeconds,
      running: false,
      endAt: null,
      pendingTotalSeconds: null,
    };
    set(applied);
    persist(applied);
  },

  tick: () => {
    const { running, endAt, totalSeconds, remaining, pendingTotalSeconds } = get();
    if (!running || endAt === null) return;
    const left = Math.min(totalSeconds, computeRemaining(endAt));
    if (left <= 0) {
      stopTicker();
      // 结束提示按本周期 totalSeconds 计算，pending 留待 reset / 下一周期 start 应用。
      const next: TimerSnapshot = {
        totalSeconds,
        remaining: 0,
        running: false,
        endAt: null,
        pendingTotalSeconds,
      };
      set(next);
      persist(next);
      return;
    }
    if (left !== remaining) set({ remaining: left });
  },
}));

// 模块加载时若恢复出仍在计时的状态，立即续跑本地 ticker。
if (initialSnapshot.running) ensureTicker();
