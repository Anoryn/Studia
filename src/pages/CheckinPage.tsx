import {
  Alert,
  Button,
  Modal,
  NumberInput,
  SegmentedControl,
  Select,
  TextInput,
  Tooltip,
} from "@mantine/core";
import { notifications } from "@mantine/notifications";
import { IconAlertCircle, IconCalendarPlus, IconRefresh } from "@tabler/icons-react";
import { useCallback, useEffect, useState } from "react";
import { Link } from "react-router-dom";
import PageShell from "../components/PageShell";
import { SkeletonCard, SkeletonRows } from "../components/Skeleton";
import { getSettings } from "../lib/api";
import { formatListDate } from "../lib/format";
import {
  checkinHistory,
  listPlans,
  submitCheckin,
  supplementCheckin,
  todayTasks,
  type CheckinItem,
  type Plan,
  type TodayTask,
} from "../lib/studyApi";

const STATUS_OPTIONS = [
  { label: "已完成", value: "completed" },
  { label: "部分完成", value: "partial" },
  { label: "未完成", value: "incomplete" },
];

const STATUS_META: Record<string, { label: string; tone: "green" | "orange" | "red" }> = {
  completed: { label: "已完成", tone: "green" },
  partial: { label: "部分完成", tone: "orange" },
  incomplete: { label: "未完成", tone: "red" },
};

interface CheckinForm {
  planId: string;
  planName: string;
  date: string;
  status: "completed" | "incomplete" | "partial";
  studyDuration: number;
  weakPoints: string;
  remark: string;
  supplement: boolean;
}

