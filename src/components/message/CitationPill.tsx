export interface CitationPillProps {
  index: number;
  /** 来源标题（hover 提示用）。 */
  label: string;
  title: string;
  onClick?: () => void;
  compact?: boolean;
}

/** 正文里的引用：只渲染成上标数字 [n]，点击打开原文抽屉。 */
export default function CitationPill({ index, title, label, onClick }: CitationPillProps) {
  return (
    <button
      type="button"
      className="ls-cite"
      title={`${title}${label && label !== title ? ` · ${label}` : ""}`}
      aria-label={`查看引用 ${index}：${title}`}
      onClick={onClick}
    >
      {index}
    </button>
  );
}