import { useId } from "react";
import type { CSSProperties } from "react";

export interface BrandMarkProps {
  size?: number;
  /** 圆角（像素）；默认按 22.7% 比例，与 1024 母版 rx=232 一致。 */
  radius?: number;
  style?: CSSProperties;
  className?: string;
}

/** 1024 视图下的默认圆角（232 / 1024 ≈ 22.7%）。 */
const BASE_RX = 232;

/** 书本与星芒路径（1024 视图，对称居中；与 brand/studia-mark.svg 同一母版）。 */
const BOOK_PATH =
  "M512 520C462 446 380 424 276 424Q264 424 264 436V676Q264 688 276 688C388 688 460 724 498 784Q512 806 526 784C564 724 636 688 748 688Q760 688 760 676V436Q760 424 748 424C644 424 562 446 512 520Z";
const SPARK_PATH =
  "M512 236C517 300 550 338 632 352C550 366 517 404 512 466C507 404 474 366 392 352C474 338 507 300 512 236Z";

/**
 * 应用品牌标：靛蓝渐变圆角方块 + 白色「摊开的书页托起四角星芒」。
 * 全站唯一品牌符号，与桌面图标同源（brand/studia-mark.svg）。
 */
export default function BrandMark({ size = 26, radius, style, className }: BrandMarkProps) {
  const uid = useId().replace(/[^a-zA-Z0-9_-]/g, "");
  const bgId = `sm-bg-${uid}`;
  const sheenId = `sm-sheen-${uid}`;
  const clipId = `sm-clip-${uid}`;
  const rx = radius != null ? Math.max(0, Math.min(512, (radius / size) * 1024)) : BASE_RX;

  return (
    <span
      className={`ls-brand-mark${className ? ` ${className}` : ""}`}
      aria-hidden
      style={{ width: size, height: size, ...style }}
    >
      <svg width={size} height={size} viewBox="0 0 1024 1024" fill="none" style={{ display: "block" }}>
        <defs>
          <linearGradient id={bgId} x1="96" y1="48" x2="928" y2="976" gradientUnits="userSpaceOnUse">
            <stop offset="0" stopColor="#6D66F4" />
            <stop offset="0.5" stopColor="#4F46E5" />
            <stop offset="1" stopColor="#3730A3" />
          </linearGradient>
          <radialGradient
            id={sheenId}
            cx="0"
            cy="0"
            r="1"
            gradientUnits="userSpaceOnUse"
            gradientTransform="translate(512 -40) scale(600 440)"
          >
            <stop offset="0" stopColor="#FFFFFF" stopOpacity="0.26" />
            <stop offset="0.65" stopColor="#FFFFFF" stopOpacity="0" />
          </radialGradient>
          <clipPath id={clipId}>
            <rect width="1024" height="1024" rx={rx} />
          </clipPath>
        </defs>
        <g clipPath={`url(#${clipId})`}>
          <rect width="1024" height="1024" fill={`url(#${bgId})`} />
          <rect width="1024" height="1024" fill={`url(#${sheenId})`} />
          <g transform="translate(512 516) scale(1.06) translate(-512 -516)" fill="#FFFFFF">
            <path d={BOOK_PATH} />
            <path d={SPARK_PATH} />
          </g>
        </g>
      </svg>
    </span>
  );
}