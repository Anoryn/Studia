import { Fragment } from "react";
import type { TraceEvent } from "../../types/trace";

export interface RetrievalTraceProps {
  trace: TraceEvent;
}

/** 检索轨迹：四路召回的计数与耗时（显示在「检索详情」里）。 */
export default function RetrievalTrace({ trace }: RetrievalTraceProps) {
  const steps = [
    { label: "向量召回", count: trace.vector_hits },
    { label: "BM25", count: trace.bm25_hits },
    { label: "RRF 融合", count: trace.rrf_count },
    { label: "重排", count: trace.rerank_count },
  ];
  const elapsed = `${((trace.retrieve_ms + trace.rerank_ms) / 1000).toFixed(1)}s`;

  return (
    <div className="ls-trace">
      <span className="trace-label">检索轨迹</span>
      {steps.map((step, index) => (
        <Fragment key={step.label}>
          {index > 0 && <span style={{ color: "var(--line-strong)" }}>/</span>}
          <span>
            {step.label}
            <b>{step.count}</b>
          </span>
        </Fragment>
      ))}
      <span className="trace-ms">{elapsed}</span>
    </div>
  );
}