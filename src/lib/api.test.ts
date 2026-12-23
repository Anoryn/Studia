import { afterEach, describe, expect, it, vi } from "vitest";
import { aiChatStream, queryStream } from "./api";

interface SseEvent {
  event: string;
  data: string;
}

/** 把 SSE 帧拼成一个流式 Response（逐帧编码，模拟后端分块下发）。 */
function sseResponse(events: SseEvent[]): Response {
  const body = events
    .map((e) => `event: ${e.event}\ndata: ${e.data}\n\n`)
    .join("");
  const encoder = new TextEncoder();
  const stream = new ReadableStream<Uint8Array>({
    start(controller) {
      controller.enqueue(encoder.encode(body));
      controller.close();
    },
  });
  return new Response(stream, { headers: { "Content-Type": "text/event-stream" } });
}

async function waitFor(condition: () => boolean, timeout = 100): Promise<void> {
  const start = Date.now();
  while (!condition()) {
    if (Date.now() - start > timeout) throw new Error("等待事件超时");
    await new Promise((resolve) => setTimeout(resolve, 5));
  }
}

describe("queryStream 共享 SSE 读取器", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("成功流：依次分发 token 与 done，不触发 onError", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(
        sseResponse([
          { event: "token", data: JSON.stringify({ text: "你好" }) },
          { event: "token", data: JSON.stringify({ text: "世界" }) },
          {
            event: "done",
            data: JSON.stringify({ total_ms: 10, generate_ms: 5 }),
          },
        ]),
      ),
    );

    const onToken = vi.fn();
    const onDone = vi.fn();
    const onError = vi.fn();
    queryStream("你是谁", 3, { onToken, onDone, onError });

    await waitFor(() => onDone.mock.calls.length > 0);
    expect(onToken).toHaveBeenNthCalledWith(1, "你好");
    expect(onToken).toHaveBeenNthCalledWith(2, "世界");
    expect(onDone).toHaveBeenCalledWith({ total_ms: 10, generate_ms: 5 });
    expect(onError).not.toHaveBeenCalled();
  });

  it("HTTP 错误：读取错误详情并拼成 HTTP 状态 · 文案", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(
        new Response(JSON.stringify({ error: "参数校验失败" }), { status: 400 }),
      ),
    );

    const onError = vi.fn();
    queryStream("", 3, { onError });

    await waitFor(() => onError.mock.calls.length > 0);
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError.mock.calls[0][0]).toMatch(/^HTTP 400 · /);
    // 未收到 token，beforeFirstToken 为 true
    expect(onError.mock.calls[0][1]).toEqual({ beforeFirstToken: true });
  });

  it("解析失败：单帧 JSON 损坏兜底为「响应解析失败」，且不中断后续帧", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(
        sseResponse([
          { event: "token", data: "不是 JSON" },
          { event: "token", data: JSON.stringify({ text: "后半段" }) },
        ]),
      ),
    );

    const onToken = vi.fn();
    const onError = vi.fn();
    queryStream("试一下", 3, { onToken, onError });

    await waitFor(() => onError.mock.calls.length > 0);
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError.mock.calls[0][0]).toMatch(/^响应解析失败：/);
    // 坏帧之后的 token 仍然分发
    expect(onToken).toHaveBeenCalledWith("后半段");
  });

  it("连接中断：流结束但未收到 done 事件时触发一次 onError", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(
        sseResponse([{ event: "token", data: JSON.stringify({ text: "半截" }) }]),
      ),
    );

    const onError = vi.fn();
    queryStream("半截回答", 3, { onError });

    await waitFor(() => onError.mock.calls.length > 0);
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError.mock.calls[0][0]).toBe("连接中断：未收到 done 事件");
  });

  it("取消：abort 后不再触发 onError", async () => {
    const pending = new Response(new ReadableStream<Uint8Array>());
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(pending));

    const onError = vi.fn();
    const handle = queryStream("取消我", 3, { onError });
    handle.abort();

    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(onError).not.toHaveBeenCalled();
  });
});

describe("aiChatStream 共享 SSE 读取器", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("成功流：分发 citations、token 与 done，不触发 onError", async () => {
    const citations = [{ index: 0, id: "c1", source: "s", chunkPath: "p", rerankScore: 1, text: "t" }];
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(
        sseResponse([
          { event: "citations", data: JSON.stringify(citations) },
          { event: "token", data: JSON.stringify({ text: "答疑" }) },
          {
            event: "done",
            data: JSON.stringify({
              user: { id: "u", role: "user", content: "问", knowledgePoint: null, citations: [], createdAt: "" },
              assistant: { id: "a", role: "assistant", content: "答", knowledgePoint: null, citations, createdAt: "" },
              grounded: true,
            }),
          },
        ]),
      ),
    );

    const onCitations = vi.fn();
    const onToken = vi.fn();
    const onDone = vi.fn();
    const onError = vi.fn();
    aiChatStream("问", "知识点", { onCitations, onToken, onDone, onError });

    await waitFor(() => onDone.mock.calls.length > 0);
    expect(onCitations).toHaveBeenCalledWith(citations);
    expect(onToken).toHaveBeenCalledWith("答疑");
    expect(onDone).toHaveBeenCalled();
    expect(onError).not.toHaveBeenCalled();
  });

  it("HTTP 错误：触发一次 onError，文案带状态码", async () => {
    vi.stubGlobal(
      "fetch",
      vi.fn().mockResolvedValue(
        new Response(JSON.stringify({ error: "服务不可用" }), { status: 503 }),
      ),
    );

    const onError = vi.fn();
    aiChatStream("问", undefined, { onError });

    await waitFor(() => onError.mock.calls.length > 0);
    expect(onError).toHaveBeenCalledTimes(1);
    expect(onError.mock.calls[0][0]).toMatch(/^HTTP 503 · /);
  });
});
