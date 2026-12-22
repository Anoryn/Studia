import { Button, Drawer, Loader } from "@mantine/core";
import { IconRefresh } from "@tabler/icons-react";
import { useEffect, useState } from "react";
import { fetchChunk, type ChunkDetail } from "../../lib/api";
import { splitHighlight } from "../../lib/highlight";

export interface ChunkDrawerProps {
  chunkId: string | null;
  /** 触发本次打开的那条引用片段文本；用于在原文中高亮对应位置。 */
  highlight?: string | null;
  onClose: () => void;
}

type LoadState =
  | { status: "loading" }
  | { status: "success"; chunk: ChunkDetail }
  | { status: "error"; message: string };

/** 引用原文抽屉：右侧滑出，展示来源与片段全文。 */
export default function ChunkDrawer({ chunkId, highlight, onClose }: ChunkDrawerProps) {
  const [state, setState] = useState<LoadState>({ status: "loading" });

  useEffect(() => {
    if (chunkId === null) return;
    let cancelled = false;
    setState({ status: "loading" });

    fetchChunk(chunkId)
      .then((chunk) => {
        if (!cancelled) setState({ status: "success", chunk });
      })
      .catch((error) => {
        if (!cancelled)
          setState({
            status: "error",
            message: error instanceof Error ? error.message : String(error),
          });
      });

    return () => {
      cancelled = true;
    };
  }, [chunkId]);

  const retry = () => {
    if (chunkId === null) return;
    setState({ status: "loading" });
    fetchChunk(chunkId)
      .then((chunk) => setState({ status: "success", chunk }))
      .catch((error) =>
        setState({
          status: "error",
          message: error instanceof Error ? error.message : String(error),
        }),
      );
  };

  return (
    <Drawer
      opened={chunkId !== null}
      onClose={onClose}
      position="right"
      size={480}
      padding="lg"
      title={
        <span style={{ fontSize: 14, fontWeight: 600 }}>
          {state.status === "success"
            ? state.chunk.chunk_path || state.chunk.source
            : "引用原文"}
        </span>
      }
      styles={{
        content: { backgroundColor: "var(--surface)" },
        header: { backgroundColor: "var(--surface)", borderBottom: "1px solid var(--line)" },
      }}
    >
      {state.status === "loading" && (
        <div style={{ display: "grid", placeItems: "center", padding: 60 }}>
          <Loader size="sm" />
        </div>
      )}

      {state.status === "error" && (
        <div style={{ display: "flex", flexDirection: "column", alignItems: "center", gap: 10, paddingTop: 60 }}>
          <div style={{ color: "var(--danger)", fontSize: 13.5, textAlign: "center" }}>{state.message}</div>
          <Button
            variant="light"
            color="red"
            size="compact-xs"
            leftSection={<IconRefresh size={13} stroke={2} />}
            onClick={retry}
          >
            重试
          </Button>
        </div>
      )}

      {state.status === "success" && (() => {
        const parts = splitHighlight(state.chunk.text, highlight);
        return (
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <div className="ls-muted">
            来源：{state.chunk.source}
            {parts.hit !== "" && " · 已高亮引用片段"}
          </div>
          <div
            style={{
              fontSize: 14,
              lineHeight: 1.85,
              color: "var(--ink)",
              whiteSpace: "pre-wrap",
              background: "var(--surface-2)",
              border: "1px solid var(--line)",
              borderRadius: 10,
              padding: "14px 16px",
            }}
          >
            {parts.before}
            {parts.hit !== "" && <mark className="ls-hl">{parts.hit}</mark>}
            {parts.after}
          </div>
        </div>
        );
      })()}
    </Drawer>
  );
}