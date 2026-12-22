import { IconMessageCircle } from "@tabler/icons-react";
import { formatRelativeTime, type Session } from "../../types/session";
import HistoryItemMenu from "./HistoryItemMenu";

export interface HistoryItemProps {
  session: Session;
  active?: boolean;
  onSelect: () => void;
  onRename: (title: string) => void;
  onTogglePin: () => void;
  onDelete: () => void;
}

/** 单条会话：图标 + 标题 + 时间 + hover 显现的「…」菜单。 */
export default function HistoryItem({
  session,
  active = false,
  onSelect,
  onRename,
  onTogglePin,
  onDelete,
}: HistoryItemProps) {
  return (
    <div
      className="ls-history-item"
      data-active={active ? "true" : "false"}
      role="button"
      tabIndex={0}
      onClick={onSelect}
      onKeyDown={(event) => {
        if (event.target !== event.currentTarget) return;
        if (event.key === "Enter" || event.key === " ") {
          event.preventDefault();
          onSelect();
        }
      }}
    >
      <IconMessageCircle
        size={15}
        stroke={1.8}
        color={active ? "var(--brand)" : "var(--ink-3)"}
        style={{ marginTop: 2, flexShrink: 0 }}
      />
      <div style={{ flex: 1, minWidth: 0 }}>
        <div className="ls-history-item-title">{session.title}</div>
        <div className="ls-history-item-meta">
          <span style={{ color: "var(--ok)", lineHeight: 0 }}>
            <span
              style={{ display: "inline-block", width: 5, height: 5, borderRadius: "50%", background: "currentColor" }}
            />
          </span>
          本地 · {formatRelativeTime(session.updatedAt)}
        </div>
      </div>
      <div onClick={(event) => event.stopPropagation()} style={{ flexShrink: 0 }}>
        <HistoryItemMenu
          title={session.title}
          pinned={session.pinned}
          onRename={onRename}
          onTogglePin={onTogglePin}
          onDelete={onDelete}
        />
      </div>
    </div>
  );
}