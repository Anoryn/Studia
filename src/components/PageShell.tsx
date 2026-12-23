import { Link, useLocation } from "react-router-dom";
import type { ReactNode } from "react";

export interface PageShellProps {
  title: string;
  description?: ReactNode;
  actions?: ReactNode;
  children: ReactNode;
  maxWidth?: number;
}

const tools = [
  ["/study", "今日学习"],
  ["/plans", "学习计划"],
  ["/checkin", "每日打卡"],
  ["/mistakes", "错题本"],
  ["/review", "复习计划"],
];
const assistant = [
  ["/assistant?tab=qa", "智能答疑"],
  ["/assistant?tab=diagnosis", "学习诊断"],
];
export default function PageShell({
  title,
  description,
  actions,
  children,
  maxWidth,
}: PageShellProps) {
  const { pathname, search } = useLocation();
  const isAssistant = pathname === "/assistant";
  const view = isAssistant ? (new URLSearchParams(search).get("tab") === "diagnosis" ? "diagnosis" : "qa") : pathname.slice(1);
  const links = isAssistant ? assistant : tools.some(([path]) => path === pathname) ? tools : [];
  const current = isAssistant ? `/assistant?tab=${view}` : pathname;
  return (
    <div className="ls-scroll ls-page" data-view={view} key={view}>
      <div
        className="ls-page-inner"
        style={maxWidth !== undefined ? { maxWidth: maxWidth + 64 } : undefined}
      >
        {links.length > 0 && (
          <nav aria-label={isAssistant ? "AI 助手" : "学习工具"} className="section-nav">
            {links.map(([to, text]) => (
              <Link key={to} to={to} aria-current={current === to ? "page" : undefined}>{text}</Link>
            ))}
          </nav>
        )}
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
