import { describe, expect, it } from "vitest";
import { findHighlightRange, splitHighlight } from "./highlight";

describe("findHighlightRange", () => {
  it("整段引用能在原文中命中时返回精确区间", () => {
    const text = "混合检索由向量召回与 BM25 召回两路组成，再经 RRF 融合。";
    const range = findHighlightRange(text, "向量召回与 BM25 召回");
    expect(range).not.toBeNull();
    expect(text.slice(range![0], range![1])).toBe("向量召回与 BM25 召回");
  });

  it("引用被截断 / 夹带空白时退化到前缀匹配", () => {
    const text = "牛顿—莱布尼茨公式把定积分与原函数联系起来，是微积分基本定理。";
    const citation = "牛顿—莱布尼茨公式把定积分与原函数联系起来，是微积分基本定理。（不同来源的截断内容）";
    const range = findHighlightRange(text, citation);
    expect(range).not.toBeNull();
    expect(text.slice(range![0], range![1])).toContain("牛顿—莱布尼茨公式");
    expect(range![1] - range![0]).toBeGreaterThanOrEqual(30);
  });

  it("找不到或片段过短时不高亮", () => {
    expect(findHighlightRange("完全无关的正文", "另一段文字内容")).toBeNull();
    expect(findHighlightRange("abc 内容", "abc")).toBeNull();
    expect(findHighlightRange("abc 内容", null)).toBeNull();
    expect(findHighlightRange("", "有意义的引用文本")).toBeNull();
  });
});

describe("splitHighlight", () => {
  it("切出高亮前 / 命中 / 高亮后三段且可无损拼回", () => {
    const text = "导数是函数在某点的瞬时变化率。";
    const parts = splitHighlight(text, "瞬时变化率");
    expect(parts.before).toBe("导数是函数在某点的");
    expect(parts.hit).toBe("瞬时变化率");
    expect(parts.after).toBe("。");
    expect(parts.before + parts.hit + parts.after).toBe(text);
  });

  it("未命中时 hit 为空，before 保留全文", () => {
    const parts = splitHighlight("正文内容", "找不到的引用文本");
    expect(parts).toEqual({ before: "正文内容", hit: "", after: "" });
  });
});