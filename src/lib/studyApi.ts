/** 学习平台接口（本地账号 + 学习计划 / 任务 / 打卡 / 数据 / 消息 / AI 答疑 / AI 诊断）。 */

import { request } from "./http";

export interface AuthUser {
  userId: string;
  username: string;
  nickname: string;
  avatarUrl: string | null;
}

export interface AuthResult {
  token: string;
  user: AuthUser;
}

export interface Plan {
  id: string;
  name: string;
  startDate: string;
  endDate: string;
  dailyTasks: string;
  knowledgeTags: string;
  status: "in_progress" | "paused" | "completed";
  createdAt: string;
  updatedAt: string;
  completedDays: number;
  totalDays: number;
}

export interface CreatePlanInput {
  name: string;
  startDate: string;
  endDate: string;
  dailyTasks?: string;
  knowledgeTags?: string;
}

export interface TaskItem {
  id: string;
  planId: string;
  title: string;
  description: string | null;
  taskDate: string | null;
  sortOrder: number;
  completed: boolean;
  completedAt: string | null;
  createdAt: string;
}

export interface TodayTask {
  planId: string;
  planName: string;
  dailyTasks: string;
  checkedIn: boolean;
  checkinId: string | null;
  status: "completed" | "incomplete" | "partial" | null;
  studyDuration: number;
  /** 已有打卡记录里的薄弱点 / 备注（未打卡时为 null），修改打卡时用于回填。 */
  weakPoints: string | null;
  remark: string | null;
  date: string;
}

export interface CheckinItem {
  id: string;
  planId: string;
  planName: string;
  status: "completed" | "incomplete" | "partial";
  studyDuration: number;
  weakPoints: string | null;
  remark: string | null;
  date: string;
  isSupplement: boolean;
  createdAt: string;
}

export interface DashboardData {
  todoToday: number;
  completedToday: number;
  overdueTasks: number;
  warningCount: number;
}

export interface ProgressData {
  planName: string;
  theoreticalProgress: number;
  actualProgress: number;
  totalDays: number;
  completedDays: number;
  dailyData: { date: string; completed: boolean; studyDuration: number }[];
}

export interface WeakPoint {
  id: string;
  name: string;
  category: string;
  frequency: number;
  level: number;
  status: string;
}

export interface OverdueItem {
  planId: string;
  planName: string;
  endDate: string;
  lastCheckinDate: string | null;
  overdueDays: number;
}

export interface MessageItem {
  id: string;
  type: string;
  title: string;
  content: string;
  read: boolean;
  relatedId: string | null;
  createdAt: string;
}

export interface ChatCitation {
  index: number;
  id: string;
  source: string;
  chunkPath: string;
  rerankScore: number;
  text: string;
}

export interface AiChatItem {
  id: string;
  role: "user" | "assistant";
  content: string;
  knowledgePoint: string | null;
  citations: ChatCitation[];
  createdAt: string;
}

export interface DiagnosisWeakPoint {
  name: string;
  frequency: number;
  level: number;
}

export interface DiagnosisData {
  planName: string;
  planDuration: number;
  /** 本次统计范围与计划周期取交集后的天数（完成率分母）。 */
  scopeDays?: number;
  totalCheckins: number;
  completedCheckins: number;
  completionRate: number;
  avgStudyDuration: number;
  weakPoints: DiagnosisWeakPoint[];
  knowledgeTags: string;
  taskTotal?: number;
  taskCompleted?: number;
}

export interface DiagnosisItem {
  id: string;
  planId: string;
  title: string;
  content: string;
  data: DiagnosisData | null;
  createdAt: string;
}

// ---- 账号 ----

export function register(username: string, password: string, nickname?: string): Promise<AuthResult> {
  return request<AuthResult>("/api/auth/register", {
    method: "POST",
    authenticated: false,
    body: JSON.stringify({ username, password, nickname }),
  });
}

export function login(username: string, password: string): Promise<AuthResult> {
  return request<AuthResult>("/api/auth/login", {
    method: "POST",
    authenticated: false,
    body: JSON.stringify({ username, password }),
  });
}

export function logout(): Promise<{ message: string }> {
  return request("/api/user/logout", { method: "POST" });
}

