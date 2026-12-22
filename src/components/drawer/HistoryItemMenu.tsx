import { ActionIcon, Button, Menu, Modal, TextInput } from "@mantine/core";
import { IconDots, IconPencil, IconPin, IconTrash } from "@tabler/icons-react";
import { useState } from "react";

export interface HistoryItemMenuProps {
  title: string;
  pinned: boolean;
  onRename: (title: string) => void;
  onTogglePin: () => void;
  onDelete: () => void;
}

/** 会话右侧的「…」菜单：hover 淡入；重命名走小 Modal。 */
export default function HistoryItemMenu({
  title,
  pinned,
  onRename,
  onTogglePin,
  onDelete,
}: HistoryItemMenuProps) {
  const [opened, setOpened] = useState(false);
  const [renaming, setRenaming] = useState(false);
  const [draft, setDraft] = useState(title);

  const openRename = () => {
    setDraft(title);
    setRenaming(true);
  };

  const submitRename = () => {
    onRename(draft);
    setRenaming(false);
  };

  return (
    <>
      <Menu opened={opened} onChange={setOpened} position="bottom-end" width={148}>
        <Menu.Target>
          <ActionIcon
            className="hi-more"
            data-open={opened ? "true" : "false"}
            size={24}
            radius={6}
            aria-label={`${title} 更多操作`}
          >
            <IconDots size={14} stroke={2} />
          </ActionIcon>
        </Menu.Target>

        <Menu.Dropdown>
          <Menu.Item leftSection={<IconPencil size={14} />} onClick={openRename}>
            重命名
          </Menu.Item>
          <Menu.Item leftSection={<IconPin size={14} />} onClick={onTogglePin}>
            {pinned ? "取消置顶" : "置顶"}
          </Menu.Item>
          <Menu.Divider />
          <Menu.Item color="red" leftSection={<IconTrash size={14} />} onClick={onDelete}>
            删除
          </Menu.Item>
        </Menu.Dropdown>
      </Menu>

      <Modal opened={renaming} onClose={() => setRenaming(false)} title="重命名会话" size="xs" zIndex={400}>
        <TextInput
          data-autofocus
          label="会话标题"
          value={draft}
          onChange={(event) => setDraft(event.currentTarget.value)}
          onKeyDown={(event) => {
            if (event.key === "Enter") {
              event.preventDefault();
              submitRename();
            }
          }}
        />
        <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 16 }}>
          <Button variant="default" size="xs" onClick={() => setRenaming(false)}>
            取消
          </Button>
          <Button size="xs" onClick={submitRename}>
            确定
          </Button>
        </div>
      </Modal>
    </>
  );
}