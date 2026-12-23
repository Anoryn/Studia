import { ActionIcon, Alert, Button, Progress } from "@mantine/core";
import { notifications } from "@mantine/notifications";
import { IconAlertCircle, IconArrowRight, IconBook2, IconCalendarCheck, IconCheck, IconCircleCheck, IconClock, IconMessageCircle, IconRefresh, IconRepeat, IconTargetArrow } from "@tabler/icons-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router-dom";
import MathText from "../components/MathText";
import PageShell from "../components/PageShell";
import { SkeletonCard, SkeletonLine } from "../components/Skeleton";
import { completeTask, dataOverview, listMistakes, listReviews, listTasks, todayTasks, updateWeakPointStatus, weakPoints, type MistakeItem, type OverviewData, type ReviewItem, type TaskItem, type TodayTask, type WeakPoint } from "../lib/studyApi";
import { useAuthStore } from "../stores/authStore";

interface StudyData { today: TodayTask[]; tasks: TaskItem[]; reviews: ReviewItem[]; mistakes: MistakeItem[]; weak: WeakPoint[]; overview: OverviewData }
const WEEKDAYS = ["星期日", "星期一", "星期二", "星期三", "星期四", "星期五", "星期六"];
function todayString() { const now = new Date(); return `${now.getFullYear()}-${String(now.getMonth() + 1).padStart(2, "0")}-${String(now.getDate()).padStart(2, "0")}`; }
function greeting(hour: number) { if (hour >= 5 && hour < 11) return "早上好"; if (hour >= 11 && hour < 13) return "中午好"; if (hour >= 13 && hour < 18) return "下午好"; if (hour >= 18 && hour < 23) return "晚上好"; return "夜深了"; }
function formatMinutes(minutes: number) { if (minutes < 60) return `${minutes} 分钟`; const hours = Math.floor(minutes / 60); const rest = minutes % 60; return rest === 0 ? `${hours} 小时` : `${hours} 小时 ${rest} 分钟`; }
function relativeReviewDate(date: string, today: string) { if (date < today) return "已逾期"; if (date === today) return "今天复习"; return `${date.slice(5, 7)}月${date.slice(8, 10)}日复习`; }

type Recommendation = { eyebrow: string; title: string; reason: string; action: string; route: string; icon: typeof IconRepeat; tone: "brand" | "orange" | "teal" };
function buildRecommendation(data: StudyData, date: string): Recommendation {
  const overdue = data.reviews.filter((item) => item.reviewDate < date);
  const dueReviews = data.reviews.filter((item) => item.reviewDate <= date);
  const openWeak = data.weak.filter((item) => item.status === "open");
  const openTask = data.tasks.find((item) => !item.completed);
  const openPlan = data.today.find((item) => !(item.checkedIn && item.status === "completed"));
  if (overdue.length > 0) return { eyebrow: "优先处理", title: `先复习「${overdue[0].title}」`, reason: `这条复习已经逾期${overdue.length > 1 ? `，还有 ${overdue.length - 1} 条待处理` : ""}。现在完成一次，后续间隔会重新安排。`, action: "开始复习", route: "/review", icon: IconRepeat, tone: "orange" };
  if (dueReviews.length > 0) return { eyebrow: "今天最值得做", title: `复习「${dueReviews[0].title}」`, reason: `今天有 ${dueReviews.length} 条复习内容到期，先完成一条可以保持记忆间隔。`, action: "开始复习", route: "/review", icon: IconRepeat, tone: "brand" };
  if (openTask) return { eyebrow: "接着完成", title: openTask.title, reason: openTask.description || "这是今天安排的具体任务，完成后会自动计入计划进度。", action: "打开任务", route: "/plans", icon: IconTargetArrow, tone: "brand" };
  if (openPlan) return { eyebrow: "今天的主线", title: openPlan.planName, reason: openPlan.dailyTasks || "按计划记录今天的学习进度，结束后写下还没弄懂的内容。", action: "开始打卡", route: "/checkin", icon: IconCalendarCheck, tone: "teal" };
  if (data.mistakes.length > 0 || openWeak.length > 0) return { eyebrow: "巩固薄弱点", title: openWeak[0]?.name || `处理「${data.mistakes[0].title}」`, reason: openWeak.length > 0 ? `这个薄弱点出现了 ${openWeak[0].frequency} 次，花一点时间处理它。` : "把最近的错题重新做一遍，确认自己已经掌握。", action: openWeak.length > 0 ? "查看薄弱点" : "打开错题本", route: openWeak.length > 0 ? "/study#weak-points" : "/mistakes", icon: IconBook2, tone: "orange" };
  return { eyebrow: "今天可以开始了", title: "建立一个小的学习动作", reason: "还没有待处理的内容。先从一份资料、一个问题或一次专注计时开始。", action: "打开知识库", route: "/documents", icon: IconBook2, tone: "brand" };
}
function Stat({ label, value, hint }: { label: string; value: string | number; hint: string }) { return <div className="today-stat"><div className="today-stat-value">{value}</div><div className="today-stat-label">{label}</div><div className="today-stat-hint">{hint}</div></div>; }

