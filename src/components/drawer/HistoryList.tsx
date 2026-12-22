import { Fragment } from "react";
import type { SessionGroup } from "../../types/session";
import HistoryItem from "./HistoryItem";

export interface HistoryListProps {
  groups: SessionGroup[];
  activeId?: string;
  onSelect: (id: string) => void;
  onRename: (id: string, title: string) => void;
  onTogglePin: (id: string) => void;
  onDelete: (id: string) => void;
}

/** 会话列表（可滚动区）：置顶 / 今天 / 更早。 */
export default function HistoryList({
  groups,
  activeId,
  onSelect,
  onRename,
  onTogglePin,
  onDelete,
}: HistoryListProps) {
  return (
    <div className="ls-scroll" style={{ flex: 1, minHeight: 0, padding: "0 10px 12px" }}>
      {groups.map((group) => (
        <Fragment key={group.label}>
          <div className="ls-history-label">{group.label}</div>
          {group.sessions.map((session) => (
            <HistoryItem
              key={session.id}
              session={session}
              active={session.id === activeId}
              onSelect={() => onSelect(session.id)}
              onRename={(title) => onRename(session.id, title)}
              onTogglePin={() => onTogglePin(session.id)}
              onDelete={() => onDelete(session.id)}
            />
          ))}
        </Fragment>
      ))}
    </div>
  );
}