export interface DocumentItem {
  source: string;
  chunk_count: number;
  collection_count?: number;
}

export interface DeleteDocumentResult {
  deleted_chunks: number;
}

export interface FailedFile {
  source: string;
  error: string;
}

export interface IngestResult {
  chunks: number;
  source: string;
  collection_id?: string;
  replaced?: boolean;
  warning?: string;
  failed_files?: FailedFile[];
}

/** 后台导入任务状态（GET /api/ingest/jobs/{id}）。 */
export interface IngestJobView {
  id: string;
  status: "running" | "cancelling" | "done" | "failed" | "cancelled";
  collection_id: string;
  total_files: number;
  finished_files: number;
  current_file: string | null;
  current_chunk: number;
  current_chunks: number;
  indexed_chunks: number;
  completed: string[];
  failed_files: FailedFile[];
  warning: string | null;
  error: string | null;
  chunks: number;
  source: string;
}
