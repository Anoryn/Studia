import {
  ActionIcon,
  Alert,
  Button,
  Divider,
  Group,
  Modal,
  Stack,
  Text,
  Tooltip,
} from "@mantine/core";
import { IconAlertCircle, IconTrash } from "@tabler/icons-react";
import { useEffect, useState } from "react";
import { useCollectionStore } from "../../stores/collectionStore";
import type { CollectionInfo } from "../../types/collection";

export interface CollectionManagerProps {
  opened: boolean;
  onClose: () => void;
}

/** 集合管理：列出全部 + 删除（级联删 chunk）。default 不提供删除入口。 */
export default function CollectionManager({
  opened,
  onClose,
}: CollectionManagerProps) {
  const collections = useCollectionStore((state) => state.collections);
  const load = useCollectionStore((state) => state.load);
  const remove = useCollectionStore((state) => state.remove);

  const [pending, setPending] = useState<CollectionInfo | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  // 打开时刷新一次：摄入可能刚创建了新集合。
  useEffect(() => {
    if (opened) void load();
  }, [opened, load]);

  const closeConfirm = () => {
    if (deleting) return; // 请求在飞，先别关
    setPending(null);
    setError(null);
  };

  const confirm = async () => {
    if (pending === null) return;
    setDeleting(true);
    setError(null);
    try {
      await remove(pending.id);
      setPending(null);
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setDeleting(false);
    }
  };

  return (
    <>
      <Modal opened={opened} onClose={onClose} title="集合管理" size="md" centered>
        <Stack gap="xs">
          <Text size="12px" c="var(--text-3)">
            集合由文档摄入隐式创建；删除集合会连同其下所有片段一起删除，不可恢复。
          </Text>

          {collections.length === 0 && (
            <Text size="13px" c="var(--text-3)" py="md" ta="center">
              还没有任何集合
            </Text>
          )}

          {collections.map((item) => (
            <Stack key={item.id} gap={0}>
              <Group justify="space-between" wrap="nowrap" py={6}>
                <Stack gap={2} style={{ minWidth: 0 }}>
                  <Text size="13px" fw={600} style={{ wordBreak: "break-all" }}>
                    {item.name}
                  </Text>
                  <Text size="11px" c="var(--text-3)">
                    {item.source_count} 个文档 · {item.chunk_count} 个片段
                  </Text>
                </Stack>

                {item.id !== "default" && (
                  <Tooltip label="删除集合" withArrow position="left">
                    <ActionIcon
                      variant="subtle"
                      color="red"
                      size={26}
                      radius={6}
                      aria-label={`删除集合 ${item.id}`}
                      onClick={() => {
                        setError(null);
                        setPending(item);
                      }}
                    >
                      <IconTrash size={15} stroke={1.8} />
                    </ActionIcon>
                  </Tooltip>
                )}
              </Group>
              <Divider />
            </Stack>
          ))}
        </Stack>
      </Modal>

      <Modal
        opened={pending !== null}
        onClose={closeConfirm}
        title="删除集合"
        size="sm"
        centered
      >
        <Stack gap="sm">
          <Text size="13px">
            将删除集合 <b>{pending?.id}</b> 下的 {pending?.source_count ?? 0}{" "}
            个文档 / {pending?.chunk_count ?? 0} 个 chunk，不可恢复。确认？
          </Text>

          {error !== null && (
            <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />}>
              <Text size="12px" style={{ wordBreak: "break-all" }}>
                {error}
              </Text>
            </Alert>
          )}

          <Group justify="flex-end" gap="xs">
            <Button variant="default" size="compact-sm" onClick={closeConfirm}>
              取消
            </Button>
            <Button
              color="red"
              size="compact-sm"
              loading={deleting}
              onClick={() => void confirm()}
            >
              确认删除
            </Button>
          </Group>
        </Stack>
      </Modal>
    </>
  );
}
