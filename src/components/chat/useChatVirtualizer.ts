import { useVirtualizer, type VirtualItem } from "@tanstack/react-virtual";
import { useCallback, type RefObject } from "react";
import type { ChatMessage } from "../../types/message";

/** 消息间距。放虚拟项 paddingBottom 而非 margin：measureElement 测不到 margin。 */
export const MSG_GAP = 36;

/** 测量前的高度估算（px）；越接近真实中位，首次测量替换时视觉跳动越小。 */
const ESTIMATE_SIZE = 200;

const OVERSCAN = 3;

export interface UseChatVirtualizerResult {
  virtualizer: ReturnType<typeof useVirtualizer<HTMLElement, HTMLElement>>;
  virtualItems: VirtualItem[];
  measureElement: (node: HTMLElement | null) => void;
  scrollToBottom: () => void;
}

/** 会话消息虚拟滚动。getItemKey 用消息 id，重试原地复用、增删不错位。 */
export function useChatVirtualizer(
  messages: ChatMessage[],
  scrollParentRef: RefObject<HTMLElement | null>,
): UseChatVirtualizerResult {
  const virtualizer = useVirtualizer<HTMLElement, HTMLElement>({
    count: messages.length,
    getScrollElement: () => scrollParentRef.current,
    estimateSize: () => ESTIMATE_SIZE,
    overscan: OVERSCAN,
    getItemKey: (index) => messages[index].id,
  });

  const scrollToBottom = useCallback(() => {
    if (messages.length === 0) return;
    // align: 'end' —— 最后一条的底边贴滚动视口底边。
    virtualizer.scrollToIndex(messages.length - 1, { align: "end" });
  }, [messages.length, virtualizer]);
  return {
    virtualizer,
    virtualItems: virtualizer.getVirtualItems(),
    measureElement: virtualizer.measureElement,
    scrollToBottom,
  };
}