/** 打卡页：今日任务 + 补卡 + 打卡记录（默认最近 7 条，可展开全部）。 */
export default function CheckinPage() {
  const [today, setToday] = useState<TodayTask[]>([]);
  const [todayDate, setTodayDate] = useState("");
  const [history, setHistory] = useState<CheckinItem[]>([]);
  const [plans, setPlans] = useState<Plan[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);
  const [form, setForm] = useState<CheckinForm | null>(null);
  const [showAllHistory, setShowAllHistory] = useState(false);
  // 打卡页默认专注时长：取「设置 → 学习提醒与专注」里的偏好（读取失败回退 60 分钟）。
  const [defaultFocus, setDefaultFocus] = useState(60);
  // 番茄钟 / 专注计时（秒）；默认时长取上面的 focusMinutes。
  const [timerTotal, setTimerTotal] = useState(defaultFocus * 60);
  const [remaining, setRemaining] = useState(defaultFocus * 60);
  const [timerRunning, setTimerRunning] = useState(false);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [todayResult, historyResult, planResult] = await Promise.all([
        todayTasks(),
        checkinHistory(),
        listPlans("in_progress"),
      ]);
      setToday(todayResult.items);
      setTodayDate(todayResult.date);
      setHistory(historyResult);
      setPlans(planResult);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    let cancelled = false;
    getSettings()
      .then((data) => {
        if (!cancelled && Number.isFinite(data.study.focusMinutes)) {
          setDefaultFocus(data.study.focusMinutes);
          setTimerTotal(data.study.focusMinutes * 60);
          setRemaining(data.study.focusMinutes * 60);
        }
      })
      .catch(() => undefined);
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    if (!timerRunning) return;
    const id = setInterval(() => {
      setRemaining((prev) => (prev > 0 ? prev - 1 : 0));
    }, 1000);
    return () => clearInterval(id);
  }, [timerRunning]);

  useEffect(() => {
    if (!timerRunning || remaining > 0) return;
    setTimerRunning(false);
    const minutes = Math.max(1, Math.round(timerTotal / 60));
    notifications.show({
      title: "专注结束",
      message: `已完成 ${minutes} 分钟专注，休息一下再继续吧`,
      color: "teal",
      autoClose: 10000,
    });
  }, [timerRunning, remaining, timerTotal]);

  const resetTimer = () => {
    setTimerRunning(false);
    const total = Math.max(1, defaultFocus) * 60;
    setTimerTotal(total);
    setRemaining(total);
  };

  const toggleTimer = () => {
    if (timerRunning) {
      setTimerRunning(false);
      return;
    }
    if (remaining === 0) {
      const total = Math.max(1, defaultFocus) * 60;
      setTimerTotal(total);
      setRemaining(total);
    }
    setTimerRunning(true);
  };

  const openSubmit = (task: TodayTask) => {
    setForm({
      planId: task.planId,
      planName: task.planName,
      date: todayDate,
      status: task.status ?? "completed",
      studyDuration: task.studyDuration || defaultFocus,
      weakPoints: task.weakPoints ?? "",
      remark: task.remark ?? "",
      supplement: false,
    });
  };

  const openSupplement = () => {
    if (plans.length === 0) {
      notifications.show({ message: "没有进行中的学习计划，无法补卡", color: "orange" });
      return;
    }
    setForm({
      planId: plans[0].id,
      planName: plans[0].name,
      date: todayDate,
      status: "completed",
      studyDuration: defaultFocus,
      weakPoints: "",
      remark: "",
      supplement: true,
    });
  };

  const save = async () => {
    if (!form) return;
    if (!form.planId) {
      notifications.show({ message: "请选择学习计划", color: "red" });
      return;
    }
    setSaving(true);
    try {
      const payload = {
        planId: form.planId,
        status: form.status,
        studyDuration: Number(form.studyDuration) || 0,
        weakPoints: form.weakPoints.trim() || undefined,
        remark: form.remark.trim() || undefined,
      };
      if (form.supplement) {
        await supplementCheckin({ ...payload, date: form.date });
        notifications.show({ message: "补卡成功", color: "green" });
      } else {
        await submitCheckin(payload);
        notifications.show({ message: "打卡成功", color: "green" });
      }
      setForm(null);
      await load();
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
    } finally {
      setSaving(false);
    }
  };

  const visibleHistory = showAllHistory ? history : history.slice(0, 7);

  return (
    <PageShell
      title="学习打卡"
      description="记录每天的学习时长和进度，标记的薄弱点将用于学习诊断。"
      actions={
        <>
          <Tooltip label="刷新">
            <Button
              variant="default"
              size="sm"
              leftSection={<IconRefresh size={14} stroke={1.8} />}
              loading={loading}
              onClick={() => void load()}
            >
              刷新
            </Button>
          </Tooltip>
          <Button
            variant="default"
            leftSection={<IconCalendarPlus size={15} stroke={1.9} />}
            onClick={openSupplement}
          >
            补卡
          </Button>
        </>
      }
    >
      {loading && (
        <div className="ls-stack" aria-busy="true" aria-label="加载打卡数据">
          <SkeletonCard lines={2} padding={20} linesWidth={["28%", "82%"]} />
          <SkeletonRows rows={6} />
        </div>
      )}

      {error && !loading && (
        <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
          {error}
        </Alert>
      )}

      {!loading && !error && (
        <div className="checkin-layout">
          <section className="checkin-list">
            <div className="ls-card-head ls-card-head-tight" style={{ padding: "16px 16px 10px", marginBottom: 0 }}>
              <div>
                <div className="ls-section-title">今日任务</div>
                <div className="ls-section-sub">
                  {formatListDate(todayDate)} · {today.length > 0 ? `共 ${today.length} 个进行中的计划` : "暂无进行中的计划"}
                </div>
              </div>
              {today.length > 0 && (
                <span className="ls-chip" data-tone={today.every((t) => t.checkedIn) ? "green" : "brand"}>
                  已打卡 {today.filter((t) => t.checkedIn).length} / {today.length}
                </span>
              )}
            </div>

            {today.length === 0 ? (
              <div className="ls-empty" style={{ paddingTop: 18 }}>
                <div>今天没有进行中的学习计划。</div>
                <div>去<Link className="text-link" to="/plans">学习计划</Link>创建或恢复计划。</div>
              </div>
            ) : (
              <div className="ls-stagger">
                {today.map((task) => {
                  const meta = task.status ? STATUS_META[task.status] ?? null : null;
                  return (
                    <div key={task.planId} className="ls-checkin-row">
                      <div className="ls-checkin-main">
                        <div style={{ display: "flex", alignItems: "center", gap: 8 }}>
                          <span className="ls-checkin-name">{task.planName}</span>
                          {task.checkedIn && meta ? (
                            <span className="ls-chip" data-tone={meta.tone}>
                              {meta.label} · {task.studyDuration} 分钟
                            </span>
                          ) : (
                            <span className="ls-chip">未打卡</span>
                          )}
                        </div>
                        <div className="ls-checkin-sub">{task.dailyTasks || "（未填写每日任务）"}</div>
                      </div>
                      <Button
                        size="xs"
                        variant={task.checkedIn ? "default" : "filled"}
                        onClick={() => openSubmit(task)}
                      >
                        {task.checkedIn ? "修改打卡" : "打卡"}
                      </Button>
                    </div>
                  );
                })}
              </div>
            )}
          </section>

          <section className="checkin-list">
            <div className="ls-card-head ls-card-head-tight" style={{ padding: "16px 16px 10px", marginBottom: 0 }}>
              <div>
                <div className="ls-section-title">打卡记录</div>
                <div className="ls-section-sub">
                  {history.length > 0
                    ? `共 ${history.length} 条 · ${showAllHistory ? "显示全部" : `显示最近 ${visibleHistory.length} 条`}`
                    : "还没有打卡记录"}
                </div>
              </div>
              {history.length > 7 && (
                <Button
                  variant="subtle"
                  size="compact-xs"
                  onClick={() => setShowAllHistory((v) => !v)}
                >
                  {showAllHistory ? "收起" : `查看全部 ${history.length} 条`}
                </Button>
              )}
            </div>

            {history.length === 0 ? (
              <div className="ls-empty" style={{ paddingTop: 16 }}>
                <div>还没有打卡记录，完成第一次打卡后会出现在这里。</div>
              </div>
            ) : (
              <div className="ls-stagger" style={{ paddingBottom: 4 }}>
                {visibleHistory.map((item) => {
                  const meta = STATUS_META[item.status] ?? { label: item.status, tone: "green" as const };
                  const noteParts = [
                    item.weakPoints ? `薄弱点：${item.weakPoints}` : "",
                    item.remark ? `备注：${item.remark}` : "",
                  ].filter(Boolean);
                  return (
                    <div key={item.id} className="ls-history-row">
                      <span className="ls-history-date">
                        {formatListDate(item.date)}
                        {item.isSupplement && <span className="supp">补</span>}
                      </span>
                      <div className="ls-history-main">
                        <div className="ls-history-plan">{item.planName}</div>
                        {noteParts.length > 0 && (
                          <div className="ls-history-note">{noteParts.join(" · ")}</div>
                        )}
                      </div>
                      <span className="ls-history-right">
                        <span className="ls-history-min">{item.studyDuration} 分钟</span>
                        <span className="ls-chip" data-tone={meta.tone}>
                          {meta.label}
                        </span>
                      </span>
                    </div>
                  );
                })}
              </div>
            )}
          </section>

          <section className="focus-timer" data-running={timerRunning}>
            <h2>专注计时</h2>
            <div className="clock-face">
              <svg viewBox="0 0 200 200" aria-hidden="true">
                <circle cx="100" cy="100" r="93" stroke="var(--line)" />
                <circle cx="100" cy="100" r="93" stroke="var(--brand)" pathLength="100"
                  strokeDasharray={`${remaining / timerTotal * 100} 100`} strokeLinecap="round" />
                <circle cx="100" cy="100" r="84" stroke="var(--ink-3)" pathLength="120" strokeDasharray=".16 1.84" />
              </svg>
              <div role="timer" aria-label="专注剩余时间">
                {String(Math.floor(remaining / 60)).padStart(2, "0")}:{String(remaining % 60).padStart(2, "0")}
              </div>
            </div>
            <div className="ls-actions">
              <Button onClick={toggleTimer}>
                {timerRunning ? "暂停" : remaining === 0 ? "重新开始" : remaining < timerTotal ? "继续专注" : "开始专注"}
              </Button>
              <Button variant="default" onClick={resetTimer}>重置</Button>
            </div>
            <Link className="text-link" to="/settings?tab=general">默认时长 {defaultFocus} 分钟</Link>
          </section>
        </div>
      )}

      <Modal
        opened={form !== null}
        onClose={() => setForm(null)}
        title={form?.supplement ? "补卡" : `打卡 · ${form?.planName ?? ""}`}
      >
        {form && (
          <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
            {form.supplement && (
              <>
                <Select
                  label="学习计划"
                  data={plans.map((plan) => ({ value: plan.id, label: plan.name }))}
                  value={form.planId}
                  onChange={(value) => {
                    const plan = plans.find((item) => item.id === value);
                    setForm({ ...form, planId: value ?? "", planName: plan?.name ?? "" });
                  }}
                />
                <TextInput
                  label="补卡日期"
                  type="date"
                  max={todayDate}
                  value={form.date}
                  onChange={(event) => setForm({ ...form, date: event.currentTarget.value })}
                />
              </>
            )}

            <div>
              <div style={{ fontSize: 12.5, fontWeight: 500, color: "var(--ink-2)", marginBottom: 5 }}>
                完成状态
              </div>
              <SegmentedControl
                fullWidth
                value={form.status}
                onChange={(value) => setForm({ ...form, status: value as CheckinForm["status"] })}
                data={STATUS_OPTIONS}
              />
            </div>

            <NumberInput
              label="学习时长（分钟）"
              min={0}
              max={1440}
              value={form.studyDuration}
              onChange={(value) =>
                setForm({ ...form, studyDuration: typeof value === "number" ? value : 0 })
              }
            />

            <TextInput
              label="薄弱点"
              description="多个知识点用逗号或顿号分隔，会自动累计到薄弱点统计"
              placeholder="例如：导数, 积分"
              value={form.weakPoints}
              onChange={(event) => setForm({ ...form, weakPoints: event.currentTarget.value })}
            />

            <TextInput
              label="备注（可选）"
              placeholder="今天的学习感受或问题"
              value={form.remark}
              onChange={(event) => setForm({ ...form, remark: event.currentTarget.value })}
            />

            <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 4 }}>
              <Button variant="default" onClick={() => setForm(null)}>
                取消
              </Button>
              <Button loading={saving} onClick={() => void save()}>
                保存打卡
              </Button>
            </div>
          </div>
        )}
      </Modal>
    </PageShell>
  );
}