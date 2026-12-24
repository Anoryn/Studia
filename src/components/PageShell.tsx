import { useLocation } from "react-router-dom";
import type { ReactNode } from "react";

export interface PageShellProps {
  title: string;
  description?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  maxWidth?: number;
}

export default function PageShell({
  title,
  description,
  actions,
  children,
  maxWidth,
}: PageShellProps) {
  const { pathname } = useLocation();
  const view = pathname === "/assistant" ? "qa" : pathname.slice(1);
  return (
    <div className="ls-scroll ls-page" data-view={view} key={view}>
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
