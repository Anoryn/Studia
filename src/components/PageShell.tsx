import type { ReactNode } from "react";

export interface PageShellProps {
  title: string;
  description?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  maxWidth?: number;
}

/** 内容页统一外壳：可滚动区域 + 居中定宽（默认 960）+ 统一页头（24px 标题 + 13px 描述）。 */
export default function PageShell({
  title,
  description,
  actions,
  children,
  maxWidth,
}: PageShellProps) {
  return (
    <div className="ls-scroll ls-page">
      <div
        className="ls-page-inner"
        style={maxWidth !== undefined ? { maxWidth: maxWidth + 64 } : undefined}
      >
        <header className="ls-page-head">
          <div className="ls-page-head-main">
            <h1 className="ls-title">{title}</h1>
            {description && <p className="ls-desc">{description}</p>}
          </div>
          {actions && <div className="ls-actions">{actions}</div>}
        </header>
        {children}
      </div>
    </div>
  );
}