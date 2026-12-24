import {
  ActionIcon,
  Alert,
  Button,
  Modal,
  NumberInput,
  Progress,
  Select,
  TextInput,
  Tooltip,
} from "@mantine/core";
import { notifications } from "@mantine/notifications";
import {
  IconAlertCircle,
  IconArrowLeft,
  IconChevronLeft,
  IconChevronRight,
  IconCircleCheck,
  IconCirclePlus,
  IconCopy,
  IconDownload,
  IconEye,
  IconFeather,
  IconFileText,
  IconPencil,
  IconPlus,
  IconPlayerStop,
  IconSparkles,
  IconTrash,
} from "@tabler/icons-react";
import { useEffect, useMemo, useRef, useState } from "react";
import { useLocation, useNavigate } from "react-router-dom";
import MarkdownBody from "../components/message/MarkdownBody";
import PageShell from "../components/PageShell";
import { aiChatStream, type AiChatStreamHandle } from "../lib/api";
import { formatTimestamp } from "../lib/format";
import {
  PAPER_KINDS,
  defaultTargetWords,
  kindMeta,
  paperProgress,
  paperToMarkdown,
  paperWordCount,
  safeFileName,
  sectionWords,
  type Paper,
  type PaperSection,
  type PaperStage,
} from "../lib/paper";
import { usePaperStore } from "../stores/paperStore";

type Filter = "all" | "writing" | "done";

const FILTERS: { value: Filter; label: string }[] = [
  { value: "all", label: "全部" },
  { value: "writing", label: "写作中" },
  { value: "done", label: "已完成" },
];

const KIND_LABELS = PAPER_KINDS.map((item) => item.label);

function formatCount(value: number): string {
  return value.toLocaleString("zh-CN");
}

function stageLabel(stage: PaperStage): string {
  return stage === "done" ? "已完成" : "写作中";
}

type PaperAiAction = "polish" | "continue" | "outline";

interface PaperAiPanelProps {
  paperTitle: string;
  field: string;
  section: PaperSection | null;
  onInsert: (content: string) => void;
}

const PAPER_AI_ACTIONS: { value: PaperAiAction; label: string }[] = [
  { value: "polish", label: "润色当前内容" },
  { value: "continue", label: "续写这一节" },
  { value: "outline", label: "拆分小节结构" },
];

function buildPaperAiPrompt(
  action: PaperAiAction,
  paperTitle: string,
  field: string,
  section: PaperSection,
): string {
  const context = [
    `论文题目：${paperTitle.trim() || "未命名论文"}`,
    field.trim() ? `学科：${field.trim()}` : "",
    `当前章节：${section.title.trim() || "未命名章节"}`,
    `当前内容：\n${section.content.trim() || "（空白章节）"}`,
  ]
    .filter(Boolean)
    .join("\n");

  const instruction =
    action === "polish"
      ? "请润色当前章节内容。保留原有观点、事实和引用位置，改善论证衔接、句式和学术表达。只返回润色后的正文，不要解释修改过程。"
      : action === "continue"
        ? "请根据论文题目、章节标题和已有内容续写约 250 至 400 字。延续原有论证方向，不虚构具体数据或参考文献。只返回可以直接接在正文后面的内容。"
        : "请把当前章节拆分成 3 至 5 个逻辑清晰的小节，并为每个小节写一句写作要点。使用 Markdown 二级标题，内容要贴合已有论点。";

  return `${instruction}\n\n${context}`;
}

