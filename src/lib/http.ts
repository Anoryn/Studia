/** 通用 HTTP 客户端：统一错误文案与 Bearer 令牌注入（需登录的应用接口使用）。 */

import { API_BASE } from "./api";

const TOKEN_KEY = "studia:auth";

export class ApiError extends Error {
  status: number;

  constructor(message: string, status: number) {
    super(message);
    this.name = "ApiError";
    this.status = status;
  }
}

let authToken: string | null = null;

try {
  authToken = localStorage.getItem(TOKEN_KEY);
} catch {
  authToken = null;
}

export function getAuthToken(): string | null {
  return authToken;
}

export function setAuthToken(token: string | null): void {
  authToken = token;
  try {
    if (token) localStorage.setItem(TOKEN_KEY, token);
    else localStorage.removeItem(TOKEN_KEY);
  } catch {
    // 浏览器隐私模式下 localStorage 可能不可用，仅保留内存态。
  }
}

function describeError(error: unknown): string {
  if (error instanceof Error) {
    if (error instanceof TypeError) {
      return `无法连接后端 ${API_BASE}（请确认 Studia 后端服务已启动）`;
    }
    return error.message || error.name;
  }
  return String(error);
}

/** `authenticated=false` 时即便本地有 token 也不携带（登录 / 注册接口）。 */
export async function request<T>(
  path: string,
  options: RequestInit & { authenticated?: boolean } = {},
): Promise<T> {
  const { authenticated = true, ...init } = options;
  const headers: Record<string, string> = {
    ...(init.body !== undefined ? { "Content-Type": "application/json" } : {}),
    ...((init.headers as Record<string, string> | undefined) ?? {}),
  };
  if (authenticated && authToken) {
    headers.Authorization = `Bearer ${authToken}`;
  }

  let response: Response;
  try {
    response = await fetch(`${API_BASE}${path}`, { ...init, headers });
  } catch (error) {
    throw new ApiError(describeError(error), 0);
  }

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
      // 忽略错误体读取失败，保留状态码文案。
    }
    throw new ApiError(message, response.status);
  }

  if (response.status === 204) return undefined as T;
  return (await response.json()) as T;
}