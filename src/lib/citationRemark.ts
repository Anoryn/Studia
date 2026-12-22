/** remark 插件：把正文 `[n]` 替换成自定义 citation 节点，由 react-markdown components 渲染。 */

import type { Root, Text } from "mdast";
import type { Plugin } from "unified";
import { visit } from "unist-util-visit";

const CITATION_RE = /\[(\d+)\]/g;

const citationRemark: Plugin<[], Root> = () => {
  return (tree: Root) => {
    visit(tree, "text", (node: Text, index: number | undefined, parent) => {
      if (index === undefined || parent === undefined) return;

      const value = node.value;
      if (!CITATION_RE.test(value)) return;

      // 全局 regex 带 lastIndex，test() 之后必须重置，否则 exec 会从上次位置续跑。
      CITATION_RE.lastIndex = 0;

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      const replacements: any[] = [];
      let lastIndex = 0;
      let match: RegExpExecArray | null;

      while ((match = CITATION_RE.exec(value)) !== null) {
        if (match.index > lastIndex) {
          replacements.push({
            type: "text" as const,
            value: value.slice(lastIndex, match.index),
          });
        }
        const n = Number.parseInt(match[1], 10);
        replacements.push({
          type: "citation" as const,
          data: {
            hName: "citation",
            hProperties: { n },
          },
          children: [],
        });
        lastIndex = CITATION_RE.lastIndex;
      }

      if (lastIndex < value.length) {
        replacements.push({
          type: "text" as const,
          value: value.slice(lastIndex),
        });
      }

      // eslint-disable-next-line @typescript-eslint/no-explicit-any
      (parent.children as any[]).splice(index, 1, ...replacements);
    });
  };
};

export default citationRemark;
