import { memo, type ReactNode } from "react";
import ReactMarkdown from "react-markdown";
import type { Components } from "react-markdown";
import remarkGfm from "remark-gfm";
import remarkMath from "remark-math";
import rehypeKatex from "rehype-katex";
import type { Citation } from "../../types/citation";
import CitationPill from "./CitationPill";
import citationRemark from "../../lib/citationRemark";

export interface MarkdownBodyProps {
  content: string;
  citations?: Citation[];
  onOpen?: (id: string) => void;
}

type ExtendedComponents = Components & {
  citation?: (props: { n?: number }) => ReactNode;
};

/** markdown 渲染器：GFM + KaTeX 数学公式 + 上标引用。 */
function MarkdownBodyInner({ content, citations, onOpen }: MarkdownBodyProps) {
  const components: ExtendedComponents = {
    // react-markdown 把自定义节点类型映射到 components[type]
    citation: ({ n }: { n?: number }) => {
      if (n === undefined) return null;
      const citation = citations?.find((c) => c.index === n);
      if (citation === undefined) {
        return <span>[{n}]</span>;
      }
      return (
        <CitationPill
          index={n}
          label={citation.chunk_path || citation.source}
          title={citation.source}
          onClick={() => onOpen?.(citation.id)}
        />
      );
    },

    pre: ({ children }) => <pre>{children}</pre>,

    a: ({ ...props }) => <a target="_blank" rel="noreferrer" {...props} />,

    table: ({ children }) => (
      <div style={{ overflowX: "auto" }}>
        <table>{children}</table>
      </div>
    ),
  };

  return (
    <ReactMarkdown
      remarkPlugins={[remarkGfm, remarkMath, citationRemark]}
      rehypePlugins={[[rehypeKatex, { throwOnError: false, strict: false }]]}
      components={components}
    >
      {content}
    </ReactMarkdown>
  );
}

const MarkdownBody = memo(MarkdownBodyInner);
export default MarkdownBody;