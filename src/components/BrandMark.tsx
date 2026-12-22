export interface BrandMarkProps {
  size?: number;
  style?: React.CSSProperties;
  className?: string;
}


/** 书页托起日出，与湖面版画呼应。 */
export default function BrandMark({ size = 32, style, className }: BrandMarkProps) {
  return (
    <svg aria-hidden="true" width={size} height={size} viewBox="0 0 40 40" fill="none"
      className={`ls-brand-mark ${className ?? ""}`} style={style}>
      <circle cx="20" cy="13.5" r="8.5" fill="var(--sun)" />
      <path fill="var(--brand)" d="M2 14q10 0 17 8v14Q11 29 2 29zm36 0q-10 0-17 8v14q8-7 17-7z" />
      <path stroke="var(--bg)" strokeWidth="1.6" d="M0 13q12 0 20 9 8-9 20-9" />
      <path stroke="var(--bg)" strokeWidth="1.3" d="M2 23q8 0 14 6m22-6q-8 0-14 6" />
    </svg>
  );
}
