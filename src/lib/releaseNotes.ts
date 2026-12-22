export interface ReleaseNoteSection {
  title: string;
  items: string[];
}

/**
 * 把发布说明（release-notes/vX.Y.Z.md 或 GitHub Release body）解析成
 * 「新增 / 改进 / 修复」等分组，供更新弹窗以清晰的结构展示。
 */
export function parseReleaseNotes(body?: string | null): ReleaseNoteSection[] {
  if (!body || !body.trim()) return [];
  const lines = body.replace(/\r\n/g, "\n").split("\n");
  const sections: ReleaseNoteSection[] = [];
  let current: ReleaseNoteSection = { title: "更新内容", items: [] };

  const flush = () => {
    if (current.items.length > 0) {
      sections.push(current);
    }
  };

  for (const rawLine of lines) {
    const line = rawLine.trim();
    if (!line) continue;

    const heading = line.match(/^#{1,4}\s+(.+)$/);
    if (heading) {
      flush();
      current = { title: heading[1].trim(), items: [] };
      continue;
    }

    const bullet = line.match(/^(?:[-*•]|\d+[.、)])\s+(.+)$/);
    if (bullet) {
      current.items.push(bullet[1].trim());
      continue;
    }

    current.items.push(line);
  }
  flush();
  return sections;
}