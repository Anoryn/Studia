/** 后端 HTTP 客户端。流式问答走 SSE（fetch + ReadableStream，EventSource 不支持 POST）。 */

import { createParser } from "eventsource-parser";
import type { Citation } from "../types/citation";
import type { CollectionInfo, DeleteCollectionResult } from "../types/collection";
import type { DebugRetrieveResponse } from "../types/debug";
import type { DocumentItem, DeleteDocumentResult, IngestJobView, IngestResult } from "../types/document";
import type { DoneEvent, TraceEvent } from "../types/trace";

export const API_BASE = "http://127.0.0.1:3001";

/** 本地账号令牌（http.ts 写入同一 key）；知识库写接口与设置保存需要携带。 */
function authHeaders(): Record<string, string> {
  try {
    const token = localStorage.getItem("studia:auth");
    return token ? { Authorization: `Bearer ${token}` } : {};
  } catch {
    return {};
  }
}

export interface QueryStreamHandlers {
  onTrace?: (trace: TraceEvent) => void;
  onCitations?: (citations: Citation[]) => void;
  onToken?: (text: string) => void;
  onDone?: (done: DoneEvent) => void;
  onError?: (message: string, info: StreamErrorInfo) => void;
}

/** 失败定位信息。`beforeFirstToken` 决定能否安全重连（已出 token 后重发会重复输出）。 */
export interface StreamErrorInfo {
  beforeFirstToken: boolean;
}

export interface QueryStreamHandle {
  abort: () => void;
}

function describeError(error: unknown): string {
  if (error instanceof Error) {
    if (error.name === "AbortError") return "请求已取消";
    // 后端未启动时 fetch 抛的就是 TypeError: Failed to fetch
    if (error instanceof TypeError) {
      return `无法连接后端 ${API_BASE}（请确认 Studia 后端服务已启动）`;
    }
    return error.message || error.name;
  }
  return String(error);
}

/** 多轮追问时带给后端的历史轮次（role 为 user / assistant）。 */
export interface QueryHistoryItem {
  role: "user" | "assistant";
  content: string;
}

/** 流式问答；collectionId 省略 = 全库检索，传值 = 限定该集合。image = 随问题发送的图片 Data URL，history = 此前对话轮次。 */
export function queryStream(
  query: string,
  topK: number,
  handlers: QueryStreamHandlers,
  collectionId?: string,
  image?: string,
  history?: QueryHistoryItem[],
): QueryStreamHandle {
  const controller = new AbortController();
  let aborted = false;
  let settled = false;
  let tokenCount = 0;

  const fail = (message: string) => {
    if (aborted || settled) return;
    settled = true;
    handlers.onError?.(message, { beforeFirstToken: tokenCount === 0 });
  };

  const dispatch = (name: string | undefined, data: string) => {
    switch (name) {
      case "trace":
        handlers.onTrace?.(JSON.parse(data) as TraceEvent);
        break;
      case "citations":
        handlers.onCitations?.(JSON.parse(data) as Citation[]);
        break;
      case "token":
        // 先计数再分发：即使下游 handler 抛错，这个 token 也算「收到过」。
        tokenCount += 1;
        handlers.onToken?.((JSON.parse(data) as { text: string }).text);
        break;
      case "done":
        settled = true;
        handlers.onDone?.(JSON.parse(data) as DoneEvent);
        break;
      case "error":
        settled = true;
        handlers.onError?.((JSON.parse(data) as { message: string }).message, {
          beforeFirstToken: tokenCount === 0,
        });
        break;
      default:
        break;
    }
  };

  const run = async () => {
    let response: Response;
    try {
      response = await fetch(`${API_BASE}/api/query/stream`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Accept: "text/event-stream",
          ...authHeaders(),
        },
        body: JSON.stringify({
          query,
          top_k: topK,
          ...(collectionId === undefined ? {} : { collection_id: collectionId }),
          ...(image === undefined ? {} : { image }),
          ...(history && history.length > 0 ? { history } : {}),
        }),
        signal: controller.signal,
      });
    } catch (error) {
      fail(describeError(error));
      return;
    }

    if (!response.ok || !response.body) {
      // 参数校验失败（例如空 query）走的是普通 HTTP 错误，不是 SSE。
      const detail = await response.text().catch(() => "");
      fail(
        `HTTP ${response.status}${detail ? ` · ${detail.slice(0, 200)}` : ""}`,
      );
      return;
    }

    const parser = createParser({
      onEvent(event) {
        try {
          dispatch(event.event, event.data);
        } catch (error) {
          // 单帧 JSON 坏了不该中断整个流，但要让用户知道。
          fail(`响应解析失败：${describeError(error)}`);
        }
      },
    });

    const reader = response.body.getReader();
    const decoder = new TextDecoder();

    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        parser.feed(decoder.decode(value, { stream: true }));
      }
    } catch (error) {
      fail(describeError(error));
      return;
    }

    // 流正常结束却没等到 done（后端崩了/断线）时给个明确交代。
    fail("连接中断：未收到 done 事件");
  };

  void run();

  return {
    abort: () => {
      if (aborted) return;
      aborted = true;
      settled = true;
      controller.abort();
    },
  };
}

