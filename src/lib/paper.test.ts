import { describe, expect, it } from "vitest";
import {
  PAPER_KINDS,
  countWords,
  createPaper,
  defaultTargetWords,
  paperProgress,
  paperToMarkdown,
  paperWordCount,
  safeFileName,
} from "./paper";

describe("countWords", () => {
  it("中文按字计，英文与数字按词计", () => {
    expect(countWords("")).toBe(0);
    expect(countWords("引言")).toBe(2);
    expect(countWords("Hello world")).toBe(2);
    expect(countWords("Studia 是一个本地优先的 AI 学习应用")).toBe(14);
  });

  it("忽略空白、标点与常见 Markdown 标记", () => {
    expect(countWords("你好，世界！")).toBe(4);
    expect(countWords("## 第一章 绪论\n\n- 第一条\n- 第二条")).toBe(11);
    expect(countWords("这是 **加粗** 与 `code` 以及 [链接](https://example.com)")).toBe(10);
  });
});

describe("createPaper", () => {
  it("按论文类型生成默认提纲与目标字数", () => {
    const paper = createPaper({ title: "  基于大模型的个性化学习研究  ", kind: "开题报告", field: "教育技术学" });
    expect(paper.title).toBe("基于大模型的个性化学习研究");
    expect(paper.kind).toBe("开题报告");
    expect(paper.field).toBe("教育技术学");
    expect(paper.targetWords).toBe(defaultTargetWords("开题报告"));
    expect(paper.sections.map((section) => section.title)).toEqual(
      PAPER_KINDS.find((item) => item.label === "开题报告")?.outline,
    );
    expect(paper.sections.every((section) => section.content === "")).toBe(true);
    expect(paper.stage).toBe("writing");
  });

  it("未知类型回落到第一个模板，空标题保留为空串", () => {
    const paper = createPaper({ title: "   ", kind: "不存在的类型" });
    expect(paper.title).toBe("");
    expect(paper.kind).toBe(PAPER_KINDS[0].label);
    expect(paper.sections.length).toBe(PAPER_KINDS[0].outline.length);
  });
});

describe("字数汇总与进度", () => {
  it("汇总各章节字数并计算 0–100 的完成度", () => {
    const paper = createPaper({ title: "测试", kind: "课程论文", targetWords: 100 });
    paper.sections[0] = { ...paper.sections[0], content: "摘要内容" };
    paper.sections[1] = { ...paper.sections[1], content: "引言" };
    expect(paperWordCount(paper)).toBe(6);
    expect(paperProgress(paper)).toBe(6);
    paper.targetWords = 4;
    expect(paperProgress(paper)).toBe(100);
    paper.targetWords = 0;
    expect(paperProgress(paper)).toBe(0);
  });
});

describe("paperToMarkdown 与 safeFileName", () => {
  it("导出标题、类型说明与有内容的章节", () => {
    const paper = createPaper({ title: "论文题目", kind: "文献综述", field: "计算机科学" });
    paper.sections[0] = { ...paper.sections[0], content: "这是引言。" };
    paper.sections = paper.sections.slice(0, 2);
    const md = paperToMarkdown(paper);
    expect(md).toContain("# 论文题目");
    expect(md).toContain("> 文献综述 · 计算机科学");
    expect(md).toContain("## 引言\n\n这是引言。");
    expect(md.endsWith("\n")).toBe(true);
  });

  it("清理文件名中的非法字符", () => {
    expect(safeFileName('a/b:c*d?e"f<g>h|i')).toBe("a b c d e f g h i");
    expect(safeFileName("   ")).toBe("未命名论文");
  });
});