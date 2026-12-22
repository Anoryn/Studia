import MarkdownBody from "./message/MarkdownBody";

export interface MathTextProps {
  content: string;
  /** 行内模式（标题等单行场景）：段落不换行、不额外留白。 */
  inline?: boolean;
  className?: string;
}

/**
 * 错题 / 计划 / 任务里的轻量 Markdown + KaTeX 文本。
 * 复用对话页的 MarkdownBody（GFM + remark-math + rehype-katex），公式与 AI 回答同一套排版；
 * 通过 `.ls-md-text` 收掉首尾段落外边距，嵌在卡片正文里不撑高行距。
 */
export default function MathText({ content, inline = false, className }: MathTextProps) {
  const classes = ["ls-md-text", inline ? "ls-md-text-inline" : "", className ?? ""]
    .filter(Boolean)
    .join(" ");
  if (inline) {
    return (
      <span className={classes}>
        <MarkdownBody content={content} />
      </span>
    );
  }
  return (
    <div className={classes}>
      <MarkdownBody content={content} />
    </div>
  );
}