// ---- AI 答疑流式（SSE）：citations → token* → done / error ----

export interface AiChatStreamCitation {
  index: number;
  id: string;
  source: string;
  chunkPath: string;
  rerankScore: number;
  text: string;
}

export interface AiChatStreamItem {
  id: string;
  role: "user" | "assistant";
  content: string;
  knowledgePoint: string | null;
  citations: AiChatStreamCitation[];
  createdAt: string;
}

export interface AiChatStreamHandlers {
  onCitations?: (citations: AiChatStreamCitation[]) => void;
  onToken?: (text: string) => void;
  onDone?: (result: {
    user: AiChatStreamItem;
    assistant: AiChatStreamItem;
    grounded: boolean;
  }) => void;
  onError?: (message: string) => void;
}

export interface AiChatStreamHandle {
  abort: () => void;
}

/** AI 答疑流式问答（POST /api/ai/chat/stream）。abort 后服务端会停止生成且不落库。 */
export function aiChatStream(
  content: string,
  knowledgePoint: string | undefined,
  handlers: AiChatStreamHandlers,
): AiChatStreamHandle {
  const controller = new AbortController();
  let aborted = false;
  let settled = false;

  const fail = (message: string) => {
    if (aborted || settled) return;
    settled = true;
    handlers.onError?.(message);
  };

  const dispatch = (name: string | undefined, data: string) => {
    switch (name) {
      case "citations":
        handlers.onCitations?.(JSON.parse(data) as AiChatStreamCitation[]);
        break;
      case "token":
        handlers.onToken?.((JSON.parse(data) as { text: string }).text);
        break;
      case "done":
        settled = true;
        handlers.onDone?.(
          JSON.parse(data) as {
            user: AiChatStreamItem;
            assistant: AiChatStreamItem;
            grounded: boolean;
          },
        );
        break;
      case "error":
        settled = true;
        handlers.onError?.((JSON.parse(data) as { message: string }).message);
        break;
      default:
        break;
    }
  };

  const run = async () => {
    let response: Response;
    try {
      response = await fetch(`${API_BASE}/api/ai/chat/stream`, {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          Accept: "text/event-stream",
          ...authHeaders(),
        },
        body: JSON.stringify({
          content,
          knowledgePoint: knowledgePoint || undefined,
        }),
        signal: controller.signal,
      });
    } catch (error) {
      fail(describeError(error));
      return;
    }

    if (!response.ok || !response.body) {
      const detail = await response.text().catch(() => "");
      fail(`HTTP ${response.status}${detail ? ` · ${detail.slice(0, 200)}` : ""}`);
      return;
    }

    const parser = createParser({
      onEvent(event) {
        try {
          dispatch(event.event, event.data);
        } catch (error) {
          // 单帧 JSON 坏了不该中断整个流，但要让用户知道。
          fail(`响应解析失败：${describeError(error)}`);
        }
      },
    });

    const reader = response.body.getReader();
    const decoder = new TextDecoder();
    try {
      for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        parser.feed(decoder.decode(value, { stream: true }));
      }
    } catch (error) {
      fail(describeError(error));
      return;
    }
    fail("连接中断：未收到 done 事件");
  };

  void run();

  return {
    abort: () => {
      if (aborted) return;
      aborted = true;
      settled = true;
      controller.abort();
    },
  };
}

