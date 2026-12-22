import type { CSSProperties } from "react";

/** 骨架屏基础块：带扫光动画的占位条。 */
export function SkeletonLine({
  w = "100%",
  h = 10,
  style,
}: {
  w?: number | string;
  h?: number;
  style?: CSSProperties;
}) {
  return <span className="ls-skeleton" style={{ width: w, height: h, ...style }} />;
}

/** 一张卡片形状的骨架：标题条 + 若干正文条。 */
export function SkeletonCard({
  lines = 3,
  padding = 20,
  linesWidth = ["38%", "92%", "70%"],
}: {
  lines?: number;
  padding?: number;
  linesWidth?: string[];
}) {
  return (
    <div className="ls-card" style={{ padding, display: "flex", flexDirection: "column", gap: 10 }}>
      <SkeletonLine w="34%" h={12} />
      {Array.from({ length: lines }).map((_, i) => (
        <SkeletonLine key={i} w={linesWidth[i % linesWidth.length]} h={9} />
      ))}
    </div>
  );
}

/** 列表页通用骨架：若干张卡片。 */
export function SkeletonList({ count = 3, lines = 3 }: { count?: number; lines?: number }) {
  return (
    <div className="ls-stack" aria-busy="true" aria-label="加载中">
      {Array.from({ length: count }).map((_, i) => (
        <SkeletonCard key={i} lines={lines} />
      ))}
    </div>
  );
}

/** 紧凑行列表骨架（打卡记录 / 消息）。 */
export function SkeletonRows({ rows = 5 }: { rows?: number }) {
  return (
    <div className="ls-card" aria-busy="true" aria-label="加载中">
      {Array.from({ length: rows }).map((_, i) => (
        <div
          key={i}
          style={{
            display: "flex",
            alignItems: "center",
            gap: 14,
            padding: "13px 16px",
            borderTop: i === 0 ? "none" : "1px solid var(--line)",
          }}
        >
          <SkeletonLine w={78} h={9} />
          <SkeletonLine w={`${30 + ((i * 13) % 28)}%`} h={9} />
          <SkeletonLine w={54} h={9} style={{ marginLeft: "auto" }} />
        </div>
      ))}
    </div>
  );
}