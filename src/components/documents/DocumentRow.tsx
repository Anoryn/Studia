import { ActionIcon, Checkbox, Tooltip } from "@mantine/core";
import { IconFileText, IconTrash } from "@tabler/icons-react";
import type { DocumentItem } from "../../types/document";

export interface DocumentRowProps {
  document: DocumentItem;
  deleting: boolean;
  selected: boolean;
  disabled: boolean;
  onToggleSelected: (source: string, checked: boolean) => void;
  onRequestDelete: (document: DocumentItem) => void;
}

/** 知识库表格的单行。纯展示，不持有状态。 */
export default function DocumentRow({
  document,
  deleting,
  selected,
  disabled,
  onToggleSelected,
  onRequestDelete,
}: DocumentRowProps) {
  return (
    <tr>
      <td style={{ width: 42, paddingRight: 0 }}>
        <Checkbox
          size="xs"
          radius={4}
          checked={selected}
          disabled={disabled}
          aria-label={`选择 ${document.source}`}
          onChange={(event) => onToggleSelected(document.source, event.currentTarget.checked)}
        />
      </td>
      <td>
        <span className="ls-doc-name">
          <IconFileText size={16} stroke={1.7} />
          {document.source}
        </span>
      </td>
      <td className="col-num" style={{ width: 110, color: "var(--ink-2)" }}>
        {document.chunk_count}
      </td>
      <td style={{ width: 64, textAlign: "right" }}>
        <Tooltip label="删除该文档" position="left">
          <ActionIcon
            variant="subtle"
            color="red"
            size={28}
            radius={8}
            loading={deleting}
            disabled={disabled}
            aria-label={`删除 ${document.source}`}
            onClick={() => onRequestDelete(document)}
          >
            <IconTrash size={15} stroke={1.8} />
          </ActionIcon>
        </Tooltip>
      </td>
    </tr>
  );
}