export interface ChunkDetail {
  id: string;
  text: string;
  source: string;
  chunk_path: string;
}

export async function fetchChunk(id: string): Promise<ChunkDetail> {
  const response = await fetch(`${API_BASE}/api/chunk/${encodeURIComponent(id)}`);
  if (!response.ok) {
    throw new Error(`fetchChunk(${id}): HTTP ${response.status}`);
  }
  return (await response.json()) as ChunkDetail;
}


/**
 * 拉取一次检索的四阶段中间结果；单次约 3s，必须懒加载（展开面板才发）。
 * `collectionId` 必须与对话检索一致，否则面板展示的召回范围与实际回答不符。
 */
export async function debugRetrieve(
  query: string,
  collectionId?: string,
): Promise<DebugRetrieveResponse> {
  const q = query.trim();
  if (q === "") {
    throw new Error("检索调试需要非空的 query");
  }

  const scope =
    collectionId === undefined
      ? ""
      : `&collection_id=${encodeURIComponent(collectionId)}`;

  try {
    const response = await fetch(
      `${API_BASE}/api/debug/retrieve?q=${encodeURIComponent(q)}${scope}`,
    );
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as DebugRetrieveResponse;
  } catch (error) {
    throw new Error(describeError(error));
  }
}


/** `GET /health` 响应。值全部只读（改 env 需重启），前端不做可编辑控件。 */
export interface HealthInfo {
  status: string;
  model: string;
  embed_model: string;
  rerank_model: string;
  chunk_count: number;
}

export async function getHealth(): Promise<HealthInfo> {
  try {
    const response = await fetch(`${API_BASE}/health`);
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as HealthInfo;
  } catch (error) {
    throw new Error(describeError(error));
  }
}

/** 单个模型服务的可用性（接口只返回是否可达，不回传地址与模型文件列表）。 */
export interface ServiceStatus {
  reachable: boolean;
}

/** 聊天 / 嵌入 / 重排三类 llama.cpp 模型服务的探活结果。 */
export interface ServicesStatus {
  chat: ServiceStatus;
  embed: ServiceStatus;
  rerank: ServiceStatus;
}

/** 探活三类模型服务；该接口永远返回 200，不可达由 `reachable` 表达。 */
export async function getServicesStatus(): Promise<ServicesStatus> {
  try {
    const response = await fetch(`${API_BASE}/api/services/status`);
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as ServicesStatus;
  } catch (error) {
    throw new Error(describeError(error));
  }
}


/** 读出后端 `{ error: string }` 错误体，比只报 HTTP 状态码有用。 */
async function errorDetail(response: Response): Promise<string> {
  try {
    const text = await response.text();
    if (!text) return "";
    try {
      const parsed = JSON.parse(text) as { error?: string };
      return ` · ${parsed.error ?? text.slice(0, 200)}`;
    } catch {
      return ` · ${text.slice(0, 200)}`;
    }
  } catch {
    return "";
  }
}

/** 文档列表；`collectionId` 省略 = 全库（跨集合按 source 聚合，保持旧行为）。 */
export async function listDocuments(
  collectionId?: string,
): Promise<DocumentItem[]> {
  const scope =
    collectionId === undefined
      ? ""
      : `?collection_id=${encodeURIComponent(collectionId)}`;
  try {
    const response = await fetch(`${API_BASE}/api/documents${scope}`);
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as DocumentItem[];
  } catch (error) {
    throw new Error(describeError(error));
  }
}

