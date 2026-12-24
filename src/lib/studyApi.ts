/** 应用接口：本地账号、会话持久化、数据归档、开机自启与 AI 助手。 */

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

/** 注销账号：密码确认后删除该账号的全部数据与账号本身。 */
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

// ---- 通用文本文件写入（会话导出，需登录） ----

export function writeTextFile(path: string, content: string): Promise<{ message: string; path: string }> {
  return request("/api/files/write", { method: "POST", body: JSON.stringify({ path, content }) });
}

// ---- 跨模块全局搜索 ----

export interface SearchResultItem {
  kind: "document" | "chat";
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
