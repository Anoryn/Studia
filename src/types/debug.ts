/** debug 检索响应。四段 score 量纲不同不可互比；score 为旧后端兼容字段。 */
export interface DebugChunkItem {
  chunk_id: string;
  chunk_path: string;
  preview: string;
  score?: number;
  rrf_score?: number;
  rerank_score?: number;
}

/**
 * 本次检索参数快照。`vector_weight` / `bm25_weight` 恒为 1.0（RRF 纯排名融合，等价等权），只读展示。
 */
export interface RetrievalParams {
  rrf_k: number;
  vector_weight: number;
  bm25_weight: number;
  recall_top_k: number;
  rerank_top_n: number;
}

export interface DebugRetrieveResponse {
  query: string;
  /** 实际生效的集合过滤；全库检索时后端省略该字段。 */
  collection?: string;
  vector: DebugChunkItem[];
  bm25: DebugChunkItem[];
  fused: DebugChunkItem[];
  reranked: DebugChunkItem[];
  params: RetrievalParams;
}
