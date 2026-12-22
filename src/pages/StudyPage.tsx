import { ActionIcon, Alert, Button, Progress, Tooltip } from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconAlertCircle,
  IconAlertTriangle,
  IconArrowRight,
  IconCalendarCheck,
  IconCheck,
  IconCircleCheck,
  IconFlame,
  IconNotebook,
  IconRefresh,
  IconRepeat,
  IconClock,
  IconX,
} from "@tabler/icons-react";
import { useCallback, useEffect, useMemo, useState, type CSSProperties, type ReactNode } from "react";
import { useNavigate } from "react-router-dom";
import MathText from "../components/MathText";
import PageShell from "../components/PageShell";
import { SkeletonCard, SkeletonLine } from "../components/Skeleton";
import {
  dashboard,
  dataOverview,
  overdue,
  todayTasks,
  updateWeakPointStatus,
  weakPoints,
  type DashboardData,
  type OverdueItem,
  type OverviewData,
  type TodayTask,
  type WeakPoint,
} from "../lib/studyApi";
import { useAuthStore } from "../stores/authStore";

interface StudyData {
  summary: DashboardData;
  today: TodayTask[];
  weak: WeakPoint[];
  overdue: OverdueItem[];
  overview: OverviewData;
}

const WEEKDAYS = ["星期日", "星期一", "星期二", "星期三", "星期四", "星期五", "星期六"];

function greetingByHour(hour: number): string {
  if (hour >= 5 && hour < 11) return "早上好";
  if (hour >= 11 && hour < 13) return "中午好";
  if (hour >= 13 && hour < 18) return "下午好";
  if (hour >= 18 && hour < 23) return "晚上好";
  return "夜深了";
}

/** 数字滚动：首次进入页面时从 0 递增到目标值（减少动态偏好下直接显示终值）。 */
function useCountUp(target: number, decimals = 0): string {
  const [display, setDisplay] = useState(0);
  useEffect(() => {
    if (typeof window !== "undefined" && window.matchMedia?.("(prefers-reduced-motion: reduce)").matches) {
      setDisplay(target);
      return;
    }
    let raf = 0;
    const startedAt = performance.now();
    const duration = 720;
    const tick = (now: number) => {
      const progress = Math.min(1, (now - startedAt) / duration);
      const eased = 1 - Math.pow(1 - progress, 3);
      setDisplay(target * eased);
      if (progress < 1) raf = requestAnimationFrame(tick);
    };
    raf = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(raf);
  }, [target]);
  return display.toFixed(decimals);
}

function heatLevel(minutes: number, checkedIn: boolean): number {
  if (!checkedIn) return 0;
  if (minutes <= 30) return 1;
  if (minutes <= 60) return 2;
  if (minutes <= 120) return 3;
  return 4;
}

const STATUS_LABEL: Record<string, string> = {
  completed: "已完成",
  partial: "部分完成",
  incomplete: "未完成",
};

function parseDate(value: string): Date {
  const [y, m, d] = value.split("-").map(Number);
  return new Date(y, (m || 1) - 1, d || 1);
}

function StatCard({
  icon,
  tone,
  label,
  value,
  decimals = 0,
  unit,
}: {
  icon: ReactNode;
  tone: string;
  label: string;
  value: number;
  decimals?: number;
  unit?: string;
}) {
  const shown = useCountUp(value, decimals);
  return (
    <div style={{ display: "flex", alignItems: "center", gap: 12, padding: "4px 16px", flex: 1, minWidth: 0 }}>
      <span className="ls-soft" data-tone={tone} style={{ width: 34, height: 34 }}>
        {icon}
      </span>
      <div style={{ minWidth: 0 }}>
        <div className="ls-stat-value ls-num" style={{ fontSize: 19, marginTop: 0 }}>
          {shown}
          {unit && (
            <span style={{ fontSize: 12, fontWeight: 400, color: "var(--ink-3)", marginLeft: 3 }}>
              {unit}
            </span>
          )}
        </div>
        <div className="ls-stat-label">{label}</div>
      </div>
    </div>
  );
}

