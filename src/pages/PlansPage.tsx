import {
  ActionIcon,
  Alert,
  Button,
  Menu,
  Modal,
  Progress,
  TextInput,
  Textarea,
  Tooltip,
} from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconAlertCircle,
  IconArrowDown,
  IconArrowUp,
  IconCalendarPlus,
  IconArrowRight,
  IconCheck,
  IconCircleCheck,
  IconDots,
  IconPencil,
  IconPlayerPause,
  IconPlayerPlay,
  IconPlus,
  IconRefresh,
  IconTrash,
  IconWand,
} from "@tabler/icons-react";
import { useCallback, useEffect, useState } from "react";
import { useNavigate } from "react-router-dom";
import MathText from "../components/MathText";
import PageShell from "../components/PageShell";
import { SkeletonList } from "../components/Skeleton";
import { formatDateRange } from "../lib/format";
import {
  completeTask,
  createPlan,
  createTask,
  deletePlan,
  listPlans,
  listTasks,
  sortTasks,
  updatePlan,
  updatePlanStatus,
  updateTask,
  weakPoints,
  type CreatePlanInput,
  type Plan,
  type TaskItem,
  type WeakPoint,
} from "../lib/studyApi";

const STATUS_META: Record<string, { label: string; tone: "brand" | "orange" | "green" }> = {
  in_progress: { label: "进行中", tone: "brand" },
  paused: { label: "已暂停", tone: "orange" },
  completed: { label: "已完成", tone: "green" },
};

function toDateInput(date: Date): string {
  const y = date.getFullYear();
  const m = String(date.getMonth() + 1).padStart(2, "0");
  const d = String(date.getDate()).padStart(2, "0");
  return `${y}-${m}-${d}`;
}

function defaultRange(): { start: string; end: string } {
  const now = new Date();
  const end = new Date(now.getTime() + 29 * 24 * 60 * 60 * 1000);
  return { start: toDateInput(now), end: toDateInput(end) };
}

interface FormState {
  id: string | null;
  name: string;
  startDate: string;
  endDate: string;
  dailyTasks: string;
  knowledgeTags: string;
}

const FILTERS: { value: string; label: string }[] = [
  { value: "all", label: "全部" },
  { value: "in_progress", label: "进行中" },
  { value: "paused", label: "已暂停" },
  { value: "completed", label: "已完成" },
];

interface PlanTemplate {
  key: string;
  label: string;
  name: string;
  days: number;
  dailyTasks: string;
  knowledgeTags: string;
}

/** 新建计划时的一键模板：填好名称、周期、每日任务与知识点范围，仍可自由修改。 */
const PLAN_TEMPLATES: PlanTemplate[] = [
  {
    key: "math",
    label: "考研数学 · 强化冲刺",
    name: "考研数学一 · 强化冲刺",
    days: 45,
    dailyTasks:
      "每日：高数 2 小时（例题 + 推导）+ 线代 1 小时 + 20 道计算题；每周日整理一次错题与薄弱点。",
    knowledgeTags: "极限, 导数, 积分, 中值定理, 级数",
  },
  {
    key: "english",
    label: "英语一 · 真题精读",
    name: "英语一 · 真题精读",
    days: 30,
    dailyTasks: "每日精读 1 篇真题阅读，整理长难句与生词，周末复盘 1 篇作文素材。",
    knowledgeTags: "阅读理解, 长难句, 作文",
  },
  {
    key: "final",
    label: "期末 · 7 天冲刺",
    name: "期末冲刺 · 7 天",
    days: 7,
    dailyTasks: "每天过 1 章核心知识点 + 1 套章节自测，错题当天收录进错题本。",
    knowledgeTags: "核心概念, 章节自测",
  },
];

function rangeFromDays(days: number): { start: string; end: string } {
  const now = new Date();
  const end = new Date(now.getTime() + (days - 1) * 24 * 60 * 60 * 1000);
  return { start: toDateInput(now), end: toDateInput(end) };
}