/** 删除文档（source 级）。collectionId 省略 = 跨集合删，传值 = 只删该集合。source 须 encode。 */
export async function deleteDocument(
  source: string,
  collectionId?: string,
): Promise<DeleteDocumentResult> {
  const scope =
    collectionId === undefined
      ? ""
      : `?collection_id=${encodeURIComponent(collectionId)}`;
  try {
    const response = await fetch(
      `${API_BASE}/api/documents/${encodeURIComponent(source)}${scope}`,
      { method: "DELETE", headers: authHeaders() },
    );
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as DeleteDocumentResult;
  } catch (error) {
    throw new Error(describeError(error));
  }
}

/** 摄入本地文件/目录（绝对路径，同步）。collectionId 省略落 default，传值写入该集合。 */
export async function ingestPath(
  filePath: string,
  collectionId?: string,
): Promise<IngestResult> {
  try {
    const response = await fetch(`${API_BASE}/api/ingest`, {
      method: "POST",
      headers: { "Content-Type": "application/json", ...authHeaders() },
      body: JSON.stringify({
        file_path: filePath,
        ...(collectionId === undefined ? {} : { collection_id: collectionId }),
      }),
    });
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as IngestResult;
  } catch (error) {
    throw new Error(describeError(error));
  }
}

/** `POST /api/ingest/jobs` —— 启动后台导入任务，返回任务 id；进度用 `getIngestJob` 轮询。 */
export async function startIngestJob(
  filePath: string,
  collectionId?: string,
): Promise<{ id: string }> {
  try {
    const response = await fetch(`${API_BASE}/api/ingest/jobs`, {
      method: "POST",
      headers: { "Content-Type": "application/json", ...authHeaders() },
      body: JSON.stringify({
        file_path: filePath,
        ...(collectionId === undefined ? {} : { collection_id: collectionId }),
      }),
    });
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as { id: string };
  } catch (error) {
    throw new Error(describeError(error));
  }
}

export async function getIngestJob(id: string): Promise<IngestJobView> {
  try {
    const response = await fetch(`${API_BASE}/api/ingest/jobs/${encodeURIComponent(id)}`, {
      headers: { ...authHeaders() },
    });
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as IngestJobView;
  } catch (error) {
    throw new Error(describeError(error));
  }
}

export async function cancelIngestJob(id: string): Promise<IngestJobView> {
  try {
    const response = await fetch(`${API_BASE}/api/ingest/jobs/${encodeURIComponent(id)}/cancel`, {
      method: "POST",
      headers: { ...authHeaders() },
    });
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as IngestJobView;
  } catch (error) {
    throw new Error(describeError(error));
  }
}

/** `GET /api/collections` —— 集合列表（chunk 数与文档数都是后端聚合）。 */
export async function listCollections(): Promise<CollectionInfo[]> {
  try {
    const response = await fetch(`${API_BASE}/api/collections`);
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as CollectionInfo[];
  } catch (error) {
    throw new Error(describeError(error));
  }
}

/** `DELETE /api/collections/{id}` —— 级联删除该集合全部 chunk；`default` 会被后端拒绝（400）。 */
export async function deleteCollection(
  collectionId: string,
): Promise<DeleteCollectionResult> {
  try {
    const response = await fetch(
      `${API_BASE}/api/collections/${encodeURIComponent(collectionId)}`,
      { method: "DELETE", headers: authHeaders() },
    );
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as DeleteCollectionResult;
  } catch (error) {
    throw new Error(describeError(error));
  }
}

// ---- 设置中心（模型服务配置落库 + 热生效） ----

export interface ServiceSettingsView {
  baseUrl: string;
  model: string;
  hasApiKey: boolean;
}

