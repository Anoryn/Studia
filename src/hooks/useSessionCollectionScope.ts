import { useMemo } from "react";
import { useHistoryStore } from "../stores/historyStore";
import type { ChatMessage } from "../types/message";
import { sessionCollectionScope, type SessionCollectionScope } from "../types/session";

/** 空数组常量化：zustand 选择器每次返回新引用会触发无限重渲染。 */
const EMPTY: ChatMessage[] = [];

/** 当前会话集合归属（empty/single/mixed）。useMemo 返回稳定对象，避免 zustand 警告。 */
export function useSessionCollectionScope(): SessionCollectionScope {
  const messages = useHistoryStore(
    (state) =>
      state.sessions.find((session) => session.id === state.currentSessionId)
        ?.messages ?? EMPTY,
  );

  return useMemo(() => sessionCollectionScope(messages), [messages]);
}
