/** citations 按 source 分组，按首次出现顺序（即 rerank_score 降序）排列。 */
import type { Citation } from "../types/citation";

export interface CitationGroup {
  source: string;
  items: Citation[];
}

/** 按 source 分组并保序输出；不去重（chunk_path 是引用价值所在）。 */
export function groupCitationsBySource(citations: Citation[]): CitationGroup[] {
  const groups = new Map<string, CitationGroup>();
  for (const citation of citations) {
    const existing = groups.get(citation.source);
    if (existing !== undefined) {
      existing.items.push(citation);
    } else {
      groups.set(citation.source, { source: citation.source, items: [citation] });
    }
  }
  return [...groups.values()];
}
