/**
 * 一条引用来源，对应 SSE `event: citations`；字段名与后端 `query::Citation` 一致。
 */
export interface Citation {
  index: number;
  id: string;
  chunk_path: string;
  source: string;
  rerank_score: number;
  /** 引用片段开头（后端截取，最多 160 字）；旧历史记录可能没有该字段。 */
  snippet?: string;
}
