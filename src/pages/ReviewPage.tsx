import {
  ActionIcon,
  Alert,
  Button,
  Modal,
  TextInput,
  Textarea,
  Tooltip,
} from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconAlertCircle,
  IconCheck,
  IconCirclePlus,
  IconRefresh,
  IconRepeat,
  IconTrash,
} from "@tabler/icons-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import PageShell from "../components/PageShell";
import { SkeletonList } from "../components/Skeleton";
import {
  createReview,
  deleteReview,
  listReviews,
  rateReview,
  updateReviewStatus,
  type ReviewItem,
  type ReviewRating,
} from "../lib/studyApi";

const RATING_META: { value: ReviewRating; label: string; hint: string }[] = [
  { value: "again", label: "忘了", hint: "明天再复习一次" },
  { value: "hard", label: "模糊", hint: "间隔延长 20%" },
  { value: "good", label: "记住", hint: "按间隔逐步拉长" },
  { value: "easy", label: "简单", hint: "更长的间隔" },
];

function todayString(): string {
  const now = new Date();
  const month = String(now.getMonth() + 1).padStart(2, "0");
  const day = String(now.getDate()).padStart(2, "0");
  return `${now.getFullYear()}-${month}-${day}`;
}

/** 复习计划：按日期分组的日程卡，完成勾选在卡片右侧第一位。 */
export default function ReviewPage() {
  const [items, setItems] = useState<ReviewItem[]>([]);
  const [filter, setFilter] = useState<string>("pending");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);

  const [modalOpen, setModalOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [title, setTitle] = useState("");
  const [content, setContent] = useState("");
  const [weakPoints, setWeakPoints] = useState("");
  const [actionItems, setActionItems] = useState("");
  const [reviewDate, setReviewDate] = useState(todayString());

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setItems(await listReviews("all"));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const today = todayString();

  const counts = useMemo(
    () => ({
      pending: items.filter((item) => item.status === "pending").length,
      done: items.filter((item) => item.status === "done").length,
      all: items.length,
    }),
    [items],
  );

  const groups = useMemo(() => {
    const visible = items.filter((item) => filter === "all" || item.status === filter);
    const pending = visible.filter((item) => item.status === "pending");
    return [
      {
        key: "overdue",
        label: "已逾期",
        items: pending
          .filter((item) => item.reviewDate < today)
          .sort((a, b) => a.reviewDate.localeCompare(b.reviewDate)),
      },
      {
        key: "today",
        label: "今天",
        items: pending.filter((item) => item.reviewDate === today),
      },
      {
        key: "upcoming",
        label: "接下来",
        items: pending
          .filter((item) => item.reviewDate > today)
          .sort((a, b) => a.reviewDate.localeCompare(b.reviewDate)),
      },
      {
        key: "done",
        label: "已完成",
        items: visible
          .filter((item) => item.status === "done")
          .sort((a, b) => b.reviewDate.localeCompare(a.reviewDate)),
      },
    ].filter((group) => group.items.length > 0);
  }, [items, filter, today]);

  const openCreate = () => {
    setTitle("");
    setContent("");
    setWeakPoints("");
    setActionItems("");
    setReviewDate(todayString());
    setFormError(null);
    setModalOpen(true);
  };

  const save = async () => {
    if (!title.trim()) {
      setFormError("请填写复习标题");
      return;
    }
    if (!content.trim()) {
      setFormError("请填写复习内容");
      return;
    }
    setSaving(true);
    setFormError(null);
    try {
      await createReview({
        title: title.trim(),
        content: content.trim(),
        weakPoints: weakPoints.trim() || undefined,
        actionItems: actionItems.trim() || undefined,
        reviewDate: reviewDate || undefined,
      });
      notifications.show({ message: "复习任务已创建", color: "green" });
      setModalOpen(false);
      await load();
    } catch (err) {
      setFormError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const toggle = async (item: ReviewItem) => {
    const next = item.status === "done" ? "pending" : "done";
    setBusyId(item.id);
    try {
      await updateReviewStatus(item.id, next);
      setItems((prev) => prev.map((row) => (row.id === item.id ? { ...row, status: next } : row)));
      if (next === "done") {
        notifications.show({ message: "复习完成，很棒", color: "green" });
      }
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
    } finally {
      setBusyId(null);
    }
  };

  const rate = async (item: ReviewItem, rating: ReviewRating) => {
    setBusyId(item.id);
    try {
      const updated = await rateReview(item.id, rating);
      setItems((prev) => prev.map((row) => (row.id === item.id ? updated : row)));
      notifications.show({
        message: `已排期：下次复习 ${updated.reviewDate}（间隔 ${updated.intervalDays} 天）`,
        color: "green",
      });
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
    } finally {
      setBusyId(null);
    }
  };

  const remove = async (item: ReviewItem) => {
    if (!window.confirm(`确定删除复习任务「${item.title}」吗？`)) return;
    setBusyId(item.id);
    try {
      await deleteReview(item.id);
      setItems((prev) => prev.filter((row) => row.id !== item.id));
      notifications.show({ message: "已删除", color: "gray" });
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
    } finally {
      setBusyId(null);
    }
  };

  return (
    <PageShell
      title="复习计划"
      description="把要巩固的内容排进日程，到点回来看看，学过的不再忘"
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
          <Button size="sm" leftSection={<IconCirclePlus size={16} stroke={2} />} onClick={openCreate}>
            新建复习任务
          </Button>
        </>
      }
    >
      <div className="ls-pills" role="tablist" aria-label="复习状态筛选">
        {(
          [
            ["pending", "待复习"],
            ["done", "已完成"],
            ["all", "全部"],
          ] as const
        ).map(([value, label]) => (
          <button
            key={value}
            type="button"
            role="tab"
            aria-selected={filter === value}
            className={`ls-pill${filter === value ? " is-active" : ""}`}
            onClick={() => setFilter(value)}
          >
            {label}
            <span className="ls-pill-count">{counts[value]}</span>
          </button>
        ))}
      </div>

      {error && (
        <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
          {error}
        </Alert>
      )}

      {loading ? (
        <SkeletonList count={3} lines={2} />
      ) : groups.length === 0 ? (
        <div className="ls-card">
          <div className="ls-empty">
            <div className="ls-empty-icon">
              <IconRepeat size={22} stroke={1.7} />
            </div>
            <div className="ls-empty-title">
              {filter === "done" ? "还没有已完成的复习" : "暂无待复习任务"}
            </div>
            <div>
              {filter === "done"
                ? "完成一条复习任务后会出现在这里"
                : "把今天想巩固的知识点排进来，按时回顾"}
            </div>
            {filter !== "done" && (
              <Button
                className="ls-empty-cta"
                size="xs"
                leftSection={<IconCirclePlus size={14} />}
                onClick={openCreate}
              >
                新建复习任务
              </Button>
            )}
          </div>
        </div>
      ) : (
        <>
          <div style={{ display: "flex", flexDirection: "column", gap: 22 }}>
            {groups.map((group) => (
              <section key={group.key}>
                <div className="ls-group-label" data-tone={group.key === "overdue" ? "overdue" : undefined}>
                  {group.label}
                  <span className="count">{group.items.length}</span>
                </div>
                <div className="ls-stack ls-stagger" style={{ marginTop: 10 }}>
                  {group.items.map((item) => {
                    const done = item.status === "done";
                    const tone =
                      group.key === "done"
                        ? "done"
                        : group.key === "today"
                          ? "today"
                          : group.key === "overdue"
                            ? "overdue"
                            : undefined;
                    const month = Number(item.reviewDate.slice(5, 7));
                    const day = Number(item.reviewDate.slice(8, 10));
                    return (
                      <article
                        key={item.id}
                        className="ls-card ls-card-hover ls-agenda ls-hover-row"
                        style={{ opacity: done ? 0.72 : 1 }}
                      >
                        <div className="ls-agenda-date" data-tone={tone}>
                          <span className="ls-agenda-day">{day}</span>
                          <span className="ls-agenda-mon">{month}月</span>
                        </div>

                        <div className="ls-agenda-main">
                          <div
                            className="ls-agenda-title"
                            style={{ textDecoration: done ? "line-through" : undefined }}
                          >
                            {item.title}
                          </div>
                          <div className="ls-agenda-content">{item.content}</div>
                          {item.weakPoints && (
                            <div className="ls-agenda-line">
                              <b style={{ color: "var(--danger)" }}>薄弱点</b>
                              {item.weakPoints}
                            </div>
                          )}
                          {item.actionItems && (
                            <div className="ls-agenda-line">
                              <b style={{ color: "var(--brand)" }}>行动项</b>
                              {item.actionItems}
                            </div>
                          )}
                          {!done && (
                            <div style={{ display: "flex", alignItems: "center", gap: 6, marginTop: 8, flexWrap: "wrap" }}>
                              <span className="ls-muted" style={{ fontSize: 12 }}>
                                今天复习得怎么样：
                              </span>
                              {RATING_META.map(({ value, label, hint }) => (
                                <Tooltip key={value} label={hint}>
                                  <Button
                                    size="compact-xs"
                                    variant="light"
                                    color={value === "again" ? "red" : value === "easy" ? "teal" : "brand"}
                                    disabled={busyId === item.id}
                                    onClick={() => void rate(item, value)}
                                  >
                                    {label}
                                  </Button>
                                </Tooltip>
                              ))}
                            </div>
                          )}
                        </div>

                        <div className="ls-agenda-side">
                          <Tooltip label={done ? "重新打开" : "完成复习"}>
                            <button
                              type="button"
                              className="ls-check"
                              data-done={done}
                              disabled={busyId === item.id}
                              aria-label={done ? "重新打开" : "完成复习"}
                              onClick={() => void toggle(item)}
                            >
                              <IconCheck size={13} stroke={3} />
                            </button>
                          </Tooltip>
                          <span className="ls-hover-actions" style={{ display: "inline-flex" }}>
                            <Tooltip label="删除">
                              <ActionIcon
                                size={28}
                                radius={8}
                                color="red"
                                loading={busyId === item.id}
                                aria-label="删除"
                                onClick={() => void remove(item)}
                              >
                                <IconTrash size={15} stroke={1.8} />
                              </ActionIcon>
                            </Tooltip>
                          </span>
                        </div>
                      </article>
                    );
                  })}
                </div>
              </section>
            ))}
          </div>
          <div className="ls-muted" style={{ textAlign: "center" }}>
            共 {items.length} 条复习任务 · 点右侧圆圈即可完成
          </div>
        </>
      )}

      <Modal opened={modalOpen} onClose={() => setModalOpen(false)} title="新建复习任务" size="lg">
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          {formError && (
            <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
              {formError}
            </Alert>
          )}
          <TextInput
            label="复习标题"
            placeholder="如：极限计算与等价无穷小回顾"
            value={title}
            onChange={(event) => setTitle(event.currentTarget.value)}
            required
          />
          <Textarea
            label="复习内容"
            placeholder="要回顾的公式、题型或章节要点"
            minRows={3}
            autosize
            value={content}
            onChange={(event) => setContent(event.currentTarget.value)}
            required
          />
          <div className="ls-form-grid">
            <TextInput
              label="重点薄弱点"
              placeholder="如：泰勒展开、洛必达法则（可选）"
              value={weakPoints}
              onChange={(event) => setWeakPoints(event.currentTarget.value)}
            />
            <TextInput
              label="复习日期"
              type="date"
              value={reviewDate}
              onChange={(event) => setReviewDate(event.currentTarget.value)}
            />
          </div>
          <Textarea
            label="行动项"
            placeholder="如：重做 10 道极限题，整理错题（可选）"
            minRows={2}
            autosize
            value={actionItems}
            onChange={(event) => setActionItems(event.currentTarget.value)}
          />
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 4 }}>
            <Button variant="default" onClick={() => setModalOpen(false)}>
              取消
            </Button>
            <Button loading={saving} onClick={() => void save()}>
              创建任务
            </Button>
          </div>
        </div>
      </Modal>
    </PageShell>
  );
}