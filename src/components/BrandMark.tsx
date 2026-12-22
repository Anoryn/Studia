import type { CSSProperties } from "react";

export interface BrandMarkProps {
  size?: number;
  /** 圆角；默认按尺寸比例（约 30%）。 */
  radius?: number;
  style?: CSSProperties;
  className?: string;
}

/** 应用品牌标：靛蓝圆角方块 + 白色 L 字母标。全站唯一品牌符号。 */
export default function BrandMark({ size = 26, radius, style, className }: BrandMarkProps) {
  return (
    <span
      className={`ls-brand-mark${className ? ` ${className}` : ""}`}
      aria-hidden
      style={{
        width: size,
        height: size,
        borderRadius: radius ?? Math.round(size * 0.3),
        ...style,
      }}
    >
      <svg
        width={Math.round(size * 0.62)}
        height={Math.round(size * 0.62)}
        viewBox="0 0 16 16"
        fill="none"
      >
        <path
          d="M4.2 2.6v10.8h7.6"
          stroke="currentColor"
          strokeWidth="2.3"
          strokeLinecap="round"
          strokeLinejoin="round"
        />
        <circle cx="11.8" cy="4.6" r="1.35" fill="currentColor" />
      </svg>
    </span>
  );
}