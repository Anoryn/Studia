import {
  Alert,
  Badge,
  Button,
  Card,
  Center,
  Divider,
  Group,
  Loader,
  SimpleGrid,
  Stack,
  Text,
} from "@mantine/core";
import { useEffect, useRef, useState } from "react";
import { debugRetrieve } from "../../lib/api";
import { collectionScopeLabel } from "../../types/collection";
import type { DebugChunkItem, DebugRetrieveResponse } from "../../types/debug";

export interface DebugPanelProps {
  query: string;
  /**
   * 本次检索的范围，来自**该条消息**的 `collectionId`（不是顶栏当前选择）。
   * `null` = 全库（请求不带 `collection_id`）。
   *
   * 面板不再读 `collectionStore`：历史消息必须展示它自己当时的召回范围，
   * 否则切集合后复看旧消息会看到与答案不符的结果。
   */
  collectionId: string | null;
  onOpenChunk: (chunkId: string) => void;
}

type LoadState =
  | { status: "loading" }
  | { status: "success"; data: DebugRetrieveResponse }
  | { status: "error"; message: string };

/** 一列的渲染规格。四列顺序与标题固定，不要按分数重排任何一列。 */
interface ColumnSpec {
  key: "vector" | "bm25" | "fused" | "reranked";
  title: string;
  pick: (item: DebugChunkItem) => number | undefined;
  format: (value: number) => string;
  /** 染色。`top` 为该列同一次请求内的最高分；只有重排列使用它。 */
  color: (value: number, top: number) => string;
  /** 分数 Badge 的原生提示文案（可选）。 */
  tooltip?: (value: number, top: number) => string;
}

/** 重排染色阈值：与同请求 top1 的 logit 间隔（相对值），而非绝对分值。 */
const RERANK_GREEN_GAP = 1.5;
const RERANK_YELLOW_GAP = 3.0;

function rerankGap(value: number, top: number): number {
  return top - value;
}

function rerankColor(value: number, top: number): string {
  const gap = rerankGap(value, top);
  if (gap <= RERANK_GREEN_GAP) return "green";
  if (gap <= RERANK_YELLOW_GAP) return "yellow";
  return "gray";
}

function rerankTooltip(value: number, top: number): string {
  const gap = rerankGap(value, top);
  const level =
    gap <= RERANK_GREEN_GAP ? "高置信" : gap <= RERANK_YELLOW_GAP ? "中置信" : "低置信";
  return `距最佳候选 ${gap.toFixed(2)}（${level}）`;
}

/** 四列配置（顺序即展示顺序）。vector 是 L2 距离（升序）；bm25/fused 不染色；rerank 染色。 */
const COLUMNS: ColumnSpec[] = [
  {
    key: "vector",
    title: "向量召回（L2 距离 ↓）",
    pick: (item) => item.score,
    format: (value) => value.toFixed(2),
    color: () => "gray",
  },
  {
    key: "bm25",
    title: "BM25 召回",
    pick: (item) => item.score,
    format: (value) => value.toFixed(2),
    color: () => "gray",
  },
  {
    key: "fused",
    title: "RRF 融合",
    pick: (item) => item.rrf_score ?? item.score,
    format: (value) => value.toFixed(4),
    color: () => "gray",
  },
  {
    key: "reranked",
    title: "重排（最终引用）",
    pick: (item) => item.rerank_score ?? item.score,
    format: (value) => value.toFixed(3),
    color: rerankColor,
    tooltip: rerankTooltip,
  },
];

/** 同一次请求内 `reranked` 的最高分；空列表或全为非法值时返回 `null`。 */
function topRerankScore(items: DebugChunkItem[]): number | null {
  return items.reduce<number | null>((max, item) => {
    const value = item.rerank_score ?? item.score;
    if (typeof value !== "number" || Number.isNaN(value)) return max;
    return max === null || value > max ? value : max;
  }, null);
}