/** 学习空间：今日（任务 + 待处理）+ 节奏（柱状图 + 热力图）+ 概览统计。 */
export default function StudyPage() {
  const navigate = useNavigate();
  const user = useAuthStore((state) => state.user);
  const [state, setState] = useState<
    | { status: "loading" }
    | { status: "success"; data: StudyData }
    | { status: "error"; message: string }
  >({ status: "loading" });
  const [weakBusy, setWeakBusy] = useState<string | null>(null);

  const load = useCallback(async () => {
    setState({ status: "loading" });
    try {
      const [summary, today, weak, overdueItems, overviewData] = await Promise.all([
        dashboard(),
        todayTasks(),
        weakPoints(),
        overdue(),
        dataOverview(84),
      ]);
      setState({
        status: "success",
        data: {
          summary,
          today: today.items,
          weak,
          overdue: overdueItems,
          overview: overviewData,
        },
      });
    } catch (error) {
      setState({
        status: "error",
        message: error instanceof Error ? error.message : String(error),
      });
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const handleWeakStatus = async (id: string, status: "resolved" | "ignored") => {
    setWeakBusy(id);
    try {
      await updateWeakPointStatus(id, status);
      setState((prev) => {
        if (prev.status !== "success") return prev;
        return {
          status: "success",
          data: {
            ...prev.data,
            weak: prev.data.weak.map((point) =>
              point.id === id ? { ...point, status } : point,
            ),
          },
        };
      });
      notifications.show({
        message: status === "resolved" ? "已标记为掌握" : "已忽略该薄弱点",
        color: status === "resolved" ? "green" : "gray",
      });
    } catch (error) {
      notifications.show({
        message: error instanceof Error ? error.message : String(error),
        color: "red",
      });
    } finally {
      setWeakBusy(null);
    }
  };

  const data = state.status === "success" ? state.data : null;
  const now = new Date();
  const dateLabel = `${now.getMonth() + 1}月${now.getDate()}日 · ${WEEKDAYS[now.getDay()]}`;
  const displayName = user?.nickname || user?.username || "同学";
  const greeting = `${greetingByHour(now.getHours())}，${displayName}`;

  const todayTotal = data?.today.length ?? 0;
  const todayDone = data?.today.filter((t) => t.checkedIn && t.status === "completed").length ?? 0;
  const openMistakes = data?.overview.totals.openMistakes ?? 0;
  const pendingReviews = data?.overview.totals.pendingReviews ?? 0;
  const remainingToday = Math.max(0, todayTotal - todayDone);

  let subtitle = "开始今天的学习吧";
  if (data) {
    if (todayTotal === 0) subtitle = "今天还没有进行中的学习计划，创建一个小目标开始吧";
    else if (remainingToday === 0) subtitle = "今天的打卡任务全部完成，给自己一点掌声";
    else subtitle = `今天还有 ${remainingToday} 个计划待打卡，一步一步来`;
  }

  const totalMinutes = data?.overview.totals.totalMinutes ?? 0;
  const durationValue = totalMinutes < 60 ? totalMinutes : totalMinutes / 60;
  const durationDecimals = totalMinutes < 60 ? 0 : 1;
  const durationUnit = totalMinutes < 60 ? "分钟" : "小时";
  const daily14 = data ? data.overview.daily.slice(-14) : [];
  const maxMinutes = Math.max(1, ...daily14.map((day) => day.minutes));
  const total14 = daily14.reduce((sum, day) => sum + day.minutes, 0);
  const heat = data ? data.overview.daily.slice(-84) : [];
  const heatMax = Math.max(1, ...heat.map((day) => day.minutes));
  const heatChecked = heat.filter((day) => day.checkedIn).length;
  const todayDate = heat.length ? heat[heat.length - 1].date : "";
  const openWeak = data ? data.weak.filter((point) => point.status === "open") : [];
  const handledWeak = data ? data.weak.filter((point) => point.status !== "open") : [];

  // 热力图：按周一为每列起点对齐，列数 = ceil((offset + 84) / 7)
  const heatLayout = useMemo(() => {
    if (heat.length === 0) return { offset: 0, weeks: 0, months: [] as { col: number; label: string }[] };
    const first = parseDate(heat[0].date);
    const offset = (first.getDay() + 6) % 7;
    const weeks = Math.ceil((offset + heat.length) / 7);
    const months: { col: number; label: string }[] = [];
    for (let col = 0; col < weeks; col++) {
      const index = col * 7 - offset;
      const day = index < 0 ? first : parseDate(heat[Math.min(index, heat.length - 1)].date);
      const label = `${day.getMonth() + 1}月`;
      if (months.length === 0 || months[months.length - 1].label !== label) {
        if (months.length === 0 || col - months[months.length - 1].col >= 2) months.push({ col, label });
      }
    }
    return { offset, weeks, months };
  }, [heat]);

  return (
    <PageShell
      title={greeting}
      description={`${dateLabel} · ${subtitle}`}
      actions={
        <>
          <ActionIcon
            variant="default"
            size={34}
            radius={8}
            aria-label="刷新"
            title="刷新"
            onClick={() => void load()}
          >
            <IconRefresh size={16} stroke={1.8} />
          </ActionIcon>
          <Button
            size="sm"
            leftSection={<IconCalendarCheck size={15} stroke={2} />}
            onClick={() => navigate("/checkin")}
          >
            去打卡
          </Button>
        </>
      }
    >
      {state.status === "loading" && (
        <div className="ls-stack" aria-busy="true" aria-label="加载学习数据">
          <div
            className="ls-card"
            style={{ display: "flex", gap: 28, padding: "18px 16px", flexWrap: "wrap" }}
          >
            {[0, 1, 2].map((i) => (
              <div key={i} style={{ display: "flex", alignItems: "center", gap: 12, flex: 1, minWidth: 160 }}>
                <SkeletonLine w={34} h={34} style={{ borderRadius: 10 }} />
                <div style={{ display: "flex", flexDirection: "column", gap: 7 }}>
                  <SkeletonLine w={64} h={14} />
                  <SkeletonLine w={88} h={9} />
                </div>
              </div>
            ))}
          </div>
          <div className="ls-study-grid">
            <SkeletonCard lines={4} padding={20} linesWidth={["32%", "94%", "90%", "70%"]} />
            <SkeletonCard lines={5} padding={20} linesWidth={["26%", "88%", "80%", "76%", "64%"]} />
          </div>
          <div className="ls-study-grid">
            <SkeletonCard lines={3} padding={20} />
            <SkeletonCard lines={3} padding={20} />
          </div>
        </div>
      )}

      {state.status === "error" && (
        <Alert
          color="red"
          variant="light"
          icon={<IconAlertCircle size={16} />}
          title="加载学习数据失败"
        >
          <div style={{ display: "flex", flexDirection: "column", gap: 8, alignItems: "flex-start" }}>
            <span>{state.message}</span>
            <Button size="compact-xs" variant="light" color="red" onClick={() => void load()}>
              重试
            </Button>
          </div>
        </Alert>
      )}

      {data && (
        <>
          {/* 概览统计条 */}
          <div
            className="ls-card"
            style={{ display: "flex", alignItems: "stretch", padding: "14px 0", flexWrap: "wrap", rowGap: 12 }}
          >
            <StatCard
              icon={<IconFlame size={17} stroke={1.9} />}
              tone="amber"
              label="连续打卡"
              value={data.overview.streak}
              unit="天"
            />
            <div style={{ width: 1, background: "var(--line)" }} />
            <StatCard
              icon={<IconClock size={17} stroke={1.9} />}
              tone="brand"
              label="累计学习"
              value={durationValue}
              decimals={durationDecimals}
              unit={durationUnit}
            />
            <div style={{ width: 1, background: "var(--line)" }} />
            <StatCard
              icon={<IconNotebook size={17} stroke={1.9} />}
              tone="rose"
              label="待攻克薄弱点"
              value={openWeak.length}
              unit="个"
            />
          </div>

          {data.overdue.length > 0 && (
            <div className="ls-banner">
              <IconAlertTriangle size={17} stroke={1.9} />
              <div className="ls-banner-body">
                有 {data.overdue.length} 个学习计划已逾期：
                {data.overdue
                  .slice(0, 2)
                  .map((item) => `「${item.planName}」逾期 ${item.overdueDays} 天`)
                  .join("，")}
                {data.overdue.length > 2 ? " 等" : ""}
              </div>
              <Button variant="subtle" color="orange" size="compact-xs" onClick={() => navigate("/plans")}>
                去处理
              </Button>
            </div>
          )}

          {/* 今日 + 待处理 */}
          <div className="ls-study-grid">
            <section className="ls-card ls-card-pad" style={{ display: "flex", flexDirection: "column" }}>
              <div className="ls-card-head">
                <div>
                  <div className="ls-section-title">今日任务</div>
                  <div className="ls-section-sub">
                    {todayTotal > 0 ? `已完成 ${todayDone} / ${todayTotal}` : "还没有今日计划"}
                  </div>
                </div>
                {todayTotal > 0 && (
                  <span className="ls-chip" data-tone={remainingToday === 0 ? "green" : "brand"}>
                    {remainingToday === 0 ? "已全部完成" : `还剩 ${remainingToday} 个`}
                  </span>
                )}
              </div>

              {data.today.length === 0 ? (
                <div className="ls-empty">
                  <div className="ls-empty-icon">
                    <IconCalendarCheck size={22} stroke={1.7} />
                  </div>
                  <div className="ls-empty-title">今天还没有学习计划</div>
                  <div>定一个小目标，打卡从这里开始</div>
                  <Button
                    className="ls-empty-cta"
                    size="xs"
                    onClick={() => navigate("/plans")}
                  >
                    创建学习计划
                  </Button>
                </div>
              ) : (
                <div className="ls-stack-sm">
                  {data.today.map((task) => {
                    const done = task.checkedIn && task.status === "completed";
                    return (
                      <button
                        key={task.planId}
                        type="button"
                        className="ls-task-row"
                        onClick={() => navigate("/checkin")}
                      >
                        <span className="ls-check" data-done={done} data-static="true">
                          <IconCheck size={13} stroke={3} />
                        </span>
                        <span className="ls-task-main">
                          <span className="ls-task-name" style={{ display: "block" }}>
                            {task.planName}
                          </span>
                          <span className="ls-task-sub" style={{ display: "block" }}>
                            {task.dailyTasks ? (
                              <MathText inline content={task.dailyTasks} />
                            ) : (
                              "（未填写每日任务）"
                            )}
                          </span>
                        </span>
                        <span
                          className="ls-chip"
                          data-tone={
                            task.checkedIn && task.status
                              ? task.status === "completed"
                                ? "green"
                                : task.status === "partial"
                                  ? "orange"
                                  : "red"
                              : undefined
                          }
                        >
                          {task.checkedIn && task.status
                            ? `${STATUS_LABEL[task.status] ?? task.status} · ${task.studyDuration} 分钟`
                            : "未打卡"}
                        </span>
                      </button>
                    );
                  })}
                </div>
              )}

              {todayTotal > 0 && (
                <div
                  style={{
                    marginTop: "auto",
                    paddingTop: 18,
                    display: "flex",
                    alignItems: "center",
                    gap: 12,
                  }}
                >
                  <Progress
                    value={Math.round((todayDone / todayTotal) * 100)}
                    size={6}
                    style={{ flex: 1 }}
                    aria-label="今日完成进度"
                  />
                  <Button
                    variant="subtle"
                    size="compact-xs"
                    rightSection={<IconArrowRight size={13} stroke={1.9} />}
                    onClick={() => navigate("/checkin")}
                  >
                    去打卡
                  </Button>
                </div>
              )}
            </section>

            <section className="ls-card ls-card-pad">
              <div className="ls-card-head">
                <div>
                  <div className="ls-section-title">待处理</div>
                  <div className="ls-section-sub">错题、复习与薄弱点集中在这里</div>
                </div>
              </div>

              <div style={{ margin: "0 -8px" }}>
                <button type="button" className="ls-pending-row" onClick={() => navigate("/mistakes")}>
                  <span className="ls-soft" data-tone="rose">
                    <IconNotebook size={17} stroke={1.9} />
                  </span>
                  <span className="ls-pending-label">
                    <span className="ls-pending-title" style={{ display: "block" }}>
                      错题本
                    </span>
                    <span className="ls-pending-sub" style={{ display: "block" }}>
                      {openMistakes > 0 ? "道待解决错题" : "暂时没有待解决错题"}
                    </span>
                  </span>
                  <span className="ls-pending-value">
                    {openMistakes}
                  </span>
                  <IconArrowRight size={15} stroke={1.8} color="var(--ink-3)" />
                </button>

                <button type="button" className="ls-pending-row" onClick={() => navigate("/review")}>
                  <span className="ls-soft" data-tone="emerald">
                    <IconRepeat size={17} stroke={1.9} />
                  </span>
                  <span className="ls-pending-label">
                    <span className="ls-pending-title" style={{ display: "block" }}>
                      复习计划
                    </span>
                    <span className="ls-pending-sub" style={{ display: "block" }}>
                      {pendingReviews > 0 ? "项待复习任务" : "今天没有待复习任务"}
                    </span>
                  </span>
                  <span className="ls-pending-value">{pendingReviews}</span>
                  <IconArrowRight size={15} stroke={1.8} color="var(--ink-3)" />
                </button>
              </div>

              <hr className="ls-divider" />

              <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBottom: 6 }}>
                <div className="ls-section-title" style={{ fontSize: 13 }}>
                  需要多练的知识点
                </div>
                {openWeak.length > 0 && (
                  <span className="ls-chip" data-tone="orange">
                    {openWeak.length} 个待攻克
                  </span>
                )}
              </div>

              {openWeak.length === 0 ? (
                <div className="ls-empty" style={{ padding: "14px 8px" }}>
                  <div className="ls-empty-title" style={{ display: "inline-flex", alignItems: "center", gap: 6 }}>
                    <IconCircleCheck size={16} stroke={1.9} color="var(--ok)" />
                    {handledWeak.length > 0 ? "薄弱点都处理完啦" : "暂时没有薄弱点"}
                  </div>
                  <div>
                    {handledWeak.length > 0
                      ? `已掌握或忽略 ${handledWeak.length} 个`
                      : "打卡时顺手记下没吃透的地方吧"}
                  </div>
                </div>
              ) : (
                <div>
                  {openWeak.slice(0, 4).map((point) => (
                    <div key={point.id} className="ls-weak-row">
                      <span className="ls-weak-name">{point.name}</span>
                      <span className="ls-weak-bar">
                        <i style={{ width: `${point.level * 20}%` }} />
                      </span>
                      <span className="ls-weak-meta">
                        {point.frequency} 次 · {point.level}/5
                      </span>
                      <Tooltip label="已掌握">
                        <ActionIcon
                          size={24}
                          radius={6}
                          loading={weakBusy === point.id}
                          aria-label={`标记 ${point.name} 已掌握`}
                          style={{ color: "var(--ink-3)" }}
                          onClick={() => void handleWeakStatus(point.id, "resolved")}
                        >
                          <IconCheck size={14} stroke={2} />
                        </ActionIcon>
                      </Tooltip>
                      <Tooltip label="忽略">
                        <ActionIcon
                          size={24}
                          radius={6}
                          disabled={weakBusy === point.id}
                          aria-label={`忽略 ${point.name}`}
                          style={{ color: "var(--ink-3)" }}
                          onClick={() => void handleWeakStatus(point.id, "ignored")}
                        >
                          <IconX size={14} stroke={2} />
                        </ActionIcon>
                      </Tooltip>
                    </div>
                  ))}
                  {openWeak.length > 4 && (
                    <div className="ls-muted" style={{ padding: "6px 8px 0" }}>
                      还有 {openWeak.length - 4} 个薄弱点，处理后会自动出现在这里
                    </div>
                  )}
                </div>
              )}
            </section>
          </div>

          {/* 节奏 + 足迹 */}
          <div className="ls-study-grid">
            <section className="ls-card ls-card-pad" style={{ display: "flex", flexDirection: "column" }}>
              <div className="ls-card-head">
                <div>
                  <div className="ls-section-title">学习节奏</div>
                  <div className="ls-section-sub">
                    近 14 天合计 {total14} 分钟 · 日均 {Math.round(total14 / 14)} 分钟
                  </div>
                </div>
                <span className="ls-chip">分钟 / 天</span>
              </div>
              <div className="ls-bars" style={{ marginTop: "auto" }}>
                {daily14.map((day, index) => (
                  <div
                    key={day.date}
                    className="ls-bar-col"
                    title={`${day.date} · ${day.minutes} 分钟${day.checkedIn ? "" : "（未打卡）"}`}
                  >
                    <div
                      className="ls-bar"
                      data-on={day.minutes > 0}
                      style={
                        {
                          height:
                            day.minutes > 0
                              ? `${Math.max(6, Math.round((day.minutes / maxMinutes) * 100))}%`
                              : "3px",
                          "--i": index,
                        } as CSSProperties
                      }
                    />
                    <span className="ls-bar-label">{Number(day.date.slice(8, 10))}</span>
                  </div>
                ))}
              </div>
            </section>

            <section className="ls-card ls-card-pad" style={{ display: "flex", flexDirection: "column" }}>
              <div className="ls-card-head">
                <div>
                  <div className="ls-section-title">打卡足迹</div>
                  <div className="ls-section-sub">
                    近 12 周打卡 {heatChecked} / {heat.length} 天 · 颜色越深学得越久
                  </div>
                </div>
              </div>

              <div className="ls-heat-wrap">
                <div className="ls-heat-weekdays" aria-hidden>
                  {["一", "", "三", "", "五", "", "日"].map((d, i) => (
                    <span key={i}>{d}</span>
                  ))}
                </div>
                <div className="ls-heat-main">
                  <div className="ls-heat-months" style={{ position: "relative", width: heatLayout.weeks * 17 }}>
                    {heatLayout.months.map((m) => (
                      <span key={`${m.col}-${m.label}`} style={{ position: "absolute", left: m.col * 17 }}>
                        {m.label}
                      </span>
                    ))}
                  </div>
                  <div className="ls-heat-grid" role="img" aria-label="近 12 周打卡热力图">
                    {Array.from({ length: heatLayout.offset }).map((_, i) => (
                      <span key={`pad-${i}`} />
                    ))}
                    {heat.map((day, index) => (
                      <span
                        key={day.date}
                        className="ls-heat-cell"
                        data-level={heatLevel(day.minutes, day.checkedIn)}
                        data-today={day.date === todayDate ? "true" : undefined}
                        title={`${day.date} · ${day.checkedIn ? `${day.minutes} 分钟` : "未打卡"}`}
                        style={{ "--i": index } as CSSProperties}
                      />
                    ))}
                  </div>
                </div>
              </div>

              <div className="ls-heat-legend" style={{ marginTop: "auto", paddingTop: 10 }}>
                <span>少</span>
                <i data-level="0" />
                <i data-level="1" />
                <i data-level="2" />
                <i data-level="3" />
                <i data-level="4" />
                <span>多</span>
                <span style={{ marginLeft: 10 }}>峰值 {heatMax} 分钟</span>
              </div>
            </section>
          </div>
        </>
      )}
    </PageShell>
  );
}