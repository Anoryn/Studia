/** 全站统一的日期展示规则：当年省略年份；列表与消息共用同一套。 */

export function parseDateValue(value: string | null | undefined): Date | null {
  if (!value) return null;
  const normalized = value.length <= 10 ? `${value}T00:00:00` : value;
  const date = new Date(normalized);
  return Number.isNaN(date.getTime()) ? null : date;
}

/** 列表中展示日期：当年「12月20日」，跨年「2026年12月20日」。 */
export function formatListDate(value: string | null | undefined): string {
  const date = parseDateValue(value);
  if (date === null) return value ?? "";
  const now = new Date();
  const md = `${date.getMonth() + 1}月${date.getDate()}日`;
  return date.getFullYear() === now.getFullYear() ? md : `${date.getFullYear()}年${md}`;
}

/** 始终带年份的完整中文日期：「2026年12月1日」。 */
export function formatFullDate(value: string | null | undefined): string {
  const date = parseDateValue(value);
  if (date === null) return value ?? "";
  return `${date.getFullYear()}年${date.getMonth() + 1}月${date.getDate()}日`;
}

/** 计划起止范围：「2026年12月1日 – 2027年1月15日」。 */
export function formatDateRange(start: string | null | undefined, end: string | null | undefined): string {
  return `${formatFullDate(start)} – ${formatFullDate(end)}`;
}

/** 消息 / 记录时间：今天 / 昨天用相对词，其余用「12月20日 17:36」。 */
export function formatTimestamp(value: string | null | undefined): string {
  const date = parseDateValue(value);
  if (date === null) return value ?? "";
  const now = new Date();
  const hh = String(date.getHours()).padStart(2, "0");
  const mm = String(date.getMinutes()).padStart(2, "0");
  const startOfToday = new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime();
  const dayDiff = Math.floor((startOfToday - new Date(date.getFullYear(), date.getMonth(), date.getDate()).getTime()) / 86400000);
  if (dayDiff === 0) return `今天 ${hh}:${mm}`;
  if (dayDiff === 1) return `昨天 ${hh}:${mm}`;
  const md = `${date.getMonth() + 1}月${date.getDate()}日`;
  const prefix = date.getFullYear() === now.getFullYear() ? md : `${date.getFullYear()}年${md}`;
  return `${prefix} ${hh}:${mm}`;
}