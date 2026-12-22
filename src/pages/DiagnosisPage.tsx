import {
  ActionIcon,
  Alert,
  Button,
  Modal,
  Select,
  TextInput,
  Tooltip,
} from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconAlertCircle,
  IconBrain,
  IconRulerMeasure,
  IconSparkles,
  IconTrash,
} from "@tabler/icons-react";
import { useCallback, useEffect, useState } from "react";
import MarkdownBody from "../components/message/MarkdownBody";
import { SkeletonCard } from "../components/Skeleton";
import { formatDateRange, formatTimestamp } from "../lib/format";
import {
  createDiagnosis,
  deleteDiagnosis,
  diagnosisHistory,
  listPlans,
  type DiagnosisItem,
  type Plan,
} from "../lib/studyApi";

/** AI 学习诊断（嵌入 AI 助手页）：结合计划、打卡、薄弱点、任务完成情况生成诊断报告。 */
export default function DiagnosisPage() {
  const [plans, setPlans] = useState<Plan[]>([]);
  const [history, setHistory] = useState<DiagnosisItem[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);

  const [planId, setPlanId] = useState<string | null>(null);
  const [startDate, setStartDate] = useState("");
  const [endDate, setEndDate] = useState("");
  const [focusWeak, setFocusWeak] = useState("");
  const [generating, setGenerating] = useState(false);
  const [genError, setGenError] = useState<string | null>(null);
  const [detail, setDetail] = useState<DiagnosisItem | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      const [planList, historyList] = await Promise.all([listPlans("all"), diagnosisHistory()]);
      setPlans(planList);
      setHistory(historyList);
      setPlanId((current) => current ?? planList.find((p) => p.status === "in_progress")?.id ?? planList[0]?.id ?? null);
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const generate = async () => {
    if (!planId) {
      notifications.show({ message: "请先选择学习计划", color: "orange" });
      return;
    }
    setGenerating(true);
    setGenError(null);
    try {
      const result = await createDiagnosis({
        planId,
        startDate: startDate || undefined,
        endDate: endDate || undefined,
        weakPoints: focusWeak.trim() || undefined,
      });
      setHistory((prev) => [result, ...prev]);
      setDetail(result);
      notifications.show({ message: "诊断报告已生成", color: "green" });
    } catch (err) {
      setGenError(err instanceof Error ? err.message : String(err));
    } finally {
      setGenerating(false);
    }
  };

  const remove = async (item: DiagnosisItem) => {
    if (!window.confirm(`确定删除「${item.title}」吗？`)) return;
    try {
      await deleteDiagnosis(item.id);
      setHistory((prev) => prev.filter((entry) => entry.id !== item.id));
      if (detail?.id === item.id) setDetail(null);
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : String(err),
        color: "red",
      });
    }
  };

  if (loading) {
    return (
      <div className="ls-stack" aria-busy="true" aria-label="加载诊断数据">
        <SkeletonCard lines={4} />
        <SkeletonCard lines={2} />
      </div>
    );
  }

  if (error) {
    return (
      <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
        {error}
      </Alert>
    );
  }

  return (
    <>
      <section className="ls-card ls-card-pad">
        <div className="ls-card-head">
          <div>
            <div className="ls-section-title" style={{ display: "flex", alignItems: "center", gap: 6 }}>
              <IconSparkles size={15} stroke={1.9} color="var(--brand)" />
              生成新的诊断报告
            </div>
            <div className="ls-section-sub">
              把学习计划、打卡记录、薄弱点与任务完成情况交给本地模型，生成阶段学习诊断
            </div>
          </div>
        </div>

        {plans.length === 0 ? (
          <div className="ls-empty" style={{ padding: "22px 8px" }}>
            <div className="ls-empty-title">还没有可以诊断的学习计划</div>
            <div>请先到「学习」创建计划并打卡，再来做诊断</div>
          </div>
        ) : (
          <>
            <div className="ls-form-grid">
              <Select
                label="学习计划"
                data={plans.map((plan) => ({
                  value: plan.id,
                  label: `${plan.name}（${formatDateRange(plan.startDate, plan.endDate)}）`,
                }))}
                value={planId}
                onChange={setPlanId}
                allowDeselect={false}
              />
              <TextInput
                label="重点关注薄弱点（可选）"
                placeholder="逗号分隔，例如：导数, 积分"
                value={focusWeak}
                onChange={(event) => setFocusWeak(event.currentTarget.value)}
              />
              <TextInput
                label="统计开始日期（可选）"
                type="date"
                value={startDate}
                onChange={(event) => setStartDate(event.currentTarget.value)}
              />
              <TextInput
                label="统计结束日期（可选）"
                type="date"
                value={endDate}
                onChange={(event) => setEndDate(event.currentTarget.value)}
              />
            </div>

            {genError && (
              <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />} mt={12}>
                {genError}
              </Alert>
            )}

            <div
              style={{
                display: "flex",
                alignItems: "center",
                justifyContent: "space-between",
                gap: 12,
                marginTop: 14,
                flexWrap: "wrap",
              }}
            >
              <span style={{ fontSize: 12.5, color: "var(--ink-2)" }}>
                生成需要调用本地对话模型，通常 10–60 秒，请耐心等待
              </span>
              <Button
                leftSection={<IconBrain size={15} stroke={1.9} />}
                loading={generating}
                onClick={() => void generate()}
              >
                {generating ? "AI 正在分析学习记录…" : "生成诊断报告"}
              </Button>
            </div>
          </>
        )}
      </section>

      <section>
        <div className="ls-group-label" style={{ margin: "4px 2px 12px" }}>
          历史诊断报告
          <span className="count">{history.length}</span>
        </div>

        {history.length === 0 ? (
          <div className="ls-card">
            <div className="ls-empty">
              <div className="ls-empty-icon">
                <IconRulerMeasure size={22} stroke={1.7} />
              </div>
              <div className="ls-empty-title">还没有诊断报告</div>
              <div>选一个计划生成第一份报告，它会给出完成率、薄弱点与下一步建议</div>
            </div>
          </div>
        ) : (
          <div className="ls-stack ls-stagger">
            {history.map((item) => (
              <article key={item.id} className="ls-card ls-card-hover ls-hover-row" style={{ padding: "16px 18px", display: "flex", gap: 12, alignItems: "flex-start" }}>
                <div style={{ flex: 1, minWidth: 0 }}>
                  <div style={{ display: "flex", alignItems: "center", gap: 8, flexWrap: "wrap" }}>
                    <span style={{ fontSize: 14.5, fontWeight: 600, color: "var(--ink)", letterSpacing: "-0.01em" }}>
                      {item.title}
                    </span>
                    {item.data && (
                      <span className="ls-chip" data-tone="brand">
                        完成率 {Math.round(item.data.completionRate)}%
                      </span>
                    )}
                  </div>
                  <div className="ls-muted" style={{ marginTop: 3 }}>
                    生成于 {formatTimestamp(item.createdAt)} · 打卡 {item.data?.totalCheckins ?? 0} 次 · 薄弱点{" "}
                    {item.data?.weakPoints?.length ?? 0} 个
                  </div>
                  <div
                    style={{
                      fontSize: 13,
                      color: "var(--ink-2)",
                      lineHeight: 1.7,
                      marginTop: 6,
                      whiteSpace: "pre-wrap",
                      display: "-webkit-box",
                      WebkitLineClamp: 2,
                      WebkitBoxOrient: "vertical",
                      overflow: "hidden",
                    }}
                  >
                    {item.content.replace(/[#*`]/g, "").slice(0, 180)}
                  </div>
                </div>
                <div style={{ display: "flex", alignItems: "center", gap: 4, flexShrink: 0 }}>
                  <Button variant="light" size="compact-xs" onClick={() => setDetail(item)}>
                    查看
                  </Button>
                  <span className="ls-hover-actions" style={{ display: "inline-flex" }}>
                    <Tooltip label="删除">
                      <ActionIcon size={28} radius={8} color="red" aria-label="删除诊断报告" onClick={() => void remove(item)}>
                        <IconTrash size={15} stroke={1.8} />
                      </ActionIcon>
                    </Tooltip>
                  </span>
                </div>
              </article>
            ))}
          </div>
        )}
      </section>

      <Modal opened={detail !== null} onClose={() => setDetail(null)} title={detail?.title ?? "诊断报告"} size="xl">
        {detail && (
          <div style={{ display: "flex", flexDirection: "column", gap: 14 }}>
            {detail.data && (
              <div style={{ display: "grid", gridTemplateColumns: "repeat(4, minmax(0, 1fr))", gap: 8 }}>
                <div className="ls-stat">
                  <div className="ls-stat-label">计划天数</div>
                  <div className="ls-stat-value">{detail.data.planDuration}</div>
                </div>
                <div className="ls-stat">
                  <div className="ls-stat-label">打卡次数</div>
                  <div className="ls-stat-value">{detail.data.totalCheckins}</div>
                </div>
                <div className="ls-stat">
                  <div className="ls-stat-label">完成率</div>
                  <div className="ls-stat-value">{Math.round(detail.data.completionRate)}%</div>
                </div>
                <div className="ls-stat">
                  <div className="ls-stat-label">日均时长（分钟）</div>
                  <div className="ls-stat-value">{detail.data.avgStudyDuration}</div>
                </div>
              </div>
            )}
            <div className="ls-body ls-scroll" style={{ maxHeight: "55vh", fontSize: 14 }}>
              <MarkdownBody content={detail.content} />
            </div>
          </div>
        )}
      </Modal>
    </>
  );
}