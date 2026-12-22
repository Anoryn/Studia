/**
 * 在原文里定位引用片段需要高亮的位置。
 *
 * 引用文本可能来自检索时被截断 / 清洗过的片段，因此按「整段 → 前 60 字 → 前 30 字」逐级放宽，
 * 找到第一段能在原文中精确命中的连续子串；都找不到（或片段过短）时返回 null，不强行高亮。
 */
export function findHighlightRange(
  text: string,
  citation: string | null | undefined,
): [number, number] | null {
  if (!citation) return null;
  const trimmed = citation.trim();
  if (trimmed.length < 4 || text.length === 0) return null;

  const candidates: string[] = [];
  for (const length of [trimmed.length, 60, 30]) {
    const candidate = trimmed.slice(0, length).trim();
    if (candidate.length >= 4 && !candidates.includes(candidate)) {
      candidates.push(candidate);
    }
  }

  for (const candidate of candidates) {
    const index = text.indexOf(candidate);
    if (index >= 0) return [index, index + candidate.length];
  }
  return null;
}

export interface HighlightParts {
  before: string;
  hit: string;
  after: string;
}

/** 把原文切成「高亮前 / 高亮片段 / 高亮后」三段；未命中时 hit 为空串。 */
export function splitHighlight(text: string, citation: string | null | undefined): HighlightParts {
  const range = findHighlightRange(text, citation);
  if (range === null) return { before: text, hit: "", after: "" };
  return {
    before: text.slice(0, range[0]),
    hit: text.slice(range[0], range[1]),
    after: text.slice(range[1]),
  };
}