/** 修改密码：成功后会保留当前登录，其他设备会话失效。 */
export function changePassword(oldPassword: string, newPassword: string): Promise<{ message: string }> {
  return request("/api/user/password", {
    method: "PUT",
    body: JSON.stringify({ old_password: oldPassword, new_password: newPassword }),
  });
}

/** 注销账号：密码确认后删除该账号的全部学习数据与账号本身。 */
export function deleteAccount(password: string): Promise<{ message: string }> {
  return request("/api/user/account", {
    method: "DELETE",
    body: JSON.stringify({ password }),
  });
}

// ---- 对话会话（服务端持久化） ----

export interface ServerSessionRow {
  id: string;
  title: string;
  pinned: boolean;
  updatedAt: number;
  /** 前端 Session 的 JSON 字符串 */
  data: string;
}

/** 拉取当前账号的全部服务端会话：按游标自动翻页，避免被单页 200 条上限截断。 */
export async function listServerSessions(): Promise<ServerSessionRow[]> {
  const all: ServerSessionRow[] = [];
  let cursor: string | null = null;
  for (let page = 0; page < 200; page += 1) {
    const query = new URLSearchParams({ limit: "200" });
    if (cursor !== null) query.set("cursor", cursor);
    const data = await request<{ items: ServerSessionRow[]; nextCursor?: string | null }>(
      `/api/chat/sessions?${query.toString()}`,
    );
    if (Array.isArray(data.items)) all.push(...data.items);
    if (!data.nextCursor || !Array.isArray(data.items) || data.items.length === 0) break;
    cursor = data.nextCursor;
  }
  return all;
}

export function putServerSession(row: {
  id: string;
  title: string;
  pinned: boolean;
  updatedAt: number;
  data: string;
}): Promise<{ id: string; message: string }> {
  return request(`/api/chat/sessions/${encodeURIComponent(row.id)}`, {
    method: "PUT",
    body: JSON.stringify({
      title: row.title,
      pinned: row.pinned,
      updatedAt: row.updatedAt,
      data: row.data,
    }),
  });
}

export function deleteServerSession(id: string): Promise<{ message: string }> {
  return request(`/api/chat/sessions/${encodeURIComponent(id)}`, { method: "DELETE" });
}

// ---- 数据归档 ----

export function exportDataArchive(
  modules: string[],
  targetPath: string,
): Promise<{ message: string; path: string; modules: string[] }> {
  return request("/api/data/archive", {
    method: "POST",
    body: JSON.stringify({ mode: "export", modules, targetPath }),
  });
}

export function importDataArchive(
  modules: string[],
  sourcePath: string,
): Promise<{ message: string; modules: string[]; needsReindex: boolean }> {
  return request("/api/data/archive", {
    method: "POST",
    body: JSON.stringify({ mode: "import", modules, sourcePath }),
  });
}

/** 修改昵称 / 头像（后端字段为 snake_case：avatar_url）。 */
export function updateProfile(input: {
  nickname?: string;
  avatarUrl?: string;
}): Promise<AuthUser> {
  return request<AuthUser>("/api/user/profile", {
    method: "PUT",
    body: JSON.stringify({
      ...(input.nickname !== undefined ? { nickname: input.nickname } : {}),
      ...(input.avatarUrl !== undefined ? { avatar_url: input.avatarUrl } : {}),
    }),
  });
}

// ---- 学习计划 ----

export async function listPlans(status = "all"): Promise<Plan[]> {
  const data = await request<{ items: Plan[] }>(
    `/api/plan/list?status=${encodeURIComponent(status)}`,
  );
  return data.items;
}

export function createPlan(input: CreatePlanInput): Promise<Plan> {
  return request("/api/plan/create", {
    method: "POST",
    body: JSON.stringify(input),
  });
}

export function updatePlan(id: string, input: Partial<CreatePlanInput>): Promise<Plan> {
  return request(`/api/plan/update/${encodeURIComponent(id)}`, {
    method: "PUT",
    body: JSON.stringify(input),
  });
}

export function updatePlanStatus(id: string, status: Plan["status"]): Promise<Plan> {
  return request(`/api/plan/status/${encodeURIComponent(id)}`, {
    method: "PUT",
    body: JSON.stringify({ status }),
  });
}

