import { useEffect, useRef } from "react";
import type { QaTurn } from "../../lib/qaHistory";

export interface QaHistoryRailProps {
  turns: readonly QaTurn[];
  activeId: string | null;
  onSelect: (id: string) => void;
}

/**
 * 智能答疑右侧的页内导航。折叠态只是一列小横线，悬停或键盘聚焦时在左侧展开本页提问面板。
 * 没有任何提问时由父组件不渲染整个导航，不占用正文宽度。
 */
export default function QaHistoryRail({ turns, activeId, onSelect }: QaHistoryRailProps) {
  const linesRef = useRef<HTMLElement>(null);
  const listRef = useRef<HTMLOListElement>(null);

  // 提问较多时轨道与面板列表都可滚动：高亮项变化后把它带回各自的可视范围。
  useEffect(() => {
    const lines = linesRef.current;
    const activeTick = lines?.querySelector<HTMLElement>(".ls-qa-history-tick[aria-current]");
    if (!lines || !activeTick) return;
    const reduceMotion = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    const reveal = (container: HTMLElement, item: HTMLElement) => {
      const viewport = container.getBoundingClientRect();
      const rect = item.getBoundingClientRect();
      if (rect.top >= viewport.top && rect.bottom <= viewport.bottom) return;
      const top =
        container.scrollTop + rect.top - viewport.top - (container.clientHeight - rect.height) / 2;
      container.scrollTo({ top, behavior: reduceMotion ? "auto" : "smooth" });
    };
    reveal(lines, activeTick);
    const list = listRef.current;
    const activeItem = list?.querySelector<HTMLElement>(".ls-qa-history-item[aria-current]");
    if (list && activeItem) reveal(list, activeItem);
  }, [activeId]);

  if (turns.length === 0) return null;

  return (
    <aside className="ls-qa-history" aria-label="本页提问导航">
      <nav ref={linesRef} className="ls-qa-history-lines" aria-label="跳转到本页的提问">
        {turns.map((turn) => {
          const active = turn.id === activeId;
          return (
            <button
              key={turn.id}
              type="button"
              className="ls-qa-history-tick"
              data-active={active ? "true" : undefined}
              aria-label={`第 ${turn.order} 个提问：${turn.excerpt}`}
              aria-current={active ? "location" : undefined}
              onClick={() => onSelect(turn.id)}
            >
              <span aria-hidden="true" />
            </button>
          );
        })}
      </nav>

      <div className="ls-qa-history-panel" role="region" aria-label="本页提问记录">
        <div className="ls-qa-history-head">
          <span className="ls-qa-history-title">本页提问</span>
          <span className="ls-qa-history-count">{turns.length} 条</span>
        </div>
        <ol ref={listRef} className="ls-qa-history-list">
          {turns.map((turn) => {
            const active = turn.id === activeId;
            return (
              <li key={turn.id}>
                <button
                  type="button"
                  className="ls-qa-history-item"
                  data-active={active ? "true" : undefined}
                  aria-current={active ? "location" : undefined}
                  title={turn.question}
                  onClick={() => onSelect(turn.id)}
                >
                  <span className="ls-qa-history-order" aria-hidden="true">
                    {turn.order}
                  </span>
                  <span className="ls-qa-history-text">{turn.excerpt}</span>
                </button>
              </li>
            );
          })}
        </ol>
      </div>
    </aside>
  );
}
