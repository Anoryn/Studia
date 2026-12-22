import { describe, expect, it } from "vitest";
import {
  formatDateRange,
  formatFullDate,
  formatListDate,
  formatTimestamp,
  parseDateValue,
} from "./format";

const pad = (value: number) => String(value).padStart(2, "0");
const ymd = (date: Date) => `${date.getFullYear()}-${pad(date.getMonth() + 1)}-${pad(date.getDate())}`;

describe("parseDateValue", () => {
  it("解析纯日期与 ISO 时间戳", () => {
    const date = parseDateValue("2026-12-21");
    expect(date).not.toBeNull();
    expect(date?.getFullYear()).toBe(2026);
    expect(date?.getMonth()).toBe(11);
    expect(date?.getDate()).toBe(21);
    expect(parseDateValue("2026-12-21T10:30:00")?.getHours()).toBe(10);
  });

  it("空值与非法输入返回 null", () => {
    expect(parseDateValue(null)).toBeNull();
    expect(parseDateValue("")).toBeNull();
    expect(parseDateValue("not-a-date")).toBeNull();
  });
});

describe("formatListDate", () => {
  it("当年省略年份，跨年带年份", () => {
    const now = new Date();
    const thisYear = now.getFullYear();
    expect(formatListDate(`${thisYear}-03-05`)).toBe("3月5日");
    expect(formatListDate(`${thisYear - 1}-12-31`)).toBe(`${thisYear - 1}年12月31日`);
  });

  it("无法解析时原样返回", () => {
    expect(formatListDate("草稿")).toBe("草稿");
    expect(formatListDate(null)).toBe("");
  });
});

describe("formatFullDate / formatDateRange", () => {
  it("始终带年份的完整日期", () => {
    expect(formatFullDate("2026-12-01")).toBe("2026年12月1日");
    expect(formatFullDate("2026-12-01T08:00:00")).toBe("2026年12月1日");
  });

  it("计划起止区间", () => {
    expect(formatDateRange("2026-12-01", "2027-01-15")).toBe("2026年12月1日 – 2027年1月15日");
  });
});

describe("formatTimestamp", () => {
  it("今天 / 昨天用相对词并带时间", () => {
    const now = new Date();
    const today = `${ymd(now)}T09:05:00`;
    expect(formatTimestamp(today)).toBe("今天 09:05");

    const yesterdayDate = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 1);
    const yesterday = `${ymd(yesterdayDate)}T18:40:00`;
    expect(formatTimestamp(yesterday)).toBe("昨天 18:40");
  });

  it("更早的日期显示月日与时间，跨年带年份", () => {
    const now = new Date();
    const earlier = new Date(now.getFullYear(), now.getMonth(), now.getDate() - 10);
    const formatted = formatTimestamp(`${ymd(earlier)}T08:00:00`);
    expect(formatted).toBe(`${earlier.getMonth() + 1}月${earlier.getDate()}日 08:00`);

    const lastYear = new Date(now.getFullYear() - 1, 5, 15);
    expect(formatTimestamp(`${ymd(lastYear)}T12:30:00`)).toBe(`${now.getFullYear() - 1}年6月15日 12:30`);
  });
});