export function deletePlan(id: string): Promise<{ message: string }> {
  return request(`/api/plan/delete/${encodeURIComponent(id)}`, { method: "DELETE" });
}

// ---- 任务 ----

export async function listTasks(params: {
  planId?: string;
  taskDate?: string;
  completed?: boolean;
} = {}): Promise<TaskItem[]> {
  const query = new URLSearchParams();
  if (params.planId) query.set("planId", params.planId);
  if (params.taskDate) query.set("taskDate", params.taskDate);
  if (params.completed !== undefined) query.set("completed", String(params.completed));
  const suffix = query.toString() ? `?${query.toString()}` : "";
  const data = await request<{ items: TaskItem[] }>(`/api/task/list${suffix}`);
  return data.items;
}

export function createTask(input: {
  planId: string;
  title: string;
  description?: string;
  taskDate?: string | null;
  sortOrder?: number;
}): Promise<TaskItem> {
  return request("/api/task/create", {
    method: "POST",
    body: JSON.stringify(input),
  });
}

export function updateTask(
  id: string,
  input: {
    title?: string;
    description?: string | null;
    taskDate?: string | null;
    sortOrder?: number;
    completed?: boolean;
  },
): Promise<TaskItem> {
  return request(`/api/task/update/${encodeURIComponent(id)}`, {
    method: "PUT",
    body: JSON.stringify(input),
  });
}

export function completeTask(id: string): Promise<TaskItem> {
  return request(`/api/task/complete/${encodeURIComponent(id)}`, { method: "PUT" });
}

/** 批量保存任务顺序：items 为按目标顺序排列的 `{ id, sortOrder }`（sortOrder 从 1 递增）。 */
export function sortTasks(items: { id: string; sortOrder: number }[]): Promise<{ message: string }> {
  return request("/api/task/sort", {
    method: "PUT",
    body: JSON.stringify({ items }),
  });
}

// ---- 打卡 ----

export async function todayTasks(): Promise<{ date: string; items: TodayTask[] }> {
  return request("/api/checkin/today");
}

export function submitCheckin(input: {
  planId: string;
  status: "completed" | "incomplete" | "partial";
  studyDuration?: number;
  weakPoints?: string;
  remark?: string;
}): Promise<CheckinItem> {
  return request("/api/checkin/submit", {
    method: "POST",
    body: JSON.stringify(input),
  });
}

export function supplementCheckin(input: {
  planId: string;
  status: "completed" | "incomplete" | "partial";
  studyDuration?: number;
  weakPoints?: string;
  remark?: string;
  date: string;
}): Promise<CheckinItem> {
  return request("/api/checkin/supplement", {
    method: "POST",
    body: JSON.stringify(input),
  });
}

/** 打卡历史：按 offset 自动翻页，返回区间内全部记录（不再被单页 200 条截断）。 */
export async function checkinHistory(startDate?: string, endDate?: string): Promise<CheckinItem[]> {
  const all: CheckinItem[] = [];
  const pageSize = 200;
  for (let offset = 0; offset < 50_000; offset += pageSize) {
    const query = new URLSearchParams();
    if (startDate) query.set("startDate", startDate);
    if (endDate) query.set("endDate", endDate);
    query.set("limit", String(pageSize));
    query.set("offset", String(offset));
    const data = await request<{ items: CheckinItem[]; total?: number; hasMore?: boolean }>(
      `/api/checkin/history?${query.toString()}`,
    );
    if (!Array.isArray(data.items)) break;
    all.push(...data.items);
    if (!data.hasMore || data.items.length === 0) break;
  }
  return all;
}

// ---- 学习数据 ----

export function dashboard(): Promise<DashboardData> {
  return request("/api/data/dashboard");
}

export function progress(planId: string): Promise<ProgressData> {
  return request(`/api/data/progress/${encodeURIComponent(planId)}`);
}

export async function weakPoints(): Promise<WeakPoint[]> {
  const data = await request<{ items: WeakPoint[] }>("/api/data/weak-point");
  return data.items;
}

export async function overdue(): Promise<OverdueItem[]> {
  const data = await request<{ items: OverdueItem[] }>("/api/data/overdue");
  return data.items;
}