/** 检索调试面板。首次展开时挂载请求；缓存 Promise 去重，StrictMode 下共享同一请求。 */
export default function DebugPanel({
  query,
  collectionId,
  onOpenChunk,
}: DebugPanelProps) {
  const [state, setState] = useState<LoadState>({ status: "loading" });
  const requestRef = useRef<{
    key: string;
    promise: Promise<DebugRetrieveResponse>;
  } | null>(null);
  const [reloadKey, setReloadKey] = useState(0);

  useEffect(() => {
    let active = true;

    // 缓存键含集合：同一 query 在不同集合下是两次不同的检索，不能复用 Promise。
    const key = JSON.stringify([collectionId, query]);
    if (requestRef.current === null || requestRef.current.key !== key) {
      requestRef.current = {
        key,
        promise: debugRetrieve(query, collectionId ?? undefined),
      };
    }
    const { promise } = requestRef.current;

    setState({ status: "loading" });
    promise.then(
      (data) => {
        if (active) setState({ status: "success", data });
      },
      (error: unknown) => {
        if (!active) return;
        setState({
          status: "error",
          message: error instanceof Error ? error.message : String(error),
        });
      },
    );

    return () => {
      active = false;
    };
  }, [query, collectionId, reloadKey]);

  if (state.status === "loading") {
    return (
      <Center py="md">
        <Stack gap={6} align="center">
          <Loader size="sm" />
          <Text size="xs" c="dimmed">
            正在检索（约 2~3s）
          </Text>
        </Stack>
      </Center>
    );
  }

  if (state.status === "error") {
    return (
      <Alert color="red" title="检索调试加载失败">
        <Stack gap="xs" align="flex-start">
          <Text size="xs">{state.message}</Text>
          <Button
            variant="light"
            color="red"
            size="compact-xs"
            onClick={() => {
              requestRef.current = null;
              setReloadKey((key) => key + 1);
            }}
          >
            重试
          </Button>
        </Stack>
      </Alert>
    );
  }

  const { data } = state;
  // 相对染色的基准：本次请求重排列的最高分（同一 query 内可比）。
  const rerankTop = topRerankScore(data.reranked);

  return (
    <Stack gap="xs">
      <SimpleGrid cols={{ base: 2, md: 4 }} spacing="xs">
        {COLUMNS.map((column) => (
          <Stack key={column.key} gap={4}>
            <Text size="xs" c="dimmed" fw={600}>
              {column.title}
            </Text>
            {data[column.key].length === 0 ? (
              <Text size="xs" c="dimmed">
                无结果
              </Text>
            ) : (
              data[column.key].map((item) => {
                const value = column.pick(item);
                // 非重排列没有列内基准，`top` 传自身即可（它们的 color 恒为 gray）。
                const top =
                  column.key === "reranked" && rerankTop !== null
                    ? rerankTop
                    : value;
                const color =
                  value === undefined || top === undefined
                    ? "gray"
                    : column.color(value, top);
                const tooltip =
                  value === undefined || top === undefined
                    ? undefined
                    : column.tooltip?.(value, top);
                const scoreText =
                  value === undefined ? "—" : column.format(value);

                return (
                  <Card
                    key={item.chunk_id}
                    withBorder
                    padding={6}
                    style={{ cursor: "pointer" }}
                    onClick={() => onOpenChunk(item.chunk_id)}
                  >
                    <Text size="xs" lineClamp={2}>
                      {item.preview}
                    </Text>
                    <Group justify="space-between" mt={2} wrap="nowrap">
                      <Text size="10px" c="dimmed" lineClamp={1}>
                        {item.chunk_path}
                      </Text>
                      <Badge
                        size="xs"
                        variant="light"
                        color={color}
                        title={tooltip}
                      >
                        {scoreText}
                      </Badge>
                    </Group>
                  </Card>
                );
              })
            )}
          </Stack>
        ))}
      </SimpleGrid>

      <Divider my="xs" />

      <Group gap="xs">
        <Text size="xs" c="dimmed">
          本次参数（只读）:
        </Text>
        <Badge size="xs" variant="outline">
          RRF k={data.params.rrf_k}
        </Badge>
        <Badge size="xs" variant="outline">
          召回 top {data.params.recall_top_k}
        </Badge>
        <Badge size="xs" variant="outline">
          重排 top {data.params.rerank_top_n}
        </Badge>
        <Badge size="xs" variant="outline">
          向量/BM25 权重 {data.params.vector_weight}/{data.params.bm25_weight}
          （等权）
        </Badge>
        <Badge
          size="xs"
          variant="light"
          color={collectionId === null ? "gray" : "brand"}
          title="本次检索的召回范围（取自这条消息发起时的集合选择，不随顶栏变化）"
        >
          {collectionScopeLabel(collectionId)}
        </Badge>
      </Group>
    </Stack>
  );
}
