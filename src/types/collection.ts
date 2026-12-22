/**
 * 轻集合类型，对应 `GET /api/collections`。
 *
 * 集合没有独立元数据：`id` 由 ingest 隐式创建，`name` 是后端本地化映射
 * （`default` → 「默认」，其余等于 id），`source_count` 是不同文档数。
 */
export interface CollectionInfo {
  id: string;
  name: string;
  chunk_count: number;
  source_count: number;
}

/** `DELETE /api/collections/{id}` 响应。 */
export interface DeleteCollectionResult {
  deleted_chunks: number;
}

/** 默认集合 id（后端 `DEFAULT_COLLECTION_ID`）。它是**真实集合**，不是"全库"的代号。 */
export const DEFAULT_COLLECTION_ID = "default";

/** 检索范围展示文案。null/undefined = 全库；`default` 是真实集合，不等于全库。 */
export function collectionScopeLabel(
  collectionId: string | null | undefined,
): string {
  if (collectionId === null || collectionId === undefined || collectionId === "") {
    return "全部集合";
  }
  if (collectionId === DEFAULT_COLLECTION_ID) return "集合 默认";
  return `集合 ${collectionId}`;
}
