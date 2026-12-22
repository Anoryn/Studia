import type { Citation } from "../../types/citation";

export interface CitationListProps {
  citations: Citation[];
  onOpen?: (id: string) => void;
}

/** 折叠来源列表：扁平列出每条引用（序号 / 文档 / 标题路径），点击打开原文。 */
export default function CitationList({ citations, onOpen }: CitationListProps) {
  return (
    <div className="ls-sources">
      <div style={{ padding: 6, display: "flex", flexDirection: "column", gap: 2 }}>
        {citations.map((citation) => (
          <button
            key={`${citation.id}-${citation.index}`}
            type="button"
            className="ls-source-item"
            onClick={() => onOpen?.(citation.id)}
            title={`${citation.source}${citation.chunk_path ? ` · ${citation.chunk_path}` : ""}`}
          >
            <span className="ls-source-num">{citation.index}</span>
            <span style={{ minWidth: 0, flex: 1 }}>
              <span className="ls-source-text" style={{ display: "block" }}>
                {citation.chunk_path || citation.source}
              </span>
              <span className="ls-source-sub" style={{ display: "block" }}>
                {citation.source}
              </span>
            </span>
          </button>
        ))}
      </div>
    </div>
  );
}