/** 创作论文：草稿的数据模型、提纲模板，以及字数统计 / Markdown 导出等纯函数工具。 */

export type PaperStage = "writing" | "done";

export interface PaperSection {
  id: string;
  title: string;
  content: string;
}

export interface Paper {
  id: string;
  title: string;
  /** 论文类型（课程论文 / 毕业论文 / 开题报告 / 文献综述 / 期刊论文 / 其他）。 */
  kind: string;
  /** 学科或专业，可为空。 */
  field: string;
  /** 目标字数。 */
  targetWords: number;
  sections: PaperSection[];
  stage: PaperStage;
  createdAt: string;
  updatedAt: string;
}

export interface PaperKind {
  label: string;
  /** 新建论文时预置的章节标题，进入写作页后可自由增删改。 */
  outline: string[];
  /** 该类型论文常见的目标字数。 */
  targetWords: number;
}

/** 论文类型与对应的默认提纲：新建时按类型一键生成章节结构。 */
export const PAPER_KINDS: PaperKind[] = [
  {
    label: "课程论文",
    targetWords: 6000,
    outline: ["摘要与关键词", "一、引言", "二、理论基础", "三、分析与讨论", "四、结论", "参考文献"],
  },
  {
    label: "毕业论文",
    targetWords: 12000,
    outline: [
      "摘要与关键词",
      "一、绪论",
      "二、文献综述",
      "三、研究设计",
      "四、结果与分析",
      "五、讨论",
      "六、结论与展望",
      "参考文献",
      "致谢",
    ],
  },
  {
    label: "开题报告",
    targetWords: 5000,
    outline: [
      "一、选题背景与意义",
      "二、国内外研究现状",
      "三、研究内容与方法",
      "四、预期成果与创新点",
      "五、进度安排",
      "参考文献",
    ],
  },
  {
    label: "文献综述",
    targetWords: 6000,
    outline: ["引言", "一、研究脉络", "二、主要观点", "三、研究述评", "四、未来展望", "参考文献"],
  },
  {
    label: "期刊论文",
    targetWords: 8000,
    outline: ["摘要与关键词", "引言", "一、相关工作", "二、研究方法", "三、实验与分析", "四、结论", "参考文献"],
  },
  {
    label: "其他",
    targetWords: 5000,
    outline: ["正文"],
  },
];

let idSeq = 0;

function newId(prefix: string): string {
  if (typeof crypto !== "undefined" && typeof crypto.randomUUID === "function") {
    return `${prefix}-${crypto.randomUUID()}`;
  }
  idSeq += 1;
  return `${prefix}-${Date.now().toString(36)}-${idSeq}`;
}

export function makeSectionId(): string {
  return newId("sec");
}

export function kindMeta(kind: string): PaperKind {
  return PAPER_KINDS.find((item) => item.label === kind) ?? PAPER_KINDS[0];
}

export function defaultTargetWords(kind: string): number {
  return kindMeta(kind).targetWords;
}

export function createSection(title = "新章节"): PaperSection {
  return { id: makeSectionId(), title, content: "" };
}

export interface CreatePaperInput {
  title: string;
  kind: string;
  field?: string;
  targetWords?: number;
}

/** 新建论文草稿：按论文类型生成默认提纲（全部章节为空内容）。 */
export function createPaper(input: CreatePaperInput, now: Date = new Date()): Paper {
  const meta = kindMeta(input.kind);
  const timestamp = now.toISOString();
  return {
    id: newId("paper"),
    title: input.title.trim(),
    kind: meta.label,
    field: (input.field ?? "").trim(),
    targetWords:
      input.targetWords && input.targetWords > 0 ? Math.round(input.targetWords) : meta.targetWords,
    sections: meta.outline.map((title) => createSection(title)),
    stage: "writing",
    createdAt: timestamp,
    updatedAt: timestamp,
  };
}

/**
 * 统计字数：中文按字计，英文与数字按词计，忽略空白、标点与常见 Markdown 标记。
 * 与常见作业「字数」口径一致（不含标点）。
 */
export function countWords(text: string): number {
  if (!text) return 0;
  const plain = text
    .replace(/```[^\n]*\n?/g, " ")
    .replace(/`([^`]*)`/g, "$1")
    .replace(/!\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/\[([^\]]*)\]\([^)]*\)/g, "$1")
    .replace(/^\s{0,3}#{1,6}\s+/gm, "")
    .replace(/^\s{0,3}>\s?/gm, "")
    .replace(/[*_~|]/g, " ");
  const cjk = plain.match(/[\u3400-\u4dbf\u4e00-\u9fff\uf900-\ufaff]/g)?.length ?? 0;
  const words = plain.match(/[A-Za-z0-9]+(?:['’-][A-Za-z0-9]+)*/g)?.length ?? 0;
  return cjk + words;
}

export function sectionWords(section: PaperSection): number {
  return countWords(section.content);
}

export function paperWordCount(paper: Paper): number {
  return paper.sections.reduce((sum, section) => sum + sectionWords(section), 0);
}

/** 完成度 0–100：已写字数 ÷ 目标字数，超出目标按 100 计。 */
export function paperProgress(paper: Paper): number {
  if (paper.targetWords <= 0) return 0;
  return Math.min(100, Math.round((paperWordCount(paper) / paper.targetWords) * 100));
}

/** 把草稿整理成可导出的 Markdown：标题 + 类型说明 + 各章节二级标题与正文。 */
export function paperToMarkdown(paper: Paper): string {
  const blocks: string[] = [`# ${paper.title.trim() || "未命名论文"}`];
  const meta = [paper.kind, paper.field.trim()].filter(Boolean).join(" · ");
  if (meta) blocks.push(`> ${meta}`);
  for (const section of paper.sections) {
    const title = section.title.trim() || "未命名章节";
    blocks.push(`## ${title}`);
    const content = section.content.trim();
    if (content) blocks.push(content);
  }
  return `${blocks.join("\n\n")}\n`;
}

/** 导出文件名：去掉 Windows / macOS 文件名里不允许的字符与首尾空白。 */
export function safeFileName(title: string): string {
  const cleaned = title
    .replace(/[\\/:*?"<>|]/g, " ")
    .replace(/\s+/g, " ")
    .trim();
  return cleaned || "未命名论文";
}