/** 智能答疑页内导航：只从当前页面的消息中提取用户提问，不额外持久化数据。 */

export interface QaHistoryMessage {
  id: string;
  role: "user" | "assistant";
  content: string;
  createdAt?: string;
}

export interface QaTurn {
  /** 对应用户消息的 id，也是页面内滚动定位的锚点。 */
  id: string;
  /** 从 1 开始的提问序号。 */
  order: number;
  /** 折叠换行后的完整提问，用于 title / 无障碍标签。 */
  question: string;
  /** 面板与无障碍标签使用的短摘要。 */
  excerpt: string;
  createdAt: string;
}

/** 将换行与连续空白收拢为单个空格，保留原始提问文本用于定位说明。 */
export function normalizeQuestion(text: string): string {
  return text.replace(/\s+/g, " ").trim();
}

/** 按可见字符（而非 UTF-16 code unit）截断，避免拆开表情或生僻字。 */
export function questionExcerpt(question: string, maxLength = 56): string {
  const chars = Array.from(question);
  if (chars.length <= maxLength) return question;
  return `${chars.slice(0, Math.max(1, maxLength - 1)).join("").trimEnd()}…`;
}

/** 按页面顺序取出用户提问；工具消息、空消息与 assistant 回答都不进入导航。 */
export function buildQaTurns(messages: readonly QaHistoryMessage[]): QaTurn[] {
  const turns: QaTurn[] = [];
  for (const message of messages) {
    if (message.role !== "user") continue;
    const question = normalizeQuestion(message.content);
    if (!question) continue;
    turns.push({
      id: message.id,
      order: turns.length + 1,
      question,
      excerpt: questionExcerpt(question),
      createdAt: message.createdAt ?? "",
    });
  }
  return turns;
}

/**
 * 滚动定位：以阅读线为锚，取最后一个已到达（或其顶部越过锚点）的提问。
 * positions 需按页面顺序排列；首个提问尚未到达锚点时，仍然视为当前项。
 */
export function pickActiveTurnId(
  positions: readonly { id: string; top: number }[],
  anchor: number,
): string | null {
  if (positions.length === 0) return null;
  let active = positions[0].id;
  for (const position of positions) {
    if (position.top > anchor) break;
    active = position.id;
  }
  return active;
}