function PaperAiPanel({ paperTitle, field, section, onInsert }: PaperAiPanelProps) {
  const [answer, setAnswer] = useState("");
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const handleRef = useRef<AiChatStreamHandle | null>(null);

  useEffect(
    () => () => {
      handleRef.current?.abort();
      handleRef.current = null;
    },
    [],
  );

  useEffect(() => {
    handleRef.current?.abort();
    handleRef.current = null;
    setAnswer("");
    setError(null);
    setSending(false);
  }, [section?.id]);

  const run = (action: PaperAiAction) => {
    if (!section || sending) return;
    setAnswer("");
    setError(null);
    setSending(true);
    handleRef.current = aiChatStream(
      buildPaperAiPrompt(action, paperTitle, field, section),
      field.trim() || undefined,
      {
        onToken: (text) => setAnswer((current) => current + text),
        onDone: () => {
          handleRef.current = null;
          setSending(false);
        },
        onError: (message) => {
          handleRef.current = null;
          setSending(false);
          setError(message);
        },
      },
      { persist: false },
    );
  };

  const stop = () => {
    handleRef.current?.abort();
    handleRef.current = null;
    setSending(false);
  };

  const copyAnswer = async () => {
    if (!answer.trim()) return;
    try {
      await navigator.clipboard.writeText(answer);
      notifications.show({ message: "AI 结果已复制", color: "green" });
    } catch {
      notifications.show({ message: "复制失败，请手动选择文本", color: "yellow" });
    }
  };

  return (
    <section className="ls-card paper-side-card paper-ai-card" aria-label="AI 写作辅助">
      <div className="paper-side-head">
        <span className="ls-section-title">
          <IconSparkles size={15} stroke={1.9} />
          AI 写作辅助
        </span>
        <span className="ls-muted">当前章节</span>
      </div>
      <p className="paper-ai-hint">只发送当前章节内容，结果需要你确认后再放入正文。</p>
      <div className="paper-ai-actions">
        {PAPER_AI_ACTIONS.map((item) => (
          <Button
            key={item.value}
            variant="light"
            size="xs"
            fullWidth
            disabled={!section || sending}
            onClick={() => run(item.value)}
          >
            {item.label}
          </Button>
        ))}
      </div>
      {sending && (
        <Button
          variant="default"
          size="xs"
          fullWidth
          leftSection={<IconPlayerStop size={13} stroke={1.9} />}
          onClick={stop}
        >
          停止生成
        </Button>
      )}
      {error && (
        <Alert color="orange" variant="light" icon={<IconAlertCircle size={15} />}>
          {error}
        </Alert>
      )}
      {answer && (
        <div className="paper-ai-result">
          <div className="paper-ai-result-text">{answer}</div>
          <div className="paper-ai-result-actions">
            <Button
              size="compact-xs"
              leftSection={<IconPlus size={13} stroke={2} />}
              disabled={sending}
              onClick={() => onInsert(answer)}
            >
              插入正文末尾
            </Button>
            <ActionIcon size={28} variant="subtle" aria-label="复制 AI 结果" onClick={() => void copyAnswer()}>
              <IconCopy size={14} stroke={1.9} />
            </ActionIcon>
          </div>
        </div>
      )}
    </section>
  );
}

/**
 * 创作论文：论文草稿列表 + 分栏写作台（可编辑标题、章节提纲、逐章正文、摘要式预览与 Markdown 导出）。
 * 草稿保存在本机 localStorage，不依赖后端与登录状态。
 */
