import {
  ActionIcon,
  Alert,
  Button,
  Modal,
  Select,
  TextInput,
  Textarea,
  Tooltip,
} from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconAlertCircle,
  IconCheck,
  IconCirclePlus,
  IconDownload,
  IconEdit,
  IconNotebook,
  IconRefresh,
  IconSearch,
  IconTrash,
  IconUpload,
} from "@tabler/icons-react";
import { useCallback, useEffect, useMemo, useState } from "react";
import MathText from "../components/MathText";
import PageShell from "../components/PageShell";
import { SkeletonList } from "../components/Skeleton";
import { formatListDate } from "../lib/format";
import {
  createMistake,
  deleteMistake,
  listMistakes,
  listPlans,
  readTextFile,
  updateMistake,
  updateMistakeStatus,
  type MistakeItem,
  type MistakeStatus,
  type Plan,
} from "../lib/studyApi";

const STATUS_META: Record<MistakeStatus, { label: string; tone: "open" | "resolved" | "ignored" }> = {
  open: { label: "待解决", tone: "open" },
  resolved: { label: "已掌握", tone: "resolved" },
  ignored: { label: "已忽略", tone: "ignored" },
};

const STATUS_BY_LABEL: Record<string, MistakeStatus> = {
  "待解决": "open",
  "待处理": "open",
  open: "open",
  "已掌握": "resolved",
  "已完成": "resolved",
  resolved: "resolved",
  "已忽略": "ignored",
  ignored: "ignored",
};

