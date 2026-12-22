import { ActionIcon, Alert, Button, Tooltip } from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconAlertCircle,
  IconBell,
  IconCalendarCheck,
  IconChecklist,
  IconChecks,
  IconRefresh,
  IconRulerMeasure,
  IconTarget,
} from "@tabler/icons-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import PageShell from "../components/PageShell";
import { SkeletonRows } from "../components/Skeleton";
import { formatTimestamp } from "../lib/format";
import {
  listMessages,
  readAllMessages,
  readMessage,
  type MessageItem,
} from "../lib/studyApi";

const TYPE_META: Record<
  string,
  { label: string; tone: "brand" | "sky" | "green" | "orange" | "rose" | "stone"; icon: typeof IconBell }
> = {
  plan: { label: "学习计划", tone: "brand", icon: IconTarget },
  task: { label: "任务", tone: "sky", icon: IconChecklist },
  checkin: { label: "打卡", tone: "green", icon: IconCalendarCheck },
  diagnosis: { label: "学习诊断", tone: "orange", icon: IconRulerMeasure },
  reminder: { label: "提醒", tone: "rose", icon: IconBell },
  system: { label: "系统", tone: "stone", icon: IconBell },
};

const STATUS_TEXT: Record<string, string> = {
  in_progress: "进行中",
  paused: "已暂停",
  completed: "已完成",
};

/** 把后端文案里的英文枚举翻译成中文，并从「计划状态已更新」提炼出有信息量的标题。 */
function humanize(item: MessageItem): { title: string; content: string } {
  const match = item.content.match(/学习计划「(.+?)」状态已更新为\s*(\w+)/);
  if (match) {
    const name = match[1];
    const label = STATUS_TEXT[match[2]] ?? match[2];
    return {
      title: `《${name}》${label}`,
      content: `学习计划「${name}」${label}${label === "已完成" ? "" : "，可在「学习计划」中恢复"}。`,
    };
  }
  const content = item.content
    .replace(/状态已更新为\s*paused/g, "已暂停")
    .replace(/状态已更新为\s*completed/g, "已完成")
    .replace(/状态已更新为\s*in_progress/g, "进行中");
  return { title: item.title, content };
}

/** 消息中心：计划变动、打卡与诊断通知，支持已读标记。 */
export default function MessagesPage() {
  const navigate = useNavigate();
  const [items, setItems] = useState<MessageItem[]>([]);
  const [filter, setFilter] = useState<string>("all");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setItems(await listMessages());
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const unreadCount = useMemo(() => items.filter((item) => !item.read).length, [items]);
  const visible = useMemo(
    () => (filter === "unread" ? items.filter((item) => !item.read) : items),
    [items, filter],
  );

  const markOne = async (item: MessageItem) => {
    if (item.read) return;
    setItems((prev) => prev.map((row) => (row.id === item.id ? { ...row, read: true } : row)));
    try {
      await readMessage(item.id);
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
      void load();
    }
  };

  const markAll = async () => {
    try {
      await readAllMessages();
      setItems((prev) => prev.map((row) => ({ ...row, read: true })));
      notifications.show({ message: "已全部标为已读", color: "green" });
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
    }
  };

  return (
    <PageShell
      title="消息中心"
      description="查看学习提醒、计划变动和诊断通知。"
      actions={
        <>
          <Tooltip label="刷新">
            <ActionIcon
              variant="default"
              size={34}
              radius={8}
              aria-label="刷新"
              loading={loading}
              onClick={() => void load()}
            >
              <IconRefresh size={16} stroke={1.8} />
            </ActionIcon>
          </Tooltip>
          <Button
            variant="light"
            leftSection={<IconChecks size={16} stroke={1.9} />}
            disabled={unreadCount === 0}
            onClick={() => void markAll()}
          >
            全部已读
          </Button>
        </>
      }
    >
      <div className="ls-pills" role="tablist" aria-label="消息筛选">
        <button
          type="button"
          role="tab"
          aria-selected={filter === "all"}
          className={`ls-pill${filter === "all" ? " is-active" : ""}`}
          onClick={() => setFilter("all")}
        >
          全部
          <span className="ls-pill-count">{items.length}</span>
        </button>
        <button
          type="button"
          role="tab"
          aria-selected={filter === "unread"}
          className={`ls-pill${filter === "unread" ? " is-active" : ""}`}
          onClick={() => setFilter("unread")}
        >
          未读
          <span className="ls-pill-count">{unreadCount}</span>
        </button>
      </div>

      {error && (
        <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
          {error}
        </Alert>
      )}

      {loading ? (
        <SkeletonRows rows={4} />
      ) : visible.length === 0 ? (
        <div className="ls-card">
          <div className="ls-empty">
            <div className="ls-empty-icon">
              <IconBell size={22} stroke={1.7} />
            </div>
            <div className="ls-empty-title">
              {filter === "unread" ? "没有未读消息" : "暂时没有消息"}
            </div>
            <div>创建学习计划、完成打卡或生成诊断后，通知会出现在这里</div>
            {filter === "unread" && items.length > 0 && (
              <Button className="ls-empty-cta" size="xs" variant="light" onClick={() => setFilter("all")}>
                查看全部消息
              </Button>
            )}
          </div>
        </div>
      ) : (
        <div className="ls-card ls-stagger" style={{ overflow: "hidden" }}>
          {visible.map((raw, index) => {
            const meta = TYPE_META[raw.type] ?? TYPE_META.system;
            const Icon = meta.icon;
            const text = humanize(raw);
            return (
              <div
                key={raw.id}
                className="ls-msg-item"
                data-unread={raw.read ? "false" : "true"}
                style={index > 0 ? { borderTop: "1px solid var(--line)" } : undefined}
                role={raw.read ? undefined : "button"}
                tabIndex={raw.read ? undefined : 0}
                onKeyDown={(event) => {
                  if (!raw.read && (event.key === "Enter" || event.key === " ")) {
                    event.preventDefault();
                    void markOne(raw);
                  }
                }}
                onClick={() => void markOne(raw)}
              >
                <span className="ls-soft" data-tone={meta.tone}>
                  <Icon size={17} stroke={1.9} />
                </span>
                <div className="ls-msg-main">
                  <div className="ls-msg-title">{text.title}</div>
                  <div className="ls-msg-content">{text.content}</div>
                  <div className="ls-msg-meta">
                    <span className="ls-chip">{meta.label}</span>
                    <span>{formatTimestamp(raw.createdAt)}</span>
                    {!raw.read && (
                      <span style={{ color: "var(--brand)", fontWeight: 600 }}>未读</span>
                    )}
                  </div>
                </div>
              </div>
            );
          })}
        </div>
      )}

      <div style={{ textAlign: "center", fontSize: 12.5, color: "var(--ink-3)" }}>
        想看看需要做的事？
        <Button variant="subtle" size="compact-xs" ml={4} onClick={() => navigate("/study")}>
          回到学习空间 →
        </Button>
      </div>
    </PageShell>
  );
}