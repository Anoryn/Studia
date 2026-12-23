import { ActionIcon, Group, Select, Tooltip } from "@mantine/core";
import { IconBooks, IconSettings } from "@tabler/icons-react";
import { useEffect, useState } from "react";
import { useSessionCollectionScope } from "../../hooks/useSessionCollectionScope";
import { ALL_COLLECTIONS, useCollectionStore } from "../../stores/collectionStore";
import CollectionManager from "./CollectionManager";

/** 集合选择器：只在用得着检索范围的页面（对话 / 知识库 / 答疑）内出现。 */
export default function CollectionSelect() {
  const collections = useCollectionStore((state) => state.collections);
  const selectedId = useCollectionStore((state) => state.selectedId);
  const select = useCollectionStore((state) => state.select);
  const load = useCollectionStore((state) => state.load);
  const [managerOpen, setManagerOpen] = useState(false);
  const scope = useSessionCollectionScope();
  const mixed = scope.kind === "mixed";

  useEffect(() => {
    void load();
  }, [load]);

  // 只有单个集合时选择器不渲染，但仍把选中值落到该集合：知识库页据此可直接按集合批量删除。
  useEffect(() => {
    if (collections.length === 1 && selectedId !== collections[0].id) {
      select(collections[0].id);
    }
  }, [collections, selectedId, select]);

  // 只有一个集合（默认集合）时集合切换没有任何意义：直接不渲染，知识库页保持干净。
  // 当存在 2 个及以上集合（通过接口或后续入口创建）时自动出现。
  if (collections.length <= 1) return null;

  const data = [
    { value: ALL_COLLECTIONS, label: "全部集合" },
    ...collections.map((item) => ({
      value: item.id,
      label: `${item.name}（${item.chunk_count}）`,
    })),
  ];

  const value = data.some((option) => option.value === selectedId) ? selectedId : ALL_COLLECTIONS;

  return (
    <Group gap={2} wrap="nowrap">
      <Select
        data-tour="collection-select"
        aria-label="选择集合"
        size="xs"
        w={148}
        data={data}
        value={value}
        allowDeselect={false}
        leftSection={<IconBooks size={13} stroke={1.8} />}
        leftSectionWidth={26}
        onChange={(next) => select(next ?? ALL_COLLECTIONS)}
        comboboxProps={{ withinPortal: true, width: 220 }}
        styles={{ input: { height: 30 } }}
      />
      {mixed && (
        <Tooltip label="本会话包含多个集合的消息，顶栏保持当前选择" multiline w={220}>
          <span style={{ color: "var(--warn)", display: "inline-flex", lineHeight: 0 }}>!</span>
        </Tooltip>
      )}
      <Tooltip label="管理集合">
        <ActionIcon
          variant="subtle"
          size={28}
          radius={8}
          aria-label="管理集合"
          onClick={() => setManagerOpen(true)}
          style={{ color: "var(--ink-2)" }}
        >
          <IconSettings size={15} stroke={1.8} />
        </ActionIcon>
      </Tooltip>
      <CollectionManager opened={managerOpen} onClose={() => setManagerOpen(false)} />
    </Group>
  );
}