/** 收录日期导出为可无损回读的 YYYY-MM-DD（本地时区）。 */
function toCsvDate(value: string | null | undefined): string {
  if (!value) return "";
  const date = new Date(value);
  if (Number.isNaN(date.getTime())) return "";
  const pad = (part: number) => String(part).padStart(2, "0");
  return `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;
}

const STATUS_DOT: Record<MistakeStatus, string> = {
  open: "var(--warn)",
  resolved: "var(--ok)",
  ignored: "var(--ink-3)",
};

/** 解析 CSV 文本（支持双引号转义、引号内逗号与换行、CRLF、UTF-8 BOM）。 */
function parseCsv(text: string): string[][] {
  const source = text.replace(/^\uFEFF/, "");
  const rows: string[][] = [];
  let row: string[] = [];
  let cell = "";
  let inQuotes = false;
  for (let i = 0; i < source.length; i += 1) {
    const ch = source[i];
    if (inQuotes) {
      if (ch === '"') {
        if (source[i + 1] === '"') {
          cell += '"';
          i += 1;
        } else {
          inQuotes = false;
        }
      } else {
        cell += ch;
      }
      continue;
    }
    if (ch === '"') {
      inQuotes = true;
    } else if (ch === ",") {
      row.push(cell);
      cell = "";
    } else if (ch === "\n" || ch === "\r") {
      if (ch === "\r" && source[i + 1] === "\n") i += 1;
      row.push(cell);
      cell = "";
      if (row.some((value) => value.trim() !== "")) rows.push(row);
      row = [];
    } else {
      cell += ch;
    }
  }
  if (cell !== "" || row.length > 0) {
    row.push(cell);
    if (row.some((value) => value.trim() !== "")) rows.push(row);
  }
  return rows;
}

interface FormState {
  title: string;
  content: string;
  answer: string;
  analysis: string;
  tags: string;
  weakPointName: string;
  planId: string | null;
}

const EMPTY_FORM: FormState = {
  title: "",
  content: "",
  answer: "",
  analysis: "",
  tags: "",
  weakPointName: "",
  planId: null,
};

function splitTags(tags: string | null): string[] {
  if (!tags) return [];
  return tags
    .split(/[,，\s]+/)
    .map((tag) => tag.trim())
    .filter(Boolean);
}

/** 错题本：收录错题、归因薄弱点、标记掌握情况。 */
export default function MistakesPage() {
  const [items, setItems] = useState<MistakeItem[]>([]);
  const [plans, setPlans] = useState<Plan[]>([]);
  const [status, setStatus] = useState<string>("all");
  const [keyword, setKeyword] = useState("");
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [busyId, setBusyId] = useState<string | null>(null);

  const [modalOpen, setModalOpen] = useState(false);
  const [editing, setEditing] = useState<MistakeItem | null>(null);
  const [form, setForm] = useState<FormState>(EMPTY_FORM);
  const [saving, setSaving] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);

  const load = useCallback(async () => {
    setLoading(true);
    setError(null);
    try {
      setItems(await listMistakes({ status: "all" }));
    } catch (err) {
      setError(err instanceof Error ? err.message : String(err));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    void load();
    listPlans().then(setPlans).catch(() => undefined);
  }, [load]);

  const counts = useMemo(
    () => ({
      all: items.length,
      open: items.filter((item) => item.status === "open").length,
      resolved: items.filter((item) => item.status === "resolved").length,
      ignored: items.filter((item) => item.status === "ignored").length,
    }),
    [items],
  );

  const visible = useMemo(() => {
    const kw = keyword.trim().toLowerCase();
    return items.filter((item) => {
      if (status !== "all" && item.status !== status) return false;
      if (!kw) return true;
      return [item.title, item.content, item.tags, item.weakPointName, item.analysis]
        .filter(Boolean)
        .some((text) => String(text).toLowerCase().includes(kw));
    });
  }, [items, status, keyword]);

  const planOptions = useMemo(
    () => [
      { value: "", label: "不关联计划" },
      ...plans.map((plan) => ({ value: plan.id, label: plan.name })),
    ],
    [plans],
  );

  const openCreate = () => {
    setEditing(null);
    setForm(EMPTY_FORM);
    setFormError(null);
    setModalOpen(true);
  };

  const openEdit = (item: MistakeItem) => {
    setEditing(item);
    setForm({
      title: item.title,
      content: item.content,
      answer: item.answer ?? "",
      analysis: item.analysis ?? "",
      tags: item.tags ?? "",
      weakPointName: item.weakPointName ?? "",
      planId: item.planId,
    });
    setFormError(null);
    setModalOpen(true);
  };

  const save = async () => {
    if (!form.title.trim()) {
      setFormError("请填写错题标题");
      return;
    }
    if (!form.content.trim()) {
      setFormError("请填写题目内容");
      return;
    }
    setSaving(true);
    setFormError(null);
    try {
      const payload = {
        title: form.title.trim(),
        content: form.content.trim(),
        // 编辑时显式发送空字符串：后端把空串归一为 None（清空字段），
        // 而省略字段会被当成「保持不变」。
        answer: form.answer.trim(),
        analysis: form.analysis.trim(),
        tags: form.tags.trim(),
        weakPointName: form.weakPointName.trim(),
        planId: form.planId ?? "",
      };
      if (editing) {
        await updateMistake(editing.id, payload);
        notifications.show({ message: "错题已更新", color: "green" });
      } else {
        await createMistake(payload);
        notifications.show({ message: "已收录到错题本", color: "green" });
      }
      setModalOpen(false);
      await load();
    } catch (err) {
      setFormError(err instanceof Error ? err.message : String(err));
    } finally {
      setSaving(false);
    }
  };

  const changeStatus = async (item: MistakeItem, next: MistakeStatus) => {
    setBusyId(item.id);
    try {
      await updateMistakeStatus(item.id, next);
      setItems((prev) => prev.map((row) => (row.id === item.id ? { ...row, status: next } : row)));
      if (next === "resolved") {
        notifications.show({ message: "太棒了，这道题已掌握", color: "green" });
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

  const remove = async (item: MistakeItem) => {
    if (!window.confirm(`确定删除错题「${item.title}」吗？删除后不可恢复。`)) return;
    setBusyId(item.id);
    try {
      await deleteMistake(item.id);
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

  const csvCell = (value: string | null | undefined): string =>
    `"${(value ?? "").replace(/"/g, '""')}"`;

  /** 导出当前筛选结果为 CSV（带 BOM，Excel 直接打开不乱码）。 */
  const exportCsv = () => {
    if (visible.length === 0) return;
    const header = ["标题", "题目内容", "答案", "解析", "状态", "薄弱点", "标签", "收录日期"];
    const rows = visible.map((item) => [
      item.title,
      item.content,
      item.answer ?? "",
      item.analysis ?? "",
      STATUS_META[item.status]?.label ?? item.status,
      item.weakPointName ?? "",
      item.tags ?? "",
      toCsvDate(item.createdAt),
    ]);
    const csv =
      "\uFEFF" +
      [header, ...rows].map((row) => row.map((cell) => csvCell(cell)).join(",")).join("\r\n");
    const blob = new Blob([csv], { type: "text/csv;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `错题本-${formatListDate(new Date().toISOString().slice(0, 10))}.csv`;
    document.body.appendChild(link);
    link.click();
    link.remove();
    URL.revokeObjectURL(url);
    notifications.show({ message: `已导出 ${visible.length} 道错题`, color: "green" });
  };

  /** 从 CSV 导入错题：识别表头（标题 / 题目内容 / 答案 / 解析 / 薄弱点 / 标签），逐条创建。 */
  const importCsv = async () => {
    try {
      const { open } = await import("@tauri-apps/plugin-dialog");
      const picked = await open({
        multiple: false,
        filters: [{ name: "CSV", extensions: ["csv"] }],
      });
      if (!picked || Array.isArray(picked)) return;
      const rows = parseCsv(await readTextFile(picked));
      if (rows.length === 0) {
        notifications.show({ message: "CSV 文件为空", color: "yellow" });
        return;
      }
      const header = rows[0].map((cell) => cell.trim());
      const col = (name: string) => header.indexOf(name);
      const titleIdx = col("标题");
      const contentIdx = col("题目内容") >= 0 ? col("题目内容") : col("内容");
      if (titleIdx < 0 || contentIdx < 0) {
        notifications.show({ message: "CSV 需要包含「标题」和「题目内容」两列（可用导出文件作模板）", color: "red" });
        return;
      }
      const answerIdx = col("答案");
      const analysisIdx = col("解析");
      const tagsIdx = col("标签");
      const weakIdx = col("薄弱点");
      const statusIdx = col("状态");
      const createdIdx = col("收录日期");
      const pick = (row: string[], idx: number) => (idx >= 0 && row[idx] !== undefined ? row[idx].trim() : "");
      // 重复检测：与当前账号全部错题按「标题 + 题目内容」比对，重复项跳过，避免反复导入堆重复。
      let knownItems: MistakeItem[] = items;
      try {
        knownItems = await listMistakes({ status: "all" });
      } catch {
        // 读取全部失败时退回当前列表，仍可过滤已加载的重复项。
      }
      const seen = new Set(
        knownItems.map((item) => `${item.title.trim()}\u0000${item.content.trim()}`),
      );
      let created = 0;
      let skipped = 0;
      let failed = 0;
      for (const row of rows.slice(1)) {
        const rawTitle = pick(row, titleIdx);
        const rawContent = pick(row, contentIdx);
        if (!rawTitle && !rawContent) continue;
        const title = rawTitle || rawContent.slice(0, 24);
        const content = rawContent || rawTitle;
        const dedupeKey = `${title.trim()}\u0000${content.trim()}`;
        if (seen.has(dedupeKey)) {
          skipped += 1;
          continue;
        }
        // 状态列：接受导出时的中文标签或原始英文状态；未识别的值回退为默认（待解决）。
        const statusRaw = pick(row, statusIdx);
        const status = statusRaw
          ? STATUS_BY_LABEL[statusRaw] ?? STATUS_BY_LABEL[statusRaw.toLowerCase()]
          : undefined;
        // 收录日期列：仅接受 YYYY-MM-DD / ISO 字符串，旧版中文日期不猜测年份，回退为当前时间。
        const createdRaw = pick(row, createdIdx);
        const createdAt = /^\d{4}-\d{2}-\d{2}/.test(createdRaw)
          ? createdRaw.slice(0, 10)
          : undefined;
        try {
          await createMistake({
            title,
            content,
            answer: pick(row, answerIdx) || undefined,
            analysis: pick(row, analysisIdx) || undefined,
            tags: pick(row, tagsIdx) || undefined,
            weakPointName: pick(row, weakIdx) || undefined,
            ...(status !== undefined ? { status } : {}),
            ...(createdAt !== undefined ? { createdAt } : {}),
          });
          seen.add(dedupeKey);
          created += 1;
        } catch {
          failed += 1;
        }
      }
      const details = [
        failed > 0 ? `${failed} 道失败` : "",
        skipped > 0 ? `${skipped} 道重复已跳过` : "",
      ].filter(Boolean).join("，");
      notifications.show({
        message: `已导入 ${created} 道错题${details ? `，${details}` : ""}`,
        color: failed > 0 ? "orange" : "green",
      });
      await load();
    } catch (err) {
      notifications.show({
        message: err instanceof Error ? err.message : "导入失败（仅桌面应用支持）",
        color: "red",
      });
    }
  };

  return (
    <PageShell
      title="错题本"
      description="收录错题，重做时可折叠答案和解析。支持 Markdown 与 LaTeX 公式。"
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
            variant="default"
            size="sm"
            leftSection={<IconDownload size={15} stroke={1.9} />}
            disabled={visible.length === 0}
            onClick={exportCsv}
          >
            导出 CSV
          </Button>
          <Tooltip label="从 CSV 导入（字段同导出文件：标题 / 题目内容 / 答案 / 解析…）">
            <Button
              variant="default"
              size="sm"
              leftSection={<IconUpload size={15} stroke={1.9} />}
              onClick={() => void importCsv()}
            >
              导入 CSV
            </Button>
          </Tooltip>
          <Button size="sm" leftSection={<IconCirclePlus size={16} stroke={2} />} onClick={openCreate}>
            录入错题
          </Button>
        </>
      }
    >
      <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}>
        <div className="ls-pills" role="tablist" aria-label="错题状态筛选">
          {(
            [
              ["all", "全部"],
              ["open", "待解决"],
              ["resolved", "已掌握"],
              ["ignored", "已忽略"],
            ] as const
          ).map(([value, label]) => (
            <button
              key={value}
              type="button"
              role="tab"
              aria-selected={status === value}
              className={`ls-pill${status === value ? " is-active" : ""}`}
              onClick={() => setStatus(value)}
            >
              {label}
              <span className="ls-pill-count">{counts[value]}</span>
            </button>
          ))}
        </div>
        <TextInput
          w={260}
          leftSection={<IconSearch size={14} />}
          placeholder="搜索标题、内容、标签…"
          aria-label="搜索错题"
          value={keyword}
          onChange={(event) => setKeyword(event.currentTarget.value)}
        />
      </div>

      {error && (
        <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
          {error}
        </Alert>
      )}

      {loading ? (
        <SkeletonList count={3} lines={3} />
      ) : visible.length === 0 ? (
        <div className="ls-card">
          <div className="ls-empty">
            <div className="ls-empty-icon">
              <IconNotebook size={22} stroke={1.7} />
            </div>
            <div className="ls-empty-title">
              {items.length === 0 ? "错题本还是空的" : "这个分类下还没有错题"}
            </div>
            <div>
              {items.length === 0
                ? "手动录入一道题，也可以从对话回答下方收录。"
                : "换个筛选条件或关键词试试"}
            </div>
            {items.length === 0 && (
              <Button
                className="ls-empty-cta"
                size="xs"
                leftSection={<IconCirclePlus size={14} />}
                onClick={openCreate}
              >
                录入第一道错题
              </Button>
            )}
          </div>
        </div>
      ) : (
        <>
          <div className="ls-stack ls-stagger">
            {visible.map((item) => {
              const meta = STATUS_META[item.status] ?? STATUS_META.open;
              const tags = splitTags(item.tags);
              return (
                <article key={item.id} className="ls-card ls-card-hover ls-mistake-card ls-hover-row" data-tone={meta.tone}>
                  <div className="ls-mistake-main">
                    <div className="ls-mistake-title">
                      <MathText inline content={item.title} />
                    </div>
                    <div className="ls-mistake-content">
                      <MathText content={item.content} />
                    </div>
                    {(item.answer || item.analysis) && (
                      <details className="solution" open>
                        <summary>{item.answer && item.analysis ? "答案与解析" : item.answer ? "参考答案" : "解题思路"}</summary>
                        <div className="ls-mistake-extra">
                        {item.answer && (
                          <div className="ls-mistake-extra-row">
                            <span className="ls-mistake-extra-label" data-kind="answer">
                              答案
                            </span>
                            <MathText content={item.answer} />
                          </div>
                        )}
                        {item.analysis && (
                          <div className="ls-mistake-extra-row">
                            <span className="ls-mistake-extra-label" data-kind="analysis">
                              解析
                            </span>
                            <MathText content={item.analysis} />
                          </div>
                        )}
                      </div>
                      </details>
                    )}
                    <div className="ls-mistake-meta">
                      <span className="ls-status">
                        <span className="ls-status-dot" style={{ background: STATUS_DOT[item.status] }} />
                        {meta.label}
                      </span>
                      {item.weakPointName && (
                        <span className="ls-chip" data-tone="brand">
                          {item.weakPointName}
                        </span>
                      )}
                      {tags.map((tag) => (
                        <span key={tag} className="ls-chip">
                          #{tag}
                        </span>
                      ))}
                      <span className="ls-mistake-date">
                        {formatListDate(item.createdAt)} 收录
                        {item.answer ? " · 附答案" : ""}
                        {item.analysis ? " · 附解析" : ""}
                      </span>
                    </div>
                  </div>

                  <div className="ls-mistake-side">
                    {item.status === "open" ? (
                      <Button
                        variant="light"
                        color="green"
                        size="compact-xs"
                        leftSection={<IconCheck size={13} stroke={2.2} />}
                        loading={busyId === item.id}
                        onClick={() => void changeStatus(item, "resolved")}
                      >
                        已掌握
                      </Button>
                    ) : (
                      <Button
                        variant="subtle"
                        size="compact-xs"
                        loading={busyId === item.id}
                        onClick={() => void changeStatus(item, "open")}
                      >
                        重新打开
                      </Button>
                    )}
                    <span className="ls-hover-actions" style={{ display: "inline-flex" }}>
                      <Tooltip label="编辑">
                        <ActionIcon size={28} radius={8} aria-label="编辑" onClick={() => openEdit(item)}>
                          <IconEdit size={15} stroke={1.8} />
                        </ActionIcon>
                      </Tooltip>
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
          <div className="ls-muted" style={{ textAlign: "center" }}>
            共 {visible.length} 道错题 · 标为「已掌握」后不再计入待办
          </div>
        </>
      )}

      <Modal
        opened={modalOpen}
        onClose={() => setModalOpen(false)}
        title={editing ? "编辑错题" : "录入错题"}
        size="lg"
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          {formError && (
            <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
              {formError}
            </Alert>
          )}
          <TextInput
            label="标题"
            placeholder="如：求极限 lim(x→0) (sin x − x)/x³"
            value={form.title}
            onChange={(event) => setForm({ ...form, title: event.currentTarget.value })}
            required
          />
          <Textarea
            label="题目内容"
            placeholder="抄录或粘贴完整题目"
            minRows={3}
            autosize
            value={form.content}
            onChange={(event) => setForm({ ...form, content: event.currentTarget.value })}
            required
          />
          <Textarea
            label="我的答案 / 正确答案"
            placeholder="记录你当时的作答或标准答案（可选）"
            minRows={2}
            autosize
            value={form.answer}
            onChange={(event) => setForm({ ...form, answer: event.currentTarget.value })}
          />
          <Textarea
            label="错因解析"
            placeholder="错在哪个步骤？正确思路是什么？（可选）"
            minRows={2}
            autosize
            value={form.analysis}
            onChange={(event) => setForm({ ...form, analysis: event.currentTarget.value })}
          />
          <div className="ls-form-grid">
            <TextInput
              label="关联知识点"
              placeholder="如：极限计算"
              value={form.weakPointName}
              onChange={(event) => setForm({ ...form, weakPointName: event.currentTarget.value })}
            />
            <TextInput
              label="标签"
              placeholder="逗号分隔，如：高数, 计算题"
              value={form.tags}
              onChange={(event) => setForm({ ...form, tags: event.currentTarget.value })}
            />
          </div>
          <Select
            label="关联学习计划"
            data={planOptions}
            value={form.planId ?? ""}
            onChange={(value) => setForm({ ...form, planId: value || null })}
            allowDeselect={false}
            comboboxProps={{ withinPortal: true }}
          />
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 4 }}>
            <Button variant="default" onClick={() => setModalOpen(false)}>
              取消
            </Button>
            <Button loading={saving} onClick={() => void save()}>
              {editing ? "保存修改" : "收录错题"}
            </Button>
          </div>
        </div>
      </Modal>
    </PageShell>
  );
}