// ---- 消息 ----

export async function listMessages(): Promise<MessageItem[]> {
  const data = await request<{ items: MessageItem[] }>("/api/message/list");
  return data.items;
}

export function readAllMessages(): Promise<{ message: string }> {
  return request("/api/message/read/all", { method: "PUT" });
}

export function readMessage(id: string): Promise<{ message: string }> {
  return request(`/api/message/read/${encodeURIComponent(id)}`, { method: "PUT" });
}

// ---- 错题本 ----

export type MistakeStatus = "open" | "resolved" | "ignored";

export interface MistakeItem {
  id: string;
  planId: string | null;
  weakPointName: string | null;
  title: string;
  content: string;
  answer: string | null;
  analysis: string | null;
  tags: string | null;
  status: MistakeStatus;
  createdAt: string;
  updatedAt: string;
}

export interface MistakeInput {
  title: string;
  content: string;
  answer?: string;
  analysis?: string;
  tags?: string;
  planId?: string;
  weakPointName?: string;
  /** 仅 CSV 导入往返使用：保留原状态（默认 open）。 */
  status?: MistakeStatus;
  /** 仅 CSV 导入往返使用：收录日期（YYYY-MM-DD 或 ISO 字符串）。 */
  createdAt?: string;
}

export async function listMistakes(params: {
  status?: string;
  keyword?: string;
  planId?: string;
} = {}): Promise<MistakeItem[]> {
  const query = new URLSearchParams();
  query.set("status", params.status || "all");
  if (params.keyword) query.set("keyword", params.keyword);
  if (params.planId) query.set("planId", params.planId);
  const data = await request<{ items: MistakeItem[] }>(`/api/mistake/list?${query.toString()}`);
  return data.items;
}

export function createMistake(input: MistakeInput): Promise<MistakeItem> {
  return request("/api/mistake/create", { method: "POST", body: JSON.stringify(input) });
}

export function updateMistake(id: string, input: Partial<MistakeInput>): Promise<MistakeItem> {
  return request(`/api/mistake/update/${encodeURIComponent(id)}`, {
    method: "PUT",
    body: JSON.stringify(input),
  });
}

export function updateMistakeStatus(id: string, status: MistakeStatus): Promise<MistakeItem> {
  return request(`/api/mistake/status/${encodeURIComponent(id)}`, {
    method: "PUT",
    body: JSON.stringify({ status }),
  });
}

export function deleteMistake(id: string): Promise<{ message: string }> {
  return request(`/api/mistake/delete/${encodeURIComponent(id)}`, { method: "DELETE" });
}

// ---- 复习计划 ----

export type ReviewStatus = "pending" | "done";

export interface ReviewItem {
  id: string;
  planId: string | null;
  title: string;
  content: string;
  weakPoints: string | null;
  actionItems: string | null;
  reviewDate: string;
  status: ReviewStatus;
  createdAt: string;
  intervalDays: number;
  ease: number;
  reviewCount: number;
}

export interface ReviewInput {
  title: string;
  content: string;
  weakPoints?: string;
  actionItems?: string;
  planId?: string;
  reviewDate?: string;
}

export async function listReviews(status = "all"): Promise<ReviewItem[]> {
  const data = await request<{ items: ReviewItem[] }>(
    `/api/review/list?status=${encodeURIComponent(status)}`,
  );
  return data.items;
}

export function createReview(input: ReviewInput): Promise<ReviewItem> {
  return request("/api/review/create", { method: "POST", body: JSON.stringify(input) });
}

export function updateReviewStatus(id: string, status: ReviewStatus): Promise<ReviewItem> {
  return request(`/api/review/status/${encodeURIComponent(id)}`, {
    method: "PUT",
    body: JSON.stringify({ status }),
  });
}

export function deleteReview(id: string): Promise<{ message: string }> {
  return request(`/api/review/delete/${encodeURIComponent(id)}`, { method: "DELETE" });
}

/** 复习评分（SM-2 间隔重复）：again=忘了 / hard=困难 / good=记住 / easy=简单，返回按新日期排期的条目。 */
export type ReviewRating = "again" | "hard" | "good" | "easy";

