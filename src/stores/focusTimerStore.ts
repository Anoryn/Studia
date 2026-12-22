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
  };
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return fallback;
    const parsed = JSON.parse(raw) as Partial<TimerSnapshot>;
    const total = Number.isFinite(parsed.totalSeconds) && (parsed.totalSeconds as number) >= 60
      ? Math.floor(parsed.totalSeconds as number)
      : DEFAULT_SECONDS;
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
    return { totalSeconds: total, remaining, running, endAt };
  } catch {
    return fallback;
  }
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
    const prevTotal = get().totalSeconds;
    set((state) => {
      if (state.running) return { totalSeconds: total };
      // 未开始过（剩余等于原总时长）时跟随默认时长重置；暂停中保留已计时的剩余。
      const untouched = state.remaining === prevTotal;
      return {
        totalSeconds: total,
        remaining: untouched ? total : state.remaining,
      };
    });
    const next = get();
    persist({
      totalSeconds: next.totalSeconds,
      remaining: next.remaining,
      running: next.running,
      endAt: next.endAt,
    });
  },

  start: () => {
    if (get().running) return;
    let remaining = get().remaining;
    if (remaining <= 0) remaining = get().totalSeconds;
    const endAt = Date.now() + remaining * 1000;
    set({ running: true, endAt, remaining });
    ensureTicker();
    const next = get();
    persist({
      totalSeconds: next.totalSeconds,
      remaining: next.remaining,
      running: true,
      endAt,
    });
  },

  pause: () => {
    const { running, endAt, totalSeconds, remaining } = get();
    if (!running) return;
    const left = endAt !== null
      ? Math.max(0, Math.min(totalSeconds, computeRemaining(endAt)))
      : remaining;
    stopTicker();
    set({ running: false, endAt: null, remaining: left });
    persist({ totalSeconds, remaining: left, running: false, endAt: null });
  },

  toggle: () => {
    if (get().running) get().pause();
    else get().start();
  },

  reset: () => {
    stopTicker();
    const total = get().totalSeconds;
    set({ running: false, endAt: null, remaining: total });
    persist({ totalSeconds: total, remaining: total, running: false, endAt: null });
  },

  tick: () => {
    const { running, endAt, totalSeconds, remaining } = get();
    if (!running || endAt === null) return;
    const left = Math.min(totalSeconds, computeRemaining(endAt));
    if (left <= 0) {
      stopTicker();
      set({ remaining: 0, running: false, endAt: null });
      persist({ totalSeconds, remaining: 0, running: false, endAt: null });
      return;
    }
    if (left !== remaining) set({ remaining: left });
  },
}));

// 模块加载时若恢复出仍在计时的状态，立即续跑本地 ticker。
if (initialSnapshot.running) ensureTicker();
