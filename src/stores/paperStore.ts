import { create } from "zustand";
import {
  PAPER_KINDS,
  createPaper,
  createSection,
  defaultTargetWords,
  type CreatePaperInput,
  type Paper,
  type PaperSection,
  type PaperStage,
} from "../lib/paper";

/** 论文草稿保存在本机 localStorage 的键名（与后端无关，离线可用）。 */
export const PAPER_STORAGE_KEY = "studia:papers";

interface StoredPapers {
  version: 1;
  papers: Paper[];
}

function normalizeSection(value: unknown): PaperSection | null {
  if (!value || typeof value !== "object") return null;
  const raw = value as Record<string, unknown>;
  if (typeof raw.id !== "string" || typeof raw.title !== "string") return null;
  return {
    id: raw.id,
    title: raw.title,
    content: typeof raw.content === "string" ? raw.content : "",
  };
}

/** 把读到的任意 JSON 收敛成合法的论文草稿：损坏的条目直接丢弃，避免脏数据让页面崩溃。 */
function normalizePaper(value: unknown): Paper | null {
  if (!value || typeof value !== "object") return null;
  const raw = value as Record<string, unknown>;
  if (typeof raw.id !== "string" || typeof raw.title !== "string") return null;
  if (!Array.isArray(raw.sections)) return null;
  const sections = raw.sections
    .map(normalizeSection)
    .filter((section): section is PaperSection => section !== null);
  if (sections.length === 0) sections.push(createSection("正文"));
  const kind = typeof raw.kind === "string" && raw.kind ? raw.kind : PAPER_KINDS[0].label;
  const targetWords =
    typeof raw.targetWords === "number" && Number.isFinite(raw.targetWords) && raw.targetWords > 0
      ? raw.targetWords
      : defaultTargetWords(kind);
  const now = new Date().toISOString();
  const stage: PaperStage = raw.stage === "done" ? "done" : "writing";
  return {
    id: raw.id,
    title: raw.title,
    kind,
    field: typeof raw.field === "string" ? raw.field : "",
    targetWords,
    sections,
    stage,
    createdAt: typeof raw.createdAt === "string" ? raw.createdAt : now,
    updatedAt: typeof raw.updatedAt === "string" ? raw.updatedAt : now,
  };
}

function loadPapers(): Paper[] {
  try {
    if (typeof localStorage === "undefined") return [];
    const text = localStorage.getItem(PAPER_STORAGE_KEY);
    if (!text) return [];
    const parsed: unknown = JSON.parse(text);
    const list = Array.isArray(parsed)
      ? parsed
      : parsed && typeof parsed === "object" && Array.isArray((parsed as { papers?: unknown }).papers)
        ? (parsed as { papers: unknown[] }).papers
        : [];
    return list.map(normalizePaper).filter((paper): paper is Paper => paper !== null);
  } catch {
    return [];
  }
}

function persist(papers: Paper[]): void {
  try {
    if (typeof localStorage === "undefined") return;
    const payload: StoredPapers = { version: 1, papers };
    localStorage.setItem(PAPER_STORAGE_KEY, JSON.stringify(payload));
  } catch {
    // 存储空间不足或被禁用时退回内存态，本次会话内仍可正常编辑。
  }
}

interface PaperState {
  papers: Paper[];
  create: (input: CreatePaperInput) => Paper;
  update: (id: string, patch: Partial<Omit<Paper, "id" | "createdAt">>) => void;
  remove: (id: string) => void;
  reload: () => void;
}

export const usePaperStore = create<PaperState>((set, get) => ({
  papers: loadPapers(),

  create: (input) => {
    const paper = createPaper(input);
    const papers = [paper, ...get().papers];
    set({ papers });
    persist(papers);
    return paper;
  },

  update: (id, patch) => {
    const updatedAt = new Date().toISOString();
    let changed = false;
    const papers = get().papers.map((paper) => {
      if (paper.id !== id) return paper;
      changed = true;
      return { ...paper, ...patch, id: paper.id, createdAt: paper.createdAt, updatedAt };
    });
    if (!changed) return;
    set({ papers });
    persist(papers);
  },

  remove: (id) => {
    const papers = get().papers.filter((paper) => paper.id !== id);
    set({ papers });
    persist(papers);
  },

  reload: () => set({ papers: loadPapers() }),
}));