export function rateReview(id: string, rating: ReviewRating): Promise<ReviewItem> {
  return request(`/api/review/rate/${encodeURIComponent(id)}`, {
    method: "POST",
    body: JSON.stringify({ rating }),
  });
}

// ---- 通用文本文件读写（会话导出 / 错题导入，需登录） ----

export function writeTextFile(path: string, content: string): Promise<{ message: string; path: string }> {
  return request("/api/files/write", { method: "POST", body: JSON.stringify({ path, content }) });
}

export async function readTextFile(path: string): Promise<string> {
  const data = await request<{ content: string }>("/api/files/read", {
    method: "POST",
    body: JSON.stringify({ path }),
  });
  return data.content;
}

// ---- 跨模块全局搜索 ----

export interface SearchResultItem {
  kind: "document" | "mistake" | "review" | "plan" | "task" | "message" | "chat";
  id: string;
  title: string;
  snippet: string;
  route: string;
}

export async function globalSearch(keyword: string): Promise<SearchResultItem[]> {
  const trimmed = keyword.trim();
  if (!trimmed) return [];
  const data = await request<{ keyword: string; items: SearchResultItem[] }>(
    `/api/search?q=${encodeURIComponent(trimmed)}`,
  );
  return data.items;
}

// ---- 开机自启 ----

export interface AutostartState {
  supported: boolean;
  enabled: boolean;
}

export function getAutostart(): Promise<AutostartState> {
  return request("/api/system/autostart");
}

export function setAutostart(enabled: boolean): Promise<AutostartState> {
  return request("/api/system/autostart", {
    method: "PUT",
    body: JSON.stringify({ enabled }),
  });
}

// ---- 数据总览 / 薄弱点操作 ----

export interface OverviewDay {
  date: string;
  minutes: number;
  checkedIn: boolean;
  completed: boolean;
}

export interface OverviewData {
  days: number;
  daily: OverviewDay[];
  streak: number;
  totals: {
    totalMinutes: number;
    totalCheckins: number;
    completedCheckins: number;
    openMistakes: number;
    pendingReviews: number;
  };
}

export function dataOverview(days = 30): Promise<OverviewData> {
  return request(`/api/data/overview?days=${days}`);
}

export function updateWeakPointStatus(
  id: string,
  status: "open" | "resolved" | "ignored",
): Promise<WeakPoint> {
  return request(`/api/weak-point/${encodeURIComponent(id)}/status`, {
    method: "PUT",
    body: JSON.stringify({ status }),
  });
}

// ---- AI ----

export function aiChatSend(
  content: string,
  knowledgePoint?: string,
  collectionId?: string,
): Promise<{ user: AiChatItem; assistant: AiChatItem; grounded: boolean }> {
  return request("/api/ai/chat/send", {
    method: "POST",
    body: JSON.stringify({
      content,
      knowledgePoint: knowledgePoint || undefined,
      collectionId: collectionId || undefined,
    }),
  });
}

export async function aiChatHistory(): Promise<AiChatItem[]> {
  const data = await request<{ items: AiChatItem[] }>("/api/ai/chat/history");
  return data.items;
}

/** 清空当前账号的 AI 答疑历史（服务端持久化记录一并删除）。 */
export function aiChatClearHistory(): Promise<{ ok: boolean }> {
  return request("/api/ai/chat/history", { method: "DELETE" });
}

export function createDiagnosis(input: {
  planId: string;
  startDate?: string;
  endDate?: string;
  weakPoints?: string;
}): Promise<DiagnosisItem> {
  return request("/api/ai/diagnosis/create", {
    method: "POST",
    body: JSON.stringify(input),
  });
}

export async function diagnosisHistory(): Promise<DiagnosisItem[]> {
  const data = await request<{ items: DiagnosisItem[] }>("/api/ai/diagnosis/history");
  return data.items;
}

export function diagnosisDetail(id: string): Promise<DiagnosisItem> {
  return request(`/api/ai/diagnosis/detail/${encodeURIComponent(id)}`);
}

export function deleteDiagnosis(id: string): Promise<{ message: string }> {
  return request(`/api/ai/diagnosis/delete/${encodeURIComponent(id)}`, { method: "DELETE" });
}