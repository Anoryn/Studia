import { Alert, Button, Checkbox, Modal, Text } from "@mantine/core";
import { IconAlertCircle, IconAlertTriangle } from "@tabler/icons-react";
import { useState } from "react";
import { deleteDocument } from "../../lib/api";
import type { DocumentItem } from "../../types/document";
import DocumentRow from "./DocumentRow";

export interface DocumentListProps {
  documents: DocumentItem[];
  selected: Set<string>;
  onToggleSelected: (source: string, checked: boolean) => void;
  onToggleAllVisible: (checked: boolean) => void;
  busy: boolean;
  collectionParam?: string;
  collectionLabel: string;
  onDeleted: () => void;
}

/** 知识库文档表格 + 单条删除确认。 */
export default function DocumentList({
  documents,
  selected,
  onToggleSelected,
  onToggleAllVisible,
  busy,
  collectionParam,
  collectionLabel,
  onDeleted,
}: DocumentListProps) {
  const [pending, setPending] = useState<DocumentItem | null>(null);
  const [deleting, setDeleting] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const scoped = collectionParam !== undefined;
  const visibleSelected = documents.filter((item) => selected.has(item.source)).length;
  const allChecked = documents.length > 0 && visibleSelected === documents.length;
  const indeterminate = visibleSelected > 0 && !allChecked;

  const openConfirm = (document: DocumentItem) => {
    setError(null);
    setPending(document);
  };

  const closeConfirm = () => {
    if (deleting) return;
    setPending(null);
    setError(null);
  };

  const confirm = async () => {
    if (pending === null) return;
    setDeleting(true);
    setError(null);
    try {
      await deleteDocument(pending.source, collectionParam);
      setPending(null);
      onDeleted();
    } catch (caught) {
      setError(caught instanceof Error ? caught.message : String(caught));
    } finally {
      setDeleting(false);
    }
  };

  const pendingChunks = pending?.chunk_count ?? 0;
  const pendingCollections = pending?.collection_count ?? 1;

  return (
    <>
      <div className="ls-card" style={{ overflow: "hidden" }}>
        <table className="ls-doc-table">
          <thead>
            <tr>
              <th style={{ width: 42, paddingRight: 0 }}>
                <Checkbox
                  size="xs"
                  radius={4}
                  checked={allChecked}
                  indeterminate={indeterminate}
                  disabled={busy || documents.length === 0}
                  aria-label="全选文档"
                  onChange={(event) => onToggleAllVisible(event.currentTarget.checked)}
                />
              </th>
              <th>文档</th>
              <th className="col-num" style={{ width: 110 }}>
                片段数
              </th>
              <th style={{ width: 64, textAlign: "right" }}>操作</th>
            </tr>
          </thead>
          <tbody>
            {documents.map((document) => (
              <DocumentRow
                key={document.source}
                document={document}
                selected={selected.has(document.source)}
                disabled={busy}
                deleting={deleting && pending?.source === document.source}
                onToggleSelected={onToggleSelected}
                onRequestDelete={openConfirm}
              />
            ))}
          </tbody>
        </table>
      </div>

      <Modal
        opened={pending !== null}
        onClose={closeConfirm}
        title="删除文档"
        size="sm"
        zIndex={400}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          {scoped ? (
            <>
              <Text size="sm">
                将删除集合 <b>{collectionLabel}</b> 下的 <b>{pending?.source}</b>（{pendingChunks} 个片段），不可恢复。
              </Text>
              <Text size="xs" c="dimmed">
                其它集合中的同名文档不受影响。
              </Text>
            </>
          ) : (
            <>
              <Text size="sm">
                将删除 <b>{pending?.source}</b>（{pendingChunks} 个片段），不可恢复。
              </Text>
              {pendingCollections > 1 && (
                <Alert color="yellow" variant="light" icon={<IconAlertTriangle size={16} />}>
                  该文档同时存在于 {pendingCollections} 个集合，将被全部删除。
                </Alert>
              )}
            </>
          )}

          {error !== null && (
            <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />} title="删除失败">
              {error}
            </Alert>
          )}

          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 4 }}>
            <Button variant="default" size="sm" disabled={deleting} onClick={closeConfirm}>
              取消
            </Button>
            <Button color="red" size="sm" loading={deleting} onClick={() => void confirm()}>
              删除
            </Button>
          </div>
        </div>
      </Modal>
    </>
  );
}