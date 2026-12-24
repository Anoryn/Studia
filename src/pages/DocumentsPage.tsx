import { Alert, Button, Modal, Progress, TextInput } from "@mantine/core";
import {
  IconAlertCircle,
  IconAlertTriangle,
  IconCircleCheck,
  IconFileSearch,
  IconPlayerStop,
  IconSearch,
  IconTrash,
} from "@tabler/icons-react";
import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useSearchParams } from "react-router-dom";
import CollectionSelect from "../components/collections/CollectionSelect";
import DocumentList from "../components/documents/DocumentList";
import DropZone from "../components/documents/DropZone";
import PageShell from "../components/PageShell";
import { SkeletonRows } from "../components/Skeleton";
import {
  cancelIngestJob,
  deleteDocument,
  getIngestJob,
  listDocuments,
  startIngestJob,
} from "../lib/api";
import {
  ALL_COLLECTIONS,
  findSelectedCollection,
  useCollectionStore,
} from "../stores/collectionStore";
import type { DocumentItem, FailedFile, IngestJobView } from "../types/document";

type ListState =
  | { status: "loading" }
  | { status: "success"; documents: DocumentItem[] }
  | { status: "error"; message: string };

interface Notice {
  kind: "success" | "error";
  message: string;
}

function baseName(path: string): string {
  const parts = path.split(/[\\/]/).filter((part) => part.length > 0);
  return parts.length > 0 ? parts[parts.length - 1] : path;
}

/** 把后端 failed_files.source 映射回本次导入的原始路径（目录导入时为相对目录路径）。 */
function resolveFailedPath(path: string, source: string, view: IngestJobView): string {
  const isDirectory = view.source.endsWith("/") || view.total_files > 1;
  if (!isDirectory) return path;
  const sep = path.includes("\\") ? "\\" : "/";
  return `${path.replace(/[\\/]+$/, "")}${sep}${source.split("/").join(sep)}`;
}

function describe(error: unknown): string {
  return error instanceof Error ? error.message : String(error);
}

