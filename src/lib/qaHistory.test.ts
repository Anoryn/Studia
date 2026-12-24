import { describe, expect, it } from "vitest";
import {
  buildQaTurns,
  normalizeQuestion,
  pickActiveTurnId,
  questionExcerpt,
} from "./qaHistory";

describe("qaHistory", () => {
  it("把提问中的换行与连续空白收拢为单个空格", () => {
    expect(normalizeQuestion("  第一行\n\n第二行\t 继续  ")).toBe("第一行 第二行 继续");
  });

  it("按完整字符截断摘要，不拆开表情或生僻字", () => {
    expect(questionExcerpt("😀😀😀😀😀", 4)).toBe("😀😀😀…");
    expect(questionExcerpt("短问题", 4)).toBe("短问题");
  });

  it("只从用户消息生成本页提问，并保留页面顺序与定位 id", () => {
    const turns = buildQaTurns([
      {
        id: "user-1",
        role: "user",
        content: "二次型正定矩阵有哪些判定方法？\n请分步骤说明。",
        createdAt: "2026-12-24T09:00:00Z",
      },
      {
        id: "assistant-1",
        role: "assistant",
        content: "可以用顺序主子式、特征值或合同变换来判断。",
        createdAt: "2026-12-24T09:00:01Z",
      },
      { id: "blank", role: "user", content: " \n\t ", createdAt: "2026-12-24T09:01:00Z" },
      {
        id: "user-2",
        role: "user",
        content: "那实对称矩阵和正定矩阵是什么关系？",
        createdAt: "2026-12-24T09:02:00Z",
      },
    ]);

    expect(turns).toHaveLength(2);
    expect(turns[0]).toMatchObject({
      id: "user-1",
      order: 1,
      excerpt: "二次型正定矩阵有哪些判定方法？ 请分步骤说明。",
      createdAt: "2026-12-24T09:00:00Z",
    });
    expect(turns[1]).toMatchObject({ id: "user-2", order: 2 });
    expect(turns[1].question).toBe("那实对称矩阵和正定矩阵是什么关系？");
  });

  it("滚动定位取越过阅读线的最后一问，阅读线以上无提问时取第一问", () => {
    const positions = [
      { id: "q1", top: 120 },
      { id: "q2", top: 240 },
      { id: "q3", top: 360 },
    ];
    expect(pickActiveTurnId([], 200)).toBeNull();
    expect(pickActiveTurnId(positions, 100)).toBe("q1");
    expect(pickActiveTurnId(positions, 240)).toBe("q2");
    expect(pickActiveTurnId(positions, 300)).toBe("q2");
    expect(pickActiveTurnId(positions, 359)).toBe("q2");
    expect(pickActiveTurnId(positions, 360)).toBe("q3");
    expect(pickActiveTurnId(positions, 900)).toBe("q3");
  });
});
