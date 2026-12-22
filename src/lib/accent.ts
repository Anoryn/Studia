import { useComputedColorScheme } from "@mantine/core";
import { useEffect } from "react";
import { create } from "zustand";

/** 强调色：同时覆盖自研 CSS 变量（--brand*）与 Mantine 主色变量（--mantine-primary-color-*）。 */
export type AccentKey = "pine" | "indigo" | "violet" | "emerald" | "sky" | "rose";

const ACCENT_KEY = "studia:accent";

export const ACCENT_OPTIONS: { key: AccentKey; label: string; swatch: string }[] = [
  { key: "pine", label: "松绿", swatch: "#1c6555" },
  { key: "indigo", label: "靛蓝", swatch: "#4f46e5" },
  { key: "violet", label: "紫罗兰", swatch: "#7c3aed" },
  { key: "sky", label: "天蓝", swatch: "#0284c7" },
  { key: "emerald", label: "翡翠绿", swatch: "#059669" },
  { key: "rose", label: "玫红", swatch: "#e11d48" },
];

/** 10 档色板（50 → 900），与 Mantine 的 0–9 档一一对应。 */
const SHADES: Record<AccentKey, string[]> = {
  pine: ["#e3f0e7", "#d3ebdc", "#b4d7c5", "#9ddabc", "#88cfaf", "#418971", "#1c6555", "#114d41", "#123f35", "#0c342c"],
  indigo: ["#eef2ff", "#e0e7ff", "#c7d2fe", "#a5b4fc", "#818cf8", "#6366f1", "#4f46e5", "#4338ca", "#3730a3", "#312e81"],
  violet: ["#f5f3ff", "#ede9fe", "#ddd6fe", "#c4b5fd", "#a78bfa", "#8b5cf6", "#7c3aed", "#6d28d9", "#5b21b6", "#4c1d95"],
  sky: ["#f0f9ff", "#e0f2fe", "#bae6fd", "#7dd3fc", "#38bdf8", "#0ea5e9", "#0284c7", "#0369a1", "#075985", "#0c4a6e"],
  emerald: ["#ecfdf5", "#d1fae5", "#a7f3d0", "#6ee7b7", "#34d399", "#10b981", "#059669", "#047857", "#065f46", "#064e3b"],
  rose: ["#fff1f2", "#ffe4e6", "#fecdd3", "#fda4af", "#fb7185", "#f43f5e", "#e11d48", "#be123c", "#9f1239", "#881337"],
};

function readAccent(): AccentKey {
  try {
    const value = localStorage.getItem(ACCENT_KEY);
    if (value !== null && value in SHADES) return value as AccentKey;
  } catch {
    /* localStorage 不可用时用默认色 */
  }
  return "pine";
}

interface AccentState {
  accent: AccentKey;
  setAccent: (accent: AccentKey) => void;
}

export const useAccentStore = create<AccentState>((set) => ({
  accent: readAccent(),
  setAccent: (accent) => {
    try {
      localStorage.setItem(ACCENT_KEY, accent);
    } catch {
      /* 忽略存储失败 */
    }
    set({ accent });
  },
}));

/** 把强调色写到根元素：CSS 变量 + Mantine 主色变量（light 用第 6 档、dark 用第 4 档，与主题 primaryShade 一致）。 */
export function applyAccent(accent: AccentKey, isDark: boolean): void {
  const shades = SHADES[accent] ?? SHADES.pine;
  const root = document.documentElement;
  root.dataset.accent = accent;

  const filledIndex = isDark ? 4 : 6;
  const brand = shades[filledIndex];
  const hover = shades[isDark ? 3 : 7];
  const soft = isDark
    ? `color-mix(in srgb, ${brand} 16%, transparent)`
    : shades[0];
  const line = isDark
    ? `color-mix(in srgb, ${brand} 40%, transparent)`
    : shades[2];
  const onBrand = isDark ? "#0e0e10" : "#ffffff";

  const vars: Record<string, string> = {
    "--brand": brand,
    "--brand-hover": hover,
    "--brand-soft": soft,
    "--brand-line": line,
    "--on-brand": onBrand,
    "--mantine-color-brand-filled": brand,
    "--mantine-color-brand-filled-hover": hover,
    "--mantine-color-brand-contrast": onBrand,
    "--mantine-color-brand-light": soft,
    "--mantine-color-brand-light-color": isDark ? shades[3] : shades[7],
    "--mantine-primary-color-filled": brand,
    "--mantine-primary-color-filled-hover": hover,
    "--mantine-primary-color-light": soft,
    "--mantine-primary-color-light-hover": soft,
    "--mantine-primary-color-light-color": isDark ? shades[3] : shades[7],
    "--mantine-primary-color-contrast": onBrand,
  };
  shades.forEach((shade, index) => {
    vars[`--mantine-color-brand-${index}`] = shade;
    vars[`--mantine-primary-color-${index}`] = shade;
  });
  for (const [name, value] of Object.entries(vars)) {
    root.style.setProperty(name, value);
  }
}

/** 挂在 MantineProvider 内的无渲染同步器：强调色或深浅色变化时立即刷新变量。 */
export function AccentSync() {
  const accent = useAccentStore((state) => state.accent);
  const scheme = useComputedColorScheme("light");
  useEffect(() => {
    applyAccent(accent, scheme === "dark");
  }, [accent, scheme]);
  return null;
}