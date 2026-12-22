/** `event: trace` 的载荷，字段名与后端 `query::trace_data` 一致。 */
export interface TraceEvent {
  vector_hits: number;
  bm25_hits: number;
  rrf_count: number;
  rerank_count: number;
  retrieve_ms: number;
  rerank_ms: number;
}

export interface DoneEvent {
  total_ms: number;
  generate_ms: number;
}

export interface TraceStep {
  label: string;
  count: number;
}
