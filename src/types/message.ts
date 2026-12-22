import type { Citation } from "./citation";
import type { DoneEvent, TraceEvent } from "./trace";

/** 连接建立阶段的自动重连上限；硬编码，与 `useQueryStream` 的 `RETRY_DELAYS_MS` 对应。 */
export const MAX_RETRIES = 3;

/**
 * AI 消息状态：`streaming` 流式中 / `reconnecting` 等待重连 / `done` 完成 / `error` 终态。
 */
export type MessageStatus = "streaming" | "reconnecting" | "done" | "error";

export interface ChatMessage {
  id: string;
  role: "user" | "assistant";
  text: string;
  /** 用户消息附带的图片（压缩后的 JPEG Data URL），仅用于展示与重试。 */
  image?: string;
  status?: MessageStatus;
  retryCount?: number;
  error?: string;
  trace?: TraceEvent;
  citations?: Citation[];
  done?: DoneEvent;
  /** 消息级检索范围：string = 该集合，null = 全库，undefined = 旧数据归一为 null。 */
  collectionId?: string | null;
}