export default function StudyPage() {
  const navigate = useNavigate();
  const user = useAuthStore((state) => state.user);
  const date = todayString();
  const [state, setState] = useState<{ status: "loading" } | { status: "success"; data: StudyData } | { status: "error"; message: string }>({ status: "loading" });
  const [taskBusy, setTaskBusy] = useState<string | null>(null);
  const [weakBusy, setWeakBusy] = useState<string | null>(null);
  const load = useCallback(async () => {
    setState({ status: "loading" });
    try {
      const [today, tasks, reviews, mistakes, weak, overview] = await Promise.all([todayTasks(), listTasks({ taskDate: date }), listReviews("pending"), listMistakes({ status: "open" }), weakPoints(), dataOverview(30)]);
      setState({ status: "success", data: { today: today.items, tasks, reviews, mistakes, weak, overview } });
    } catch (error) { setState({ status: "error", message: error instanceof Error ? error.message : String(error) }); }
  }, [date]);
  useEffect(() => { void load(); }, [load]);
  const data = state.status === "success" ? state.data : null;
  const recommendation = data ? buildRecommendation(data, date) : null;
  const completedTasks = data?.tasks.filter((item) => item.completed).length ?? 0;
  const openTodayPlans = data?.today.filter((item) => !(item.checkedIn && item.status === "completed")).length ?? 0;
  const dueReviews = data?.reviews.filter((item) => item.reviewDate <= date).length ?? 0;
  const openWeak = data?.weak.filter((item) => item.status === "open") ?? [];
  const displayName = user?.nickname || user?.username || "同学";
  const weeklyMinutes = useMemo(() => data?.overview.daily.slice(-7).reduce((sum, item) => sum + item.minutes, 0) ?? 0, [data]);
  const RecommendationIcon = recommendation?.icon ?? IconBook2;
  const finishTask = async (task: TaskItem) => { setTaskBusy(task.id); try { await completeTask(task.id); notifications.show({ message: "任务已完成，继续保持", color: "green" }); await load(); } catch (error) { notifications.show({ message: error instanceof Error ? error.message : String(error), color: "red" }); } finally { setTaskBusy(null); } };
  const handleWeakStatus = async (id: string, status: "resolved" | "ignored") => { setWeakBusy(id); try { await updateWeakPointStatus(id, status); notifications.show({ message: status === "resolved" ? "已标记为掌握" : "已忽略该薄弱点", color: "green" }); await load(); } catch (error) { notifications.show({ message: error instanceof Error ? error.message : String(error), color: "red" }); } finally { setWeakBusy(null); } };
  return <PageShell title={`${greeting(new Date().getHours())}，${displayName}`} description={`${new Date().getMonth() + 1}月${new Date().getDate()}日 · ${WEEKDAYS[new Date().getDay()]} · 把今天最重要的一步先做完`} actions={<ActionIcon variant="default" size={34} radius={8} aria-label="刷新今日学习" onClick={() => void load()}><IconRefresh size={16} stroke={1.8} /></ActionIcon>}>
    {state.status === "loading" && <div className="today-workbench-loading" aria-busy="true" aria-label="加载今日学习"><SkeletonCard lines={4} /><SkeletonLine w="75%" /><SkeletonLine w="54%" /></div>}
    {state.status === "error" && <Alert color="red" variant="light" icon={<IconAlertCircle size={17} />} title="今日学习暂时无法加载"><div>{state.message}</div><Button mt="sm" size="xs" variant="light" onClick={() => void load()}>重新加载</Button></Alert>}
    {data && recommendation && <>
      <section className={`today-focus today-focus-${recommendation.tone}`}><div className="today-focus-copy"><div className="today-focus-eyebrow">{recommendation.eyebrow}</div><h2>{recommendation.title}</h2><p>{recommendation.reason}</p><Button onClick={() => navigate(recommendation.route)} rightSection={<IconArrowRight size={15} />}>{recommendation.action}</Button></div><div className="today-focus-icon" aria-hidden><RecommendationIcon size={30} stroke={1.55} /></div></section>
      <section className="today-stats" aria-label="今日进度"><Stat label="今日计划" value={data.today.length} hint={openTodayPlans > 0 ? `还有 ${openTodayPlans} 项待完成` : "已全部完成"} /><Stat label="具体任务" value={`${completedTasks}/${data.tasks.length}`} hint={data.tasks.length > 0 ? "来自今天的任务清单" : "还没有拆分任务"} /><Stat label="待复习" value={dueReviews} hint={dueReviews > 0 ? "到期内容优先处理" : "今天没有到期复习"} /><Stat label="本周学习" value={formatMinutes(weeklyMinutes)} hint={`连续打卡 ${data.overview.streak} 天`} /></section>
      <div className="today-workbench-grid"><section className="today-panel" aria-labelledby="today-plan-title"><div className="today-panel-head"><div><h2 id="today-plan-title">今天的安排</h2><p>完成后会同步到计划和学习记录</p></div><Button variant="subtle" size="compact-xs" onClick={() => navigate("/checkin")} rightSection={<IconArrowRight size={13} />}>去打卡</Button></div>{data.today.length === 0 && data.tasks.length === 0 ? <div className="today-empty"><IconCalendarCheck size={20} /><span>今天还没有安排，先创建一个学习计划。</span><Button size="xs" variant="light" onClick={() => navigate("/plans")}>创建计划</Button></div> : <div className="today-list">{data.today.map((item) => { const done = item.checkedIn && item.status === "completed"; return <button key={item.planId} type="button" className="today-list-row" onClick={() => navigate("/checkin")}><span className="today-list-icon" data-done={done}><IconCheck size={14} stroke={2.7} /></span><span className="today-list-main"><b>{item.planName}</b><small>{item.dailyTasks ? <MathText inline content={item.dailyTasks} /> : "完成今天的学习后记录进度"}</small></span><span className="today-list-state" data-done={done}>{done ? `${item.studyDuration} 分钟` : "去打卡"}</span></button>; })}{data.tasks.map((task) => <div key={task.id} className="today-list-row today-task-row"><button type="button" className="today-list-icon" data-done={task.completed} aria-label={task.completed ? "已完成" : `完成 ${task.title}`} disabled={task.completed || taskBusy === task.id} onClick={() => void finishTask(task)}><IconCheck size={14} stroke={2.7} /></button><span className="today-list-main"><b>{task.title}</b><small>{task.description || "今日具体任务"}</small></span><span className="today-list-state" data-done={task.completed}>{task.completed ? "已完成" : "待完成"}</span></div>)}</div>}</section>
        <section className="today-panel" aria-labelledby="today-review-title"><div className="today-panel-head"><div><h2 id="today-review-title">到期复习</h2><p>按间隔重复安排的内容</p></div><IconRepeat size={18} color="var(--brand)" /></div>{data.reviews.length === 0 ? <div className="today-empty"><IconCircleCheck size={20} /><span>今天没有待复习内容。</span></div> : <div className="today-review-list">{data.reviews.slice(0, 4).map((item) => <button key={item.id} type="button" className="today-review-row" onClick={() => navigate("/review")}><span className="today-review-date" data-overdue={item.reviewDate < date}>{relativeReviewDate(item.reviewDate, date)}</span><span><b>{item.title}</b><small>{item.weakPoints || item.content}</small></span><IconArrowRight size={15} /></button>)}{data.reviews.length > 4 && <Button variant="subtle" size="compact-xs" onClick={() => navigate("/review")}>查看全部 {data.reviews.length} 条</Button>}</div>}</section></div>
      <section className="today-feedback" id="weak-points" aria-labelledby="today-feedback-title"><div className="today-panel-head"><div><h2 id="today-feedback-title">学习反馈</h2><p>把今天遇到的困难留给下一次学习</p></div><Button variant="subtle" size="compact-xs" onClick={() => navigate("/mistakes")} rightSection={<IconArrowRight size={13} />}>打开错题本</Button></div><div className="today-feedback-grid"><div className="today-feedback-block"><div className="today-feedback-label"><IconTargetArrow size={15} />待攻克薄弱点 <span>{openWeak.length}</span></div>{openWeak.length === 0 ? <div className="today-empty compact"><IconCircleCheck size={18} /><span>暂时没有待处理的薄弱点</span></div> : openWeak.slice(0, 3).map((point) => <div className="today-weak-row" key={point.id}><div><b>{point.name}</b><small>{point.frequency} 次出现 · 难度 {point.level}/5</small></div><button type="button" aria-label={`标记 ${point.name} 已掌握`} disabled={weakBusy === point.id} onClick={() => void handleWeakStatus(point.id, "resolved")}><IconCheck size={14} /></button></div>)}</div><div className="today-feedback-block today-feedback-note"><div className="today-feedback-label"><IconClock size={15} />学习节奏</div><strong>{formatMinutes(data.overview.totals.totalMinutes)}</strong><p>累计学习 · 最近 30 天</p><Progress value={Math.min(100, (weeklyMinutes / 420) * 100)} size={6} /><small>本周 {formatMinutes(weeklyMinutes)}，按自己的节奏持续即可。</small></div></div></section>
      <div className="today-quick-links"><button type="button" onClick={() => navigate("/")}><IconMessageCircle size={16} />向资料提问</button><button type="button" onClick={() => navigate("/mistakes")}><IconBook2 size={16} />整理错题</button><button type="button" onClick={() => navigate("/checkin")}><IconClock size={16} />开始专注</button></div>
    </>}
  </PageShell>;
}
