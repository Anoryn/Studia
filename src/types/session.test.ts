import { describe, expect, it } from "vitest";
import { normalizeSessions, type Session } from "./session";

function sessionWith(status: "streaming" | "reconnecting" | "done" | "error"): Session {
  return {
    id: "s1",
    title: "测试",
    createdAt: 1,
    updatedAt: 2,
    pinned: false,
    messages: [
      { id: "u1", role: "user", text: "问题" },
      { id: "a1", role: "assistant", text: "部分回答", status, retryCount: 2 },
    ],
  };
}

describe("normalizeSessions", () => {
  it("把上次退出遗留的 streaming / reconnecting 转为已中断的 error 状态", () => {
    for (const status of ["streaming", "reconnecting"] as const) {
      const [session] = normalizeSessions([sessionWith(status)]);
      const reply = session.messages[1];
      expect(reply.status).toBe("error");
      expect(reply.error).toBeTruthy();
      expect(reply.retryCount).toBeUndefined();
      // 已生成的部分内容保留
      expect(reply.text).toBe("部分回答");
    }
  });

  it("已完成的回答与旧数据 collectionId 归一互不影响", () => {
    const [session] = normalizeSessions([sessionWith("done")]);
    expect(session.messages[1].status).toBe("done");
    expect(session.messages[0].collectionId).toBeNull();
    expect(session.messages[1].collectionId).toBeNull();
  });
});