export interface SettingsView {
  model: {
    chat: ServiceSettingsView;
    embed: ServiceSettingsView;
    rerank: ServiceSettingsView;
  };
  defaults: {
    chat: { baseUrl: string; model: string };
    embed: { baseUrl: string; model: string };
    rerank: { baseUrl: string; model: string };
  };
  ports: {
    backend: number | null;
    chat: number | null;
    embed: number | null;
    rerank: number | null;
  };
  server: {
    persisted: boolean;
    envLocked: string[];
  };
  knowledge: {
    /** 当前嵌入模型与生成现有向量时不一致（且库里有切片）→ 需要重建向量索引 */
    embedStale: boolean;
    chunks: number;
  };
  study: StudyPrefs;
}

/** 学习偏好（对应后端 app_settings 的 study_prefs）。 */
export interface StudyPrefs {
  /** 关闭后不再生成学习提醒 */
  remindersEnabled: boolean;
  /** 每日提醒时间（本地 HH:MM），到点后才生成每日类提醒 */
  reminderTime: string;
  /** 打卡页默认专注时长（分钟，5–240） */
  focusMinutes: number;
}

/** `POST /api/kb/reindex` —— 用当前嵌入模型重建全部切片向量（需登录）。 */
export async function reindexKnowledgeBase(): Promise<{ message: string; chunks: number }> {
  const response = await fetch(`${API_BASE}/api/kb/reindex`, {
    method: "POST",
    headers: { ...authHeaders() },
  });
  if (!response.ok) {
    let message = `HTTP ${response.status}`;
    try {
      const text = await response.text();
      if (text) {
        try {
          const parsed = JSON.parse(text) as { error?: string };
          message = parsed.error ?? text.slice(0, 200);
        } catch {
          message = text.slice(0, 200);
        }
      }
    } catch {
      // 保留状态码文案
    }
    throw new Error(message);
  }
  return (await response.json()) as { message: string; chunks: number };
}

export interface ServiceSettingsUpdate {
  baseUrl?: string;
  model?: string;
  apiKey?: string;
}

export interface SettingsUpdateInput {
  chat?: ServiceSettingsUpdate;
  embed?: ServiceSettingsUpdate;
  rerank?: ServiceSettingsUpdate;
  study?: StudyPrefs;
}

export async function getSettings(): Promise<SettingsView> {
  try {
    const response = await fetch(`${API_BASE}/api/settings`, { headers: authHeaders() });
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as SettingsView;
  } catch (error) {
    throw new Error(describeError(error));
  }
}

export async function updateSettings(input: SettingsUpdateInput): Promise<SettingsView> {
  const response = await fetch(`${API_BASE}/api/settings`, {
    method: "PUT",
    headers: { "Content-Type": "application/json", ...authHeaders() },
    body: JSON.stringify(input),
  });
  if (!response.ok) {
    let message = `HTTP ${response.status}`;
    try {
      const text = await response.text();
      if (text) {
        try {
          const parsed = JSON.parse(text) as { error?: string };
          message = parsed.error ?? text.slice(0, 200);
        } catch {
          message = text.slice(0, 200);
        }
      }
    } catch {
      // 保留状态码文案
    }
    throw new Error(message);
  }
  return (await response.json()) as SettingsView;
}

// ---- 首启向导：环境检测 ----

export interface SetupDetect {
  platform: string;
  gpu: { available: boolean; vramGb: number } | null;
  llama: { found: boolean };
  models: {
    exists: boolean;
    files: { chat: boolean; embed: boolean; rerank: boolean; mmproj: boolean };
  };
  services: ServicesStatus;
}

export async function setupDetect(): Promise<SetupDetect> {
  try {
    const response = await fetch(`${API_BASE}/api/setup/detect`, { headers: authHeaders() });
    if (!response.ok) {
      throw new Error(`HTTP ${response.status}${await errorDetail(response)}`);
    }
    return (await response.json()) as SetupDetect;
  } catch (error) {
    throw new Error(describeError(error));
  }
}