/** 学习计划：列表 / 新建 / 编辑 / 暂停 / 完成 / 删除。 */
export default function PlansPage() {
  const navigate = useNavigate();
  const [filter, setFilter] = useState("all");
  const [plans, setPlans] = useState<Plan[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [modalOpen, setModalOpen] = useState(false);
  const [saving, setSaving] = useState(false);
  const [weak, setWeak] = useState<WeakPoint[]>([]);
  const [tasksByPlan, setTasksByPlan] = useState<Record<string, TaskItem[]>>({});
  const [taskBusyId, setTaskBusyId] = useState<string | null>(null);
  const [taskModalPlan, setTaskModalPlan] = useState<Plan | null>(null);
  const [taskTitle, setTaskTitle] = useState("");
  const [taskSaving, setTaskSaving] = useState(false);
  const [form, setForm] = useState<FormState>({
    id: null,
    name: "",
    startDate: defaultRange().start,
    endDate: defaultRange().end,
    dailyTasks: "",
    knowledgeTags: "",
  });

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const list = await listPlans(filter);
      setPlans(list);
      // 任务清单：每个计划并行拉取一次，失败时该计划按空清单显示（不阻塞页面）。
      const entries = await Promise.all(
        list.map(async (plan) => {
          const tasks = await listTasks({ planId: plan.id }).catch(() => [] as TaskItem[]);
          return [plan.id, tasks] as const;
        }),
      );
      setTasksByPlan(Object.fromEntries(entries));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, [filter]);

  const toggleTask = useCallback(async (task: TaskItem) => {
    setTaskBusyId(task.id);
    try {
      const next = task.completed
        ? await updateTask(task.id, { completed: false })
        : await completeTask(task.id);
      setTasksByPlan((prev) => ({
        ...prev,
        [next.planId]: (prev[next.planId] ?? []).map((item) => (item.id === next.id ? next : item)),
      }));
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
    } finally {
      setTaskBusyId(null);
    }
  }, []);

  /** 上移 / 下移任务：本地先行重排，再整批保存 sortOrder；失败回滚。 */
  const moveTask = useCallback(
    async (planId: string, index: number, delta: -1 | 1) => {
      const current = tasksByPlan[planId] ?? [];
      const target = index + delta;
      if (target < 0 || target >= current.length) return;
      const next = [...current];
      [next[index], next[target]] = [next[target], next[index]];
      const withOrder = next.map((task, order) => ({ ...task, sortOrder: order + 1 }));
      setTasksByPlan((prev) => ({ ...prev, [planId]: withOrder }));
      setTaskBusyId(withOrder[target].id);
      try {
        await sortTasks(withOrder.map((task) => ({ id: task.id, sortOrder: task.sortOrder })));
      } catch (err) {
        setTasksByPlan((prev) => ({ ...prev, [planId]: current }));
        notifications.show({
          message: err instanceof Error ? err.message : String(err),
          color: "red",
        });
      } finally {
        setTaskBusyId(null);
      }
    },
    [tasksByPlan],
  );

  const addTask = useCallback(async () => {
    if (!taskModalPlan) return;
    const title = taskTitle.trim();
    if (!title) {
      notifications.show({ message: "请填写任务内容", color: "red" });
      return;
    }
    setTaskSaving(true);
    try {
      // 新任务排到末尾：sortOrder 取现有最大值 + 1（与列表展示顺序保持一致）。
      const existing = tasksByPlan[taskModalPlan.id] ?? [];
      const nextOrder = existing.reduce((max, item) => Math.max(max, item.sortOrder), 0) + 1;
      const created = await createTask({ planId: taskModalPlan.id, title, sortOrder: nextOrder });
      setTasksByPlan((prev) => ({
        ...prev,
        [created.planId]: [...(prev[created.planId] ?? []), created],
      }));
      setTaskModalPlan(null);
      setTaskTitle("");
      notifications.show({ message: "任务已添加", color: "green" });
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
    } finally {
      setTaskSaving(false);
    }
  }, [taskModalPlan, taskTitle, tasksByPlan]);

  useEffect(() => {
    void load();
  }, [load]);

  useEffect(() => {
    weakPoints()
      .then(setWeak)
      .catch(() => undefined);
  }, []);

  const openWeak = weak.filter((item) => item.status !== "resolved");

  const applyTemplate = (template: PlanTemplate) => {
    const range = rangeFromDays(template.days);
    setForm((prev) => ({
      ...prev,
      name: template.name,
      startDate: range.start,
      endDate: range.end,
      dailyTasks: template.dailyTasks,
      knowledgeTags: template.knowledgeTags,
    }));
  };

  const fillFromWeak = () => {
    const names = openWeak.slice(0, 5).map((item) => item.name);
    if (names.length === 0) return;
    setForm((prev) => ({
      ...prev,
      dailyTasks: `攻克薄弱点：${names.join("、")}；每个薄弱点完成 3 道对应练习并整理错题。`,
      knowledgeTags: prev.knowledgeTags.trim() === "" ? names.join(", ") : prev.knowledgeTags,
    }));
    notifications.show({ message: `已按 ${names.length} 个薄弱点生成每日任务`, color: "green" });
  };

  const openCreate = () => {
    const range = defaultRange();
    setForm({
      id: null,
      name: "",
      startDate: range.start,
      endDate: range.end,
      dailyTasks: "",
      knowledgeTags: "",
    });
    setModalOpen(true);
  };

  const openEdit = (plan: Plan) => {
    setForm({
      id: plan.id,
      name: plan.name,
      startDate: plan.startDate,
      endDate: plan.endDate,
      dailyTasks: plan.dailyTasks,
      knowledgeTags: plan.knowledgeTags,
    });
    setModalOpen(true);
  };

  const save = async () => {
    if (!form.name.trim()) {
      notifications.show({ message: "请填写计划名称", color: "red" });
      return;
    }
    if (form.startDate > form.endDate) {
      notifications.show({ message: "结束日期不能早于开始日", color: "red" });
      return;
    }
    setSaving(true);
    try {
      const payload: CreatePlanInput = {
        name: form.name.trim(),
        startDate: form.startDate,
        endDate: form.endDate,
        dailyTasks: form.dailyTasks,
        knowledgeTags: form.knowledgeTags,
      };
      if (form.id) {
        await updatePlan(form.id, payload);
        notifications.show({ message: "计划已更新", color: "green" });
      } else {
        await createPlan(payload);
        notifications.show({ message: "计划已创建", color: "green" });
      }
      setModalOpen(false);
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

  const changeStatus = async (plan: Plan, status: Plan["status"]) => {
    try {
      await updatePlanStatus(plan.id, status);
      await load();
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
    }
  };

  const remove = async (plan: Plan) => {
    if (!window.confirm(`确定删除学习计划「${plan.name}」吗？`)) return;
    try {
      await deletePlan(plan.id);
      notifications.show({ message: "已删除", color: "green" });
      await load();
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
    }
  };

  return (
    <PageShell
      title="学习计划"
      description="给目标定个期限，拆成每天能完成的小任务。"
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
          <Button leftSection={<IconCalendarPlus size={15} stroke={2} />} onClick={openCreate}>
            新建计划
          </Button>
        </>
      }
    >
      <div className="ls-pills" role="tablist" aria-label="计划状态筛选">
        {FILTERS.map((item) => (
          <button
            key={item.value}
            type="button"
            role="tab"
            aria-selected={filter === item.value}
            className={`ls-pill${filter === item.value ? " is-active" : ""}`}
            onClick={() => setFilter(item.value)}
          >
            {item.label}
          </button>
        ))}
      </div>

      {loading && <SkeletonList count={3} lines={3} />}

      {error && !loading && (
        <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
          {error}
        </Alert>
      )}

      {!loading && !error && plans.length === 0 && (
        <section className="plan-start">
          {filter === "all" ? (
            <>
              <h2>从一个小目标开始</h2>
              <p>选择模板后可以调整日期、每日任务和知识点。</p>
              {PLAN_TEMPLATES.map((template) => (
                <button key={template.key} type="button" onClick={() => { openCreate(); applyTemplate(template); }}>
                  <span>{template.label}</span><span>{template.days} 天</span>
                  <IconArrowRight size={17} />
                </button>
              ))}
              <Button variant="light" onClick={openCreate}>创建空白计划</Button>
            </>
          ) : (
            <div className="ls-empty">
              <div className="ls-empty-title">没有符合此状态的计划</div>
              <Button variant="subtle" onClick={() => setFilter("all")}>查看全部计划</Button>
            </div>
          )}
        </section>
      )}

      {!loading && plans.length > 0 && (
        <div className="ls-stack ls-stagger">
          {plans.map((plan) => {
            const meta = STATUS_META[plan.status] ?? { label: plan.status, tone: "brand" as const };
            const percent =
              plan.totalDays > 0 ? Math.min(100, (plan.completedDays / plan.totalDays) * 100) : 0;
            return (
              <article key={plan.id} className="ls-card ls-card-hover ls-plan-card">
                <div className="ls-plan-top">
                  <div style={{ minWidth: 0 }}>
                    <div style={{ display: "flex", alignItems: "center", gap: 8, minWidth: 0 }}>
                      <span className="ls-plan-title">{plan.name}</span>
                      <span className="ls-chip" data-tone={meta.tone}>
                        {meta.label}
                      </span>
                    </div>
                    <div className="ls-plan-meta">
                      {formatDateRange(plan.startDate, plan.endDate)} · 共 {plan.totalDays} 天
                    </div>
                  </div>

                  <div className="ls-plan-actions">
                    {plan.status === "in_progress" && (
                      <Button
                        variant="light"
                        size="compact-xs"
                        onClick={() => navigate("/checkin")}
                      >
                        去打卡
                      </Button>
                    )}
                    <Menu position="bottom-end" width={168}>
                      <Menu.Target>
                        <ActionIcon variant="subtle" size={28} radius={8} aria-label={`${plan.name} 更多操作`}>
                          <IconDots size={16} stroke={1.9} />
                        </ActionIcon>
                      </Menu.Target>
                      <Menu.Dropdown>
                        <Menu.Item
                          leftSection={<IconPencil size={14} stroke={1.8} />}
                          onClick={() => openEdit(plan)}
                        >
                          编辑
                        </Menu.Item>
                        {plan.status === "in_progress" && (
                          <Menu.Item
                            leftSection={<IconPlayerPause size={14} stroke={1.8} />}
                            onClick={() => void changeStatus(plan, "paused")}
                          >
                            暂停计划
                          </Menu.Item>
                        )}
                        {plan.status === "paused" && (
                          <Menu.Item
                            leftSection={<IconPlayerPlay size={14} stroke={1.8} />}
                            onClick={() => void changeStatus(plan, "in_progress")}
                          >
                            恢复进行
                          </Menu.Item>
                        )}
                        {plan.status !== "completed" && (
                          <Menu.Item
                            leftSection={<IconCircleCheck size={14} stroke={1.8} />}
                            onClick={() => void changeStatus(plan, "completed")}
                          >
                            标记完成
                          </Menu.Item>
                        )}
                        <Menu.Divider />
                        <Menu.Item
                          color="red"
                          leftSection={<IconTrash size={14} stroke={1.8} />}
                          onClick={() => void remove(plan)}
                        >
                          删除
                        </Menu.Item>
                      </Menu.Dropdown>
                    </Menu>
                  </div>
                </div>

                <div className="ls-progress-row">
                  {plan.status === "completed" && plan.completedDays === 0 ? (
                    <>
                      <span className="ls-muted" style={{ flex: 1 }}>
                        计划周期已结束，暂无打卡记录
                      </span>
                      <span className="ls-progress-text">共 {plan.totalDays} 天</span>
                    </>
                  ) : (
                    <>
                      <Progress
                        value={percent}
                        size={6}
                        color={plan.status === "completed" ? "green" : "brand"}
                        aria-label="完成进度"
                      />
                      <span className="ls-progress-text">
                        {plan.completedDays} / {plan.totalDays} 天 · {percent.toFixed(0)}%
                      </span>
                    </>
                  )}
                </div>

                {plan.dailyTasks.trim() !== "" && (
                  <div className="ls-note-text">
                    <b>每日任务</b>　
                    <MathText inline content={plan.dailyTasks} />
                  </div>
                )}

                <div className="ls-plan-tasks">
                  <div className="ls-plan-tasks-head">
                      <span className="ls-plan-tasks-title">
                        任务清单
                        {(tasksByPlan[plan.id] ?? []).length > 0 && (
                          <span className="ls-muted ls-num">
                            {" "}
                            {(tasksByPlan[plan.id] ?? []).filter((task) => task.completed).length} /{" "}
                            {(tasksByPlan[plan.id] ?? []).length}
                          </span>
                        )}
                      </span>
                      <Button
                        variant="subtle"
                        size="compact-xs"
                        leftSection={<IconPlus size={12} stroke={2.2} />}
                        onClick={() => {
                          setTaskModalPlan(plan);
                          setTaskTitle("");
                        }}
                      >
                        添加任务
                      </Button>
                    </div>
                    {(tasksByPlan[plan.id] ?? []).length === 0 ? (
                      <div className="ls-muted" style={{ fontSize: 12 }}>
                        还没有可勾选的具体任务，点「添加任务」把每日任务拆成小项。
                      </div>
                    ) : (
                      <div className="ls-plan-task-list">
                        {(tasksByPlan[plan.id] ?? []).map((task, index, list) => (
                          <div key={task.id} className="ls-plan-task-row" data-done={task.completed}>
                            <button
                              type="button"
                              className="ls-check"
                              data-done={task.completed}
                              aria-label={task.completed ? "标记为未完成" : "标记为完成"}
                              aria-pressed={task.completed}
                              disabled={taskBusyId === task.id}
                              onClick={() => void toggleTask(task)}
                            >
                              {task.completed && <IconCheck size={13} stroke={2.6} />}
                            </button>
                            <span className="ls-plan-task-text">
                              <MathText inline content={task.title} />
                            </span>
                            <span className="ls-plan-task-move">
                              <Tooltip label="上移">
                                <ActionIcon
                                  variant="subtle"
                                  size={22}
                                  radius={6}
                                  color="gray"
                                  aria-label="上移任务"
                                  disabled={index === 0 || taskBusyId !== null}
                                  onClick={() => void moveTask(plan.id, index, -1)}
                                >
                                  <IconArrowUp size={13} stroke={2} />
                                </ActionIcon>
                              </Tooltip>
                              <Tooltip label="下移">
                                <ActionIcon
                                  variant="subtle"
                                  size={22}
                                  radius={6}
                                  color="gray"
                                  aria-label="下移任务"
                                  disabled={index === list.length - 1 || taskBusyId !== null}
                                  onClick={() => void moveTask(plan.id, index, 1)}
                                >
                                  <IconArrowDown size={13} stroke={2} />
                                </ActionIcon>
                              </Tooltip>
                            </span>
                          </div>
                        ))}
                      </div>
                    )}
                </div>
                {plan.knowledgeTags.trim() !== "" && (
                  <div className="ls-tags">
                    {plan.knowledgeTags
                      .split(/[,\uFF0C\u3001\s]+/)
                      .filter(Boolean)
                      .map((tag) => (
                        <span key={tag} className="ls-chip">
                          {tag}
                        </span>
                      ))}
                  </div>
                )}
              </article>
            );
          })}
        </div>
      )}

      <Modal
        opened={modalOpen}
        onClose={() => setModalOpen(false)}
        title={form.id ? "编辑学习计划" : "新建学习计划"}
        size="lg"
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          {!form.id && (
            <div>
              <div className="ls-field-hint">从模板开始（可再修改）</div>
              <div className="ls-tags">
                {PLAN_TEMPLATES.map((template) => (
                  <button
                    key={template.key}
                    type="button"
                    className="ls-pill"
                    onClick={() => applyTemplate(template)}
                  >
                    {template.label}
                  </button>
                ))}
              </div>
            </div>
          )}
          <TextInput
            label="计划名称"
            placeholder="例如：数学一强化阶段"
            value={form.name}
            onChange={(event) => setForm({ ...form, name: event.currentTarget.value })}
            required
          />
          <div className="ls-form-grid">
            <TextInput
              label="开始日期"
              type="date"
              value={form.startDate}
              onChange={(event) => setForm({ ...form, startDate: event.currentTarget.value })}
            />
            <TextInput
              label="结束日期"
              type="date"
              value={form.endDate}
              onChange={(event) => setForm({ ...form, endDate: event.currentTarget.value })}
            />
          </div>
          <div className="ls-field-label-row">
            <span className="ls-field-label">每日任务</span>
            {openWeak.length > 0 && (
              <Button
                variant="subtle"
                size="compact-xs"
                leftSection={<IconWand size={13} stroke={1.9} />}
                onClick={fillFromWeak}
              >
                用薄弱点生成（{Math.min(openWeak.length, 5)}）
              </Button>
            )}
          </div>
          <Textarea
            aria-label="每日任务"
            placeholder="例如：高数 2 小时 + 英语阅读 2 篇；支持 Markdown / LaTeX，如 $\int_0^1 x^2\,dx$"
            autosize
            minRows={2}
            value={form.dailyTasks}
            onChange={(event) => setForm({ ...form, dailyTasks: event.currentTarget.value })}
          />
          <TextInput
            label="知识点范围"
            placeholder="用逗号分隔，例如：极限, 导数, 积分"
            value={form.knowledgeTags}
            onChange={(event) => setForm({ ...form, knowledgeTags: event.currentTarget.value })}
          />
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 4 }}>
            <Button variant="default" onClick={() => setModalOpen(false)}>
              取消
            </Button>
            <Button loading={saving} onClick={() => void save()}>
              {form.id ? "保存修改" : "创建计划"}
            </Button>
          </div>
        </div>
      </Modal>

      <Modal
        opened={taskModalPlan !== null}
        onClose={() => setTaskModalPlan(null)}
        title={`添加任务${taskModalPlan ? ` · ${taskModalPlan.name}` : ""}`}
        size="md"
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 10 }}>
          <TextInput
            label="任务内容"
            placeholder="例如：高数第 3 章例题 10 道；支持 Markdown / LaTeX"
            value={taskTitle}
            autoFocus
            onChange={(event) => setTaskTitle(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter") void addTask();
            }}
          />
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8 }}>
            <Button variant="default" onClick={() => setTaskModalPlan(null)}>
              取消
            </Button>
            <Button loading={taskSaving} onClick={() => void addTask()}>
              添加
            </Button>
          </div>
        </div>
      </Modal>
    </PageShell>
  );
}