export default function PapersPage() {
  const location = useLocation();
  const navigate = useNavigate();
  const papers = usePaperStore((state) => state.papers);
  const createDraft = usePaperStore((state) => state.create);
  const updateDraft = usePaperStore((state) => state.update);
  const removeDraft = usePaperStore((state) => state.remove);

  // 视图：activeId 为空显示列表，否则进入该论文的写作台。
  const [activeId, setActiveId] = useState<string | null>(null);
  const [activeSectionId, setActiveSectionId] = useState<string | null>(null);
  const [preview, setPreview] = useState(false);
  const [filter, setFilter] = useState<Filter>("all");

  // 新建论文表单。
  const [createOpen, setCreateOpen] = useState(false);
  const [formError, setFormError] = useState<string | null>(null);
  const [title, setTitle] = useState("");
  const [kind, setKind] = useState(KIND_LABELS[0]);
  const [field, setField] = useState("");
  const [targetWords, setTargetWords] = useState<number | string>(defaultTargetWords(KIND_LABELS[0]));

  const active = useMemo(() => papers.find((paper) => paper.id === activeId) ?? null, [papers, activeId]);
  const handledSearch = useRef<string | null>(null);

  const currentSection = useMemo(() => {
    if (!active) return null;
    return active.sections.find((section) => section.id === activeSectionId) ?? active.sections[0] ?? null;
  }, [active, activeSectionId]);

  const currentIndex = active && currentSection
    ? active.sections.findIndex((section) => section.id === currentSection.id)
    : -1;

  const counts = useMemo(
    () => ({
      all: papers.length,
      writing: papers.filter((paper) => paper.stage === "writing").length,
      done: papers.filter((paper) => paper.stage === "done").length,
    }),
    [papers],
  );

  const visible = useMemo(
    () =>
      papers
        .filter((paper) => filter === "all" || paper.stage === filter)
        .slice()
        .sort((a, b) => b.updatedAt.localeCompare(a.updatedAt)),
    [papers, filter],
  );

  const openPaper = (paper: Paper) => {
    setActiveId(paper.id);
    setActiveSectionId(paper.sections[0]?.id ?? null);
    setPreview(false);
    setFilter("all");
  };

  const backToList = () => {
    setActiveId(null);
    setActiveSectionId(null);
    setPreview(false);
  };

  const openCreate = () => {
    setTitle("");
    setKind(KIND_LABELS[0]);
    setField("");
    setTargetWords(defaultTargetWords(KIND_LABELS[0]));
    setFormError(null);
    setCreateOpen(true);
  };

  useEffect(() => {
    if (!location.search) {
      handledSearch.current = null;
      return;
    }
    if (handledSearch.current === location.search) return;
    const params = new URLSearchParams(location.search);
    const paperId = params.get("id");
    const startNew = params.get("new") === "1";
    if (paperId === null && !startNew) return;
    handledSearch.current = location.search;
    if (paperId !== null) {
      const paper = papers.find((item) => item.id === paperId);
      if (paper) openPaper(paper);
    }
    if (startNew) openCreate();
    navigate(location.pathname, { replace: true });
  }, [location.pathname, location.search, navigate, papers]);

  const submitCreate = () => {
    const trimmed = title.trim();
    if (!trimmed) {
      setFormError("请填写论文标题");
      return;
    }
    const numericTarget = typeof targetWords === "number" ? targetWords : Number(targetWords);
    const paper = createDraft({
      title: trimmed,
      kind,
      field,
      targetWords:
        Number.isFinite(numericTarget) && numericTarget > 0
          ? numericTarget
          : defaultTargetWords(kind),
    });
    setCreateOpen(false);
    notifications.show({ message: "论文已创建，开始写作吧", color: "green" });
    openPaper(paper);
  };

  const patchActive = (patch: Partial<Omit<Paper, "id" | "createdAt">>) => {
    if (!active) return;
    updateDraft(active.id, patch);
  };

  const patchSection = (sectionId: string, patch: Partial<PaperSection>) => {
    if (!active) return;
    updateDraft(active.id, {
      sections: active.sections.map((section) =>
        section.id === sectionId ? { ...section, ...patch } : section,
      ),
    });
  };

  const goSection = (index: number) => {
    if (!active) return;
    const target = active.sections[index];
    if (!target) return;
    setActiveSectionId(target.id);
  };

  const addSection = () => {
    if (!active) return;
    const section: PaperSection = {
      id: `sec-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`,
      title: `新章节 ${active.sections.length + 1}`,
      content: "",
    };
    updateDraft(active.id, { sections: [...active.sections, section] });
    setActiveSectionId(section.id);
    setPreview(false);
  };

  const removeSection = (section: PaperSection) => {
    if (!active) return;
    if (active.sections.length <= 1) {
      notifications.show({ message: "至少保留一个章节", color: "yellow" });
      return;
    }
    const label = section.title.trim() || "未命名章节";
    if (!window.confirm(`确定删除章节「${label}」吗？章节内容将一并删除。`)) return;
    const remaining = active.sections.filter((item) => item.id !== section.id);
    const index = active.sections.findIndex((item) => item.id === section.id);
    updateDraft(active.id, { sections: remaining });
    const next = remaining[Math.min(index, remaining.length - 1)] ?? remaining[0];
    setActiveSectionId(next?.id ?? null);
    notifications.show({ message: `已删除章节「${label}」`, color: "gray" });
  };

  const toggleStage = () => {
    if (!active) return;
    const next: PaperStage = active.stage === "done" ? "writing" : "done";
    updateDraft(active.id, { stage: next });
    notifications.show({
      message: next === "done" ? "已标记为完成，辛苦了" : "已重新打开这篇论文",
      color: next === "done" ? "green" : "blue",
    });
  };

  const exportActive = () => {
    if (!active) return;
    const blob = new Blob([paperToMarkdown(active)], { type: "text/markdown;charset=utf-8" });
    const url = URL.createObjectURL(blob);
    const link = document.createElement("a");
    link.href = url;
    link.download = `${safeFileName(active.title)}.md`;
    document.body.appendChild(link);
    link.click();
    link.remove();
    URL.revokeObjectURL(url);
    notifications.show({ message: "已导出 Markdown 文件", color: "green" });
  };

  const insertAiAnswer = (content: string) => {
    if (!active || !currentSection || !content.trim()) return;
    const existing = currentSection.content.trimEnd();
    patchSection(currentSection.id, {
      content: existing ? `${existing}\n\n${content.trim()}\n` : `${content.trim()}\n`,
    });
    notifications.show({ message: "AI 结果已插入当前章节", color: "green" });
  };

  const removePaper = (paper: Paper) => {
    const label = paper.title.trim() || "未命名论文";
    if (!window.confirm(`确定删除论文「${label}」吗？全部章节内容将一并删除。`)) return;
    removeDraft(paper.id);
    if (activeId === paper.id) backToList();
    notifications.show({ message: "已删除", color: "gray" });
  };

  // ---------- 写作台 ----------
  if (active) {
    const done = active.stage === "done";
    const totalWords = paperWordCount(active);
    const percent = paperProgress(active);
    const currentWords = currentSection ? sectionWords(currentSection) : 0;
    const metaLine = [active.kind, active.field.trim()].filter(Boolean).join(" · ");

    return (
      <PageShell
        title="创作论文"
        description={`${metaLine} · 已自动保存 ${formatTimestamp(active.updatedAt)}`}
        actions={
          <>
            <Button
              variant="default"
              size="sm"
              leftSection={<IconArrowLeft size={15} stroke={2} />}
              onClick={backToList}
            >
              返回列表
            </Button>
            <Button
              size="sm"
              leftSection={<IconDownload size={15} stroke={2} />}
              onClick={exportActive}
            >
              导出 Markdown
            </Button>
          </>
        }
      >
        <div className="paper-layout">
          <div className="paper-main">
            <section className="ls-card paper-editor" aria-label="论文写作区">
              <div className="paper-editor-top">
                <input
                  className="paper-title-input"
                  value={active.title}
                  placeholder="输入论文标题"
                  aria-label="论文标题"
                  spellCheck={false}
                  onChange={(event) => patchActive({ title: event.target.value })}
                />
                <span className="ls-chip" data-tone={done ? "green" : "brand"}>
                  {stageLabel(active.stage)}
                </span>
              </div>

              <div className="paper-editor-toolbar">
                <div className="paper-chapter-meta">
                  <span className="ls-muted">
                    第 {currentIndex + 1} / {active.sections.length} 章
                  </span>
                  <span className="ls-muted">· 本章 {formatCount(currentWords)} 字</span>
                </div>
                <div className="ls-pills" role="tablist" aria-label="编辑模式">
                  <button
                    type="button"
                    role="tab"
                    aria-selected={!preview}
                    className={`ls-pill${!preview ? " is-active" : ""}`}
                    onClick={() => setPreview(false)}
                  >
                    <IconPencil size={13} stroke={1.9} />
                    写作
                  </button>
                  <button
                    type="button"
                    role="tab"
                    aria-selected={preview}
                    className={`ls-pill${preview ? " is-active" : ""}`}
                    onClick={() => setPreview(true)}
                  >
                    <IconEye size={13} stroke={1.9} />
                    预览
                  </button>
                </div>
              </div>

              {currentSection ? (
                <>
                  <div className="paper-chapter-row">
                    <input
                      className="paper-chapter-input"
                      value={currentSection.title}
                      placeholder="章节标题"
                      aria-label="章节标题"
                      spellCheck={false}
                      onChange={(event) =>
                        patchSection(currentSection.id, { title: event.target.value })
                      }
                    />
                    <Tooltip label="删除本章">
                      <ActionIcon
                        size={30}
                        radius={8}
                        variant="subtle"
                        color="red"
                        aria-label="删除本章"
                        onClick={() => removeSection(currentSection)}
                      >
                        <IconTrash size={15} stroke={1.8} />
                      </ActionIcon>
                    </Tooltip>
                  </div>

                  {preview ? (
                    <div className="paper-preview ls-body" aria-label="章节预览">
                      {currentSection.content.trim() ? (
                        <MarkdownBody content={currentSection.content} />
                      ) : (
                        <div className="ls-empty">
                          <div className="ls-empty-icon">
                            <IconEye size={20} stroke={1.7} />
                          </div>
                          <div className="ls-empty-title">这一章还没有内容</div>
                          <div>切回「写作」开始输入，预览会实时显示 Markdown 排版效果。</div>
                        </div>
                      )}
                    </div>
                  ) : (
                    <textarea
                      className="paper-textarea"
                      value={currentSection.content}
                      placeholder={
                        "在这里写这一章的内容…\n支持 Markdown：## 小标题、- 列表、**加粗**、$公式$。写完后可切到「预览」查看排版。"
                      }
                      aria-label="章节正文"
                      spellCheck={false}
                      onChange={(event) =>
                        patchSection(currentSection.id, { content: event.target.value })
                      }
                    />
                  )}

                  <div className="paper-editor-foot">
                    <span className="ls-muted">内容自动保存在本机，无需手动保存</span>
                    <div className="paper-pager">
                      <Button
                        variant="default"
                        size="xs"
                        leftSection={<IconChevronLeft size={14} stroke={1.9} />}
                        disabled={currentIndex <= 0}
                        onClick={() => goSection(currentIndex - 1)}
                      >
                        上一章
                      </Button>
                      <Button
                        variant="default"
                        size="xs"
                        rightSection={<IconChevronRight size={14} stroke={1.9} />}
                        disabled={currentIndex < 0 || currentIndex >= active.sections.length - 1}
                        onClick={() => goSection(currentIndex + 1)}
                      >
                        下一章
                      </Button>
                    </div>
                  </div>
                </>
              ) : (
                <div className="ls-empty">
                  <div className="ls-empty-icon">
                    <IconPlus size={20} stroke={1.7} />
                  </div>
                  <div className="ls-empty-title">这篇论文还没有章节</div>
                  <div>先在右侧「章节提纲」添加一个章节，再开始写作。</div>
                </div>
              )}
            </section>
          </div>

          <aside className="paper-side" aria-label="论文提纲与进度">
            <section className="ls-card paper-side-card">
              <div className="paper-side-head">
                <span className="ls-section-title">写作进度</span>
                <span className="ls-muted">{percent}%</span>
              </div>
              <Progress value={percent} size="sm" color={done ? "teal" : "brand"} aria-label="写作进度" />
              <div className="paper-side-stats">
                <div>
                  <span className="paper-stat-num">{formatCount(totalWords)}</span>
                  <span className="ls-muted">已写字数</span>
                </div>
                <div>
                  <span className="paper-stat-num">{formatCount(active.targetWords)}</span>
                  <span className="ls-muted">目标字数</span>
                </div>
                <div>
                  <span className="paper-stat-num">{active.sections.length}</span>
                  <span className="ls-muted">章节数</span>
                </div>
              </div>
              <Button
                variant={done ? "default" : "light"}
                size="xs"
                fullWidth
                leftSection={
                  done ? <IconPencil size={14} stroke={1.9} /> : <IconCircleCheck size={14} stroke={1.9} />
                }
                onClick={toggleStage}
              >
                {done ? "重新打开写作" : "标记为已完成"}
              </Button>
            </section>

            <section className="ls-card paper-side-card paper-outline-card">
              <div className="paper-side-head">
                <span className="ls-section-title">章节提纲</span>
                <span className="ls-muted">{active.sections.length} 章</span>
              </div>
              <div className="paper-outline">
                {active.sections.map((section, index) => {
                  const isCurrent = section.id === currentSection?.id;
                  return (
                    <button
                      key={section.id}
                      type="button"
                      className={`paper-outline-item${isCurrent ? " is-active" : ""}`}
                      aria-current={isCurrent ? "true" : undefined}
                      title={section.title.trim() || "未命名章节"}
                      onClick={() => goSection(index)}
                    >
                      <span className="paper-outline-index">{String(index + 1).padStart(2, "0")}</span>
                      <span className="paper-outline-title">{section.title.trim() || "未命名章节"}</span>
                      <span className="paper-outline-words">{formatCount(sectionWords(section))}</span>
                    </button>
                  );
                })}
              </div>
              <Button
                variant="light"
                size="xs"
                fullWidth
                leftSection={<IconPlus size={14} stroke={2} />}
                onClick={addSection}
              >
                添加章节
              </Button>
            </section>

            <PaperAiPanel
              paperTitle={active.title}
              field={active.field}
              section={currentSection}
              onInsert={insertAiAnswer}
            />

            <section className="ls-card paper-side-card">
              <div className="paper-side-head">
                <span className="ls-section-title">论文信息</span>
              </div>
              <div className="paper-info-fields">
                <Select
                  label="论文类型"
                  data={KIND_LABELS}
                  value={active.kind}
                  allowDeselect={false}
                  comboboxProps={{ withinPortal: true }}
                  onChange={(value) => {
                    if (value) patchActive({ kind: value });
                  }}
                />
                <TextInput
                  label="学科 / 专业"
                  placeholder="如：计算机科学与技术"
                  value={active.field}
                  onChange={(event) => patchActive({ field: event.target.value })}
                />
                <NumberInput
                  label="目标字数"
                  min={1000}
                  max={200000}
                  step={500}
                  allowDecimal={false}
                  allowNegative={false}
                  clampBehavior="strict"
                  value={active.targetWords}
                  onChange={(value) => {
                    if (value === "") return;
                    const next = typeof value === "number" ? value : Number(value);
                    if (Number.isFinite(next) && next > 0) patchActive({ targetWords: next });
                  }}
                />
              </div>
            </section>
          </aside>
        </div>
      </PageShell>
    );
  }

  // ---------- 论文列表 ----------
  return (
    <>
      <PageShell
        title="创作论文"
        description="从提纲到定稿，在这里完成你的论文写作。草稿自动保存在本机。"
        actions={
          <Button
            size="sm"
            leftSection={<IconCirclePlus size={16} stroke={2} />}
            onClick={openCreate}
          >
            新建论文
          </Button>
        }
      >
        <div className="ls-pills" role="tablist" aria-label="论文状态筛选">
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
              <span className="ls-pill-count">{counts[item.value]}</span>
            </button>
          ))}
        </div>

        {visible.length === 0 ? (
          <div className="ls-card">
            <div className="ls-empty">
              <div className="ls-empty-icon">
                <IconFeather size={22} stroke={1.7} />
              </div>
              <div className="ls-empty-title">
                {papers.length === 0 ? "还没有论文草稿" : `「${FILTERS.find((item) => item.value === filter)?.label}」下还没有论文`}
              </div>
              <div>
                {papers.length === 0
                  ? "从一篇课程论文、开题报告或毕业论文开始，先列提纲，再逐章写作。"
                  : "切换到其他状态查看，或新建一篇论文。"}
              </div>
              {papers.length === 0 ? (
                <Button
                  className="ls-empty-cta"
                  size="xs"
                  leftSection={<IconCirclePlus size={14} />}
                  onClick={openCreate}
                >
                  新建论文
                </Button>
              ) : filter !== "all" ? (
                <Button className="ls-empty-cta" variant="subtle" size="xs" onClick={() => setFilter("all")}>
                  查看全部论文
                </Button>
              ) : null}
            </div>
          </div>
        ) : (
          <>
            <div className="ls-stack ls-stagger">
              {visible.map((paper) => {
                const done = paper.stage === "done";
                const words = paperWordCount(paper);
                const percent = paperProgress(paper);
                return (
                  <article key={paper.id} className="ls-card ls-card-hover ls-plan-card ls-hover-row">
                    <div className="ls-plan-top">
                      <div className="paper-card-lead">
                        <span className="ls-soft" data-tone="brand" aria-hidden>
                          <IconFileText size={18} stroke={1.7} />
                        </span>
                        <div style={{ minWidth: 0 }}>
                          <div className="paper-card-heading">
                            <span className="ls-plan-title">{paper.title.trim() || "未命名论文"}</span>
                            <span className="ls-chip" data-tone={done ? "green" : "brand"}>
                              {stageLabel(paper.stage)}
                            </span>
                          </div>
                          <div className="ls-plan-meta">
                            {[
                              paper.kind,
                              paper.field.trim() || "未填写学科",
                              `${paper.sections.length} 个章节`,
                              `更新于 ${formatTimestamp(paper.updatedAt)}`,
                            ].join(" · ")}
                          </div>
                        </div>
                      </div>

                      <div className="ls-plan-actions">
                        <Button
                          variant="light"
                          size="xs"
                          leftSection={<IconPencil size={14} stroke={1.9} />}
                          onClick={() => openPaper(paper)}
                        >
                          {done ? "查看" : "继续写作"}
                        </Button>
                        <span className="ls-hover-actions" style={{ display: "inline-flex" }}>
                          <Tooltip label="删除">
                            <ActionIcon
                              size={28}
                              radius={8}
                              color="red"
                              aria-label={`删除论文 ${paper.title.trim() || "未命名论文"}`}
                              onClick={() => removePaper(paper)}
                            >
                              <IconTrash size={15} stroke={1.8} />
                            </ActionIcon>
                          </Tooltip>
                        </span>
                      </div>
                    </div>

                    <div className="ls-progress-row">
                      <Progress
                        value={percent}
                        size="sm"
                        color={done ? "teal" : "brand"}
                        aria-label={`${paper.title.trim() || "未命名论文"} 写作进度`}
                      />
                      <span className="ls-progress-text">
                        {formatCount(words)} / {formatCount(paper.targetWords)} 字 · {percent}%
                      </span>
                    </div>
                  </article>
                );
              })}
            </div>
            <div className="ls-muted" style={{ textAlign: "center" }}>
              共 {papers.length} 篇论文 · 草稿只保存在本机，建议定稿后导出 Markdown 备份
            </div>
          </>
        )}
      </PageShell>

      <Modal opened={createOpen} onClose={() => setCreateOpen(false)} title="新建论文" size="lg">
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          {formError && (
            <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
              {formError}
            </Alert>
          )}
          <TextInput
            label="论文标题"
            placeholder="如：基于大语言模型的中学数学个性化学习研究"
            value={title}
            data-autofocus
            onChange={(event) => setTitle(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === "Enter" && !event.nativeEvent.isComposing) {
                event.preventDefault();
                submitCreate();
              }
            }}
            required
          />
          <div className="ls-form-grid">
            <Select
              label="论文类型"
              data={KIND_LABELS}
              value={kind}
              allowDeselect={false}
              comboboxProps={{ withinPortal: true }}
              onChange={(value) => {
                if (!value) return;
                setKind(value);
                setTargetWords(defaultTargetWords(value));
              }}
            />
            <TextInput
              label="学科 / 专业"
              placeholder="如：计算机科学与技术（可选）"
              value={field}
              onChange={(event) => setField(event.currentTarget.value)}
            />
          </div>
          <NumberInput
            label="目标字数"
            min={1000}
            max={200000}
            step={500}
            allowDecimal={false}
            allowNegative={false}
            clampBehavior="strict"
            value={targetWords}
            onChange={setTargetWords}
          />
          <p className="paper-template-hint">
            将按「{kind}」预置 {kindMeta(kind).outline.length} 个章节：
            {kindMeta(kind).outline.join(" / ")}。创建后可在写作台自由增删和改名。
          </p>
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 4 }}>
            <Button variant="default" onClick={() => setCreateOpen(false)}>
              取消
            </Button>
            <Button onClick={submitCreate}>创建并开始写作</Button>
          </div>
        </div>
      </Modal>
    </>
  );
}