/** 知识库页面。集合选择决定请求范围，搜索只影响可见行（不过滤选中集）。 */
export default function DocumentsPage() {
  const [searchParams, setSearchParams] = useSearchParams();
  const requestedSource = searchParams.get("source");
  const autoUpload = searchParams.get("upload") === "1";
  const selectedId = useCollectionStore((state) => state.selectedId);
  const collections = useCollectionStore((state) => state.collections);
  const loadCollections = useCollectionStore((state) => state.load);

  const collectionParam = selectedId === ALL_COLLECTIONS ? undefined : selectedId;
  const scopeLabel =
    collectionParam === undefined
      ? "全部集合"
      : (findSelectedCollection(collections, selectedId)?.name ?? selectedId);
  const hasMultipleCollections = collections.length > 1;
  const ingestTargetLabel = !hasMultipleCollections
    ? undefined
    : collectionParam === undefined
      ? "默认"
      : scopeLabel;

  const [list, setList] = useState<ListState>({ status: "loading" });
  const [job, setJob] = useState<IngestJobView | null>(null);
  const [lastPaths, setLastPaths] = useState<string[]>([]);
  const runRef = useRef(0);
  const [notice, setNotice] = useState<Notice | null>(null);
  const [failedFiles, setFailedFiles] = useState<FailedFile[]>([]);

  const jobActive = job !== null && (job.status === "running" || job.status === "cancelling");
  const busyLabel = jobActive
    ? (job?.current_file ?? (lastPaths.length > 0 ? baseName(lastPaths[0]) : "处理中"))
    : null;

  const [query, setQuery] = useState("");
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [batchOpen, setBatchOpen] = useState(false);
  const [batchRunning, setBatchRunning] = useState(false);
  const [batchFailures, setBatchFailures] = useState<{ source: string; error: string }[]>([]);

  useEffect(() => {
    setQuery(requestedSource ?? "");
  }, [requestedSource]);

  const documents = list.status === "success" ? list.documents : [];

  const filtered = useMemo(() => {
    const keyword = query.trim().toLowerCase();
    if (keyword === "") return documents;
    return documents.filter((item) => item.source.toLowerCase().includes(keyword));
  }, [documents, query]);

  const loadDocuments = useCallback(
    async (showLoading: boolean) => {
      if (showLoading) setList({ status: "loading" });
      try {
        setList({ status: "success", documents: await listDocuments(collectionParam) });
      } catch (error) {
        setList({ status: "error", message: describe(error) });
      }
    },
    [collectionParam],
  );

  useEffect(() => {
    void loadDocuments(true);
  }, [loadDocuments]);

  useEffect(() => {
    setSelected(new Set());
    setQuery("");
  }, [collectionParam]);

  const afterDelete = useCallback(async () => {
    await loadDocuments(false);
    await loadCollections();
  }, [loadDocuments, loadCollections]);

  /** 轮询后台导入任务直到结束；runId 变化（新任务或卸载）时旧轮询自动失效。 */
  const waitForJob = useCallback((id: string, runId: number) => {
    return new Promise<IngestJobView>((resolve, reject) => {
      const tick = async () => {
        if (runRef.current !== runId) return;
        try {
          const view = await getIngestJob(id);
          if (runRef.current !== runId) return;
          setJob(view);
          if (view.status === "running" || view.status === "cancelling") {
            window.setTimeout(() => void tick(), 350);
            return;
          }
          resolve(view);
        } catch (error) {
          reject(error);
        }
      };
      void tick();
    });
  }, []);

  const ingest = useCallback(
    async (paths: string[]) => {
      const runId = ++runRef.current;
      setLastPaths(paths);
      setNotice(null);
      setFailedFiles([]);

      const allFailures: FailedFile[] = [];
      const summaryParts: string[] = [];
      let allOk = true;
      let cancelled = false;

      for (const path of paths) {
        if (runRef.current !== runId) return;
        try {
          const { id } = await startIngestJob(path, collectionParam);
          if (runRef.current !== runId) return;
          const view = await waitForJob(id, runId);
          if (runRef.current !== runId) return;

          allFailures.push(
            ...view.failed_files.map((failure) => ({
              ...failure,
              path: resolveFailedPath(path, failure.source, view),
            })),
          );
          if (view.status === "done") {
            if (view.chunks === 0) {
              summaryParts.push(`${view.source} 没有可索引的内容（0 个片段）`);
              allOk = false;
            } else {
              summaryParts.push(`已索引 ${view.source} · ${view.chunks} 个片段`);
            }
          } else if (view.status === "cancelled") {
            allOk = false;
            cancelled = true;
            summaryParts.push(
              view.completed.length > 0
                ? `已取消导入（此前已完成 ${view.completed.length} 个文件：${view.completed.join("、")}）`
                : "已取消导入，本次没有写入任何内容",
            );
            break;
          } else {
            allOk = false;
            summaryParts.push(view.error ?? `${baseName(path)}：导入失败`);
          }
        } catch (error) {
          if (runRef.current !== runId) return;
          allOk = false;
          summaryParts.push(`${baseName(path)}：${describe(error)}`);
        }
      }

      if (runRef.current !== runId) return;
      const failedSuffix =
        allFailures.length > 0 ? `（${allFailures.length} 个文件失败）` : "";
      setFailedFiles(allFailures);
      if (summaryParts.length > 0) {
        setNotice({
          kind: allOk && allFailures.length === 0 ? "success" : "error",
          message: `${summaryParts.join("；")}${failedSuffix}`,
        });
      }
      if (!cancelled) setJob(null);
      await loadDocuments(false);
      await loadCollections();
    },
    [collectionParam, loadDocuments, loadCollections, waitForJob],
  );

  const cancelIngest = useCallback(async () => {
    if (!job || job.status !== "running") return;
    try {
      setJob(await cancelIngestJob(job.id));
    } catch (error) {
      setNotice({ kind: "error", message: describe(error) });
    }
  }, [job]);

  const toggleSelected = useCallback((source: string, checked: boolean) => {
    setSelected((prev) => {
      const next = new Set(prev);
      if (checked) next.add(source);
      else next.delete(source);
      return next;
    });
  }, []);

  const toggleAllVisible = useCallback(
    (checked: boolean) => {
      setSelected((prev) => {
        const next = new Set(prev);
        for (const item of filtered) {
          if (checked) next.add(item.source);
          else next.delete(item.source);
        }
        return next;
      });
    },
    [filtered],
  );

  const selectedDocs = documents.filter((item) => selected.has(item.source));
  const hiddenSelected = selectedDocs.filter(
    (item) => !filtered.some((visible) => visible.source === item.source),
  ).length;
  const selectedChunks = selectedDocs.reduce((sum, item) => sum + item.chunk_count, 0);

  const runBatchDelete = useCallback(async () => {
    setBatchRunning(true);
    setBatchFailures([]);
    const failures: { source: string; error: string }[] = [];
    for (const document of selectedDocs) {
      try {
        await deleteDocument(document.source, collectionParam);
      } catch (error) {
        failures.push({ source: document.source, error: describe(error) });
      }
    }
    setBatchRunning(false);
    setBatchOpen(false);
    setBatchFailures(failures);
    setSelected(new Set());
    await afterDelete();
  }, [selectedDocs, collectionParam, afterDelete]);

  const batchBlocked = collectionParam === undefined;
  const hasDocuments = list.status === "success" && list.documents.length > 0;
  const retryPaths = failedFiles
    .map((failure) => failure.path)
    .filter((path): path is string => path !== undefined);

  return (
    <PageShell
      title="知识库"
      description={`索引本地 .md / .txt / .pdf / .docx / .pptx / .xlsx 文档与 .png / .jpg / .webp 图片，供对话与答疑检索引用${hasMultipleCollections ? ` · 当前范围：${scopeLabel}` : ""}`}
      actions={<CollectionSelect />}
    >
      <DropZone
        compact={hasDocuments}
        autoOpen={autoUpload}
        onAutoOpen={() => {
          const next = new URLSearchParams(searchParams);
          next.delete("upload");
          setSearchParams(next, { replace: true });
        }}
        onIngest={ingest}
        busy={busyLabel !== null}
        busyLabel={busyLabel ?? undefined}
        collectionLabel={ingestTargetLabel}
      />

      {jobActive && job && (
        <div className="ls-card ls-card-pad-sm ls-ingest-progress">
          <div className="ls-ingest-progress-head">
            <span className="ls-ingest-progress-title">
              {job.status === "cancelling"
                ? "正在取消…"
                : `正在索引 ${job.current_file ?? "…"}`}
            </span>
            <span className="ls-muted ls-num ls-ingest-progress-meta">
              {job.total_files > 1
                ? `文件 ${Math.min(job.finished_files + 1, job.total_files)} / ${job.total_files} · `
                : ""}
              {job.current_chunks > 0
                ? `当前文件 ${job.current_chunk} / ${job.current_chunks} 块`
                : "读取并分块中…"}
              {job.indexed_chunks > 0 ? ` · 已写入 ${job.indexed_chunks} 块` : ""}
            </span>
            <Button
              variant="light"
              color="red"
              size="compact-xs"
              leftSection={<IconPlayerStop size={13} stroke={2} />}
              disabled={job.status === "cancelling"}
              onClick={() => void cancelIngest()}
            >
              取消导入
            </Button>
          </div>
          <Progress
            value={
              job.current_chunks > 0
                ? (job.current_chunk / job.current_chunks) * 100
                : (job.finished_files / Math.max(1, job.total_files)) * 100
            }
            size={6}
            color="brand"
            aria-label="索引进度"
          />
        </div>
      )}

      {notice !== null && (
        <Alert
          variant="light"
          color={notice.kind === "success" ? "green" : "red"}
          icon={notice.kind === "success" ? <IconCircleCheck size={16} /> : <IconAlertCircle size={16} />}
          withCloseButton
          onClose={() => setNotice(null)}
        >
          {notice.message}
        </Alert>
      )}

      {failedFiles.length > 0 && (
        <Alert
          variant="light"
          color="yellow"
          icon={<IconAlertTriangle size={16} />}
          withCloseButton
          onClose={() => setFailedFiles([])}
        >
          部分文件解析或读取失败（如加密 PDF、超出大小限制），请检查后重试：
          {failedFiles.map((f) => `${f.source}（${f.error}）`).join("；")}。失败文件未写入任何集合。
          {retryPaths.length > 0 && (
            <div style={{ marginTop: 8 }}>
              <Button
                variant="light"
                color="yellow"
                size="compact-xs"
                disabled={jobActive}
                onClick={() => void ingest(retryPaths)}
              >
                重试失败项
              </Button>
            </div>
          )}
        </Alert>
      )}

      {batchFailures.length > 0 && (
        <Alert
          variant="light"
          color="yellow"
          icon={<IconAlertTriangle size={16} />}
          withCloseButton
          onClose={() => setBatchFailures([])}
        >
          批量删除部分失败（已成功的不会回滚）：
          {batchFailures.map((f) => `${f.source}（${f.error}）`).join("；")}
        </Alert>
      )}

      {list.status === "loading" && <SkeletonRows rows={3} />}

      {list.status === "error" && (
        <Alert color="red" variant="light" icon={<IconAlertCircle size={16} />} title="文档列表加载失败">
          <div style={{ display: "flex", flexDirection: "column", gap: 8, alignItems: "flex-start" }}>
            <span style={{ wordBreak: "break-all" }}>{list.message}</span>
            <Button variant="light" color="red" size="compact-xs" onClick={() => void loadDocuments(true)}>
              重试
            </Button>
          </div>
        </Alert>
      )}

      {hasDocuments && (
        <>
          <div className="ls-toolbar">
            <TextInput
              value={query}
              placeholder="搜索文档名…"
              aria-label="搜索文档"
              leftSection={<IconSearch size={14} />}
              onChange={(event) => setQuery(event.currentTarget.value)}
              style={{ flex: 1, minWidth: 200, maxWidth: 320 }}
            />
            <span className="ls-muted" style={{ marginLeft: "auto" }}>
              共 {documents.length} 个文档
            </span>
          </div>

          {selectedDocs.length > 0 && (
            <div
              className="ls-card ls-card-pad-sm"
              style={{ display: "flex", alignItems: "center", justifyContent: "space-between", gap: 12, flexWrap: "wrap" }}
            >
              <span style={{ fontSize: 13, color: "var(--ink)" }}>
                已选 <b>{selectedDocs.length}</b> 项（{selectedChunks} 个片段）
                {hiddenSelected > 0 && (
                  <span className="ls-muted"> · 其中 {hiddenSelected} 项不在当前搜索结果中</span>
                )}
              </span>
              <div style={{ display: "flex", gap: 6 }}>
                <Button variant="subtle" size="compact-sm" onClick={() => setSelected(new Set())}>
                  取消选择
                </Button>
                <Button
                  color="red"
                  variant="light"
                  size="compact-sm"
                  leftSection={<IconTrash size={13} />}
                  disabled={batchBlocked}
                  onClick={() => setBatchOpen(true)}
                >
                  删除选中
                </Button>
              </div>
            </div>
          )}

          {selectedDocs.length > 0 && batchBlocked && (
            <div className="ls-muted">
              批量删除只在具体集合内可用：请先在右上角切换到具体集合。
            </div>
          )}

          {filtered.length === 0 ? (
            <div className="ls-card">
              <div className="ls-empty">
                <div className="ls-empty-icon">
                  <IconFileSearch size={21} stroke={1.7} />
                </div>
                <div className="ls-empty-title">{`没有匹配「${query.trim()}」的文档`}</div>
                <div>换个关键词试试</div>
              </div>
            </div>
          ) : (
            <DocumentList
              documents={filtered}
              selected={selected}
              onToggleSelected={toggleSelected}
              onToggleAllVisible={toggleAllVisible}
              busy={batchRunning}
              collectionParam={collectionParam}
              collectionLabel={scopeLabel}
              onDeleted={() => void afterDelete()}
            />
          )}
        </>
      )}

      <Modal
        opened={batchOpen}
        onClose={() => {
          if (!batchRunning) setBatchOpen(false);
        }}
        title="删除选中文档"
        size="sm"
        zIndex={400}
      >
        <div style={{ display: "flex", flexDirection: "column", gap: 12 }}>
          <p style={{ margin: 0, fontSize: 13.5, lineHeight: 1.7, color: "var(--ink-2)" }}>
            将删除集合 <b style={{ color: "var(--ink)" }}>{scopeLabel}</b> 下的 {selectedDocs.length} 个文档（
            {selectedChunks} 个片段），不可恢复。
          </p>
          {hiddenSelected > 0 && (
            <Alert color="yellow" variant="light" icon={<IconAlertTriangle size={16} />}>
              其中 {hiddenSelected} 个文档不在当前搜索结果中，也会一并删除。
            </Alert>
          )}
          <div className="ls-muted">其它集合中的同名文档不受影响。</div>
          <div style={{ display: "flex", justifyContent: "flex-end", gap: 8, marginTop: 4 }}>
            <Button variant="default" size="sm" disabled={batchRunning} onClick={() => setBatchOpen(false)}>
              取消
            </Button>
            <Button color="red" size="sm" loading={batchRunning} onClick={() => void runBatchDelete()}>
              删除 {selectedDocs.length} 个
            </Button>
          </div>
        </div>
      </Modal>
    </PageShell>
  );
}
