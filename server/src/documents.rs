//! GET /api/documents 与 DELETE /api/documents/{source}：文档列表与 source 级删除（collection_id 可选）。

use axum::{
    extract::{Path, Query, State},
    Json,
};
use serde::{Deserialize, Serialize};

use crate::{
    auth::AuthUser,
    error::AppError,
    state::AppState,
    store::{normalize_collection_id, ChunkStore, SourceSummary},
};

/// 响应元素，与前端 `src/types/document.ts` 的 `DocumentItem` 对应。
#[derive(Debug, Serialize)]
pub struct DocumentItem {
    pub source: String,
    pub chunk_count: usize,
    /// 只在按集合查询时出现；全库查询是跨集合聚合，没有单一归属，故省略。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_id: Option<String>,
    /// 该 source 分布在几个集合里；只在全库视角出现，删除时警示跨集合范围。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_count: Option<usize>,
    /// 索引时间（Unix 毫秒）。当前永不出现：chunks 表无时间列。
    /// `skip_serializing_if` 保证「没有就省略」而非输出 `null`。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub indexed_at: Option<i64>,
}

impl DocumentItem {
    /// `collection` 为 `None` 表示全库视角（跨集合聚合）。
    pub fn new(summary: SourceSummary, collection: Option<&str>) -> Self {
        Self {
            source: summary.source,
            chunk_count: summary.chunk_count,
            collection_id: collection.map(str::to_string),
            collection_count: None,
            indexed_at: None,
        }
    }

    /// 补上跨集合计数（仅全库视角使用）。
    pub fn with_collection_count(mut self, count: Option<usize>) -> Self {
        self.collection_count = count;
        self
    }
}

#[derive(Debug, Default, Deserialize)]
pub struct ListDocumentsQuery {
    /// 可选集合过滤；缺省 / 空串 = 全库（向后兼容）。
    #[serde(default)]
    pub collection_id: Option<String>,
    /// 首页可按最后索引时间排序，其余页面保留字母顺序。
    #[serde(default)]
    pub recent: bool,
}

/// 列出已摄入文档；空库返回 `[]` 而非 404。
pub async fn list_documents(
    State(state): State<AppState>,
    Query(params): Query<ListDocumentsQuery>,
) -> Result<Json<Vec<DocumentItem>>, AppError> {
    let collection = normalize_collection_id(params.collection_id.as_deref());

    let items = match collection.as_deref() {
        Some(id) => {
            let sources = (if params.recent {
                state.store.list_recent_sources_in_collection(id).await
            } else {
                state.store.list_sources_in_collection(id).await
            })
            .map_err(AppError::internal)?;
            sources
            .into_iter()
            .map(|summary| DocumentItem::new(summary, Some(id)))
            .collect()
        }
        None => {
            let summaries = (if params.recent {
                state.store.list_recent_sources().await
            } else {
                state.store.list_sources().await
            })
            .map_err(AppError::internal)?;
            // 全库视角要回答「删这行会动几个集合」，多一次聚合换掉误删风险，值得。
            let counts = state
                .store
                .collection_counts_by_source()
                .await
                .map_err(AppError::internal)?;

            summaries
                .into_iter()
                .map(|summary| {
                    let count = counts.get(&summary.source).copied();
                    DocumentItem::new(summary, None).with_collection_count(count)
                })
                .collect()
        }
    };

    Ok(Json(items))
}

/// 删除请求的可选集合过滤；缺省 / 空串 = 跨集合删除（旧契约）。
#[derive(Debug, Default, Deserialize)]
pub struct DeleteDocumentQuery {
    #[serde(default)]
    pub collection_id: Option<String>,
}

/// 删除结果。两个范围字段互斥且必有其一：
/// - 传集合 → `collection_id`，调用方知道只动了一处；
/// - 不传 → `collections_affected`，列出实际受影响的集合 id（可能 > 1）。
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct DeleteDocumentResponse {
    pub deleted_chunks: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collections_affected: Option<Vec<String>>,
}

/// 删除某文档的全部片段。`?collection_id=X` 只删该集合，不传删全部集合。
/// `{source}` 须 `encodeURIComponent`（`notes/` → `notes%2F`）。
pub async fn delete_document(
    _auth: AuthUser,
    State(state): State<AppState>,
    Path(source): Path<String>,
    Query(params): Query<DeleteDocumentQuery>,
) -> Result<Json<DeleteDocumentResponse>, AppError> {
    let collection = normalize_collection_id(params.collection_id.as_deref());
    Ok(Json(
        delete_document_in(&state.store, &source, collection.as_deref()).await?,
    ))
}

/// handler 的全部业务逻辑；抽出来便于不起 `AppState` 就能测三种分支。
///
/// `collection` 为 `None` 表示跨集合删除（旧契约），此时先聚合再删以回报影响范围。
pub async fn delete_document_in(
    store: &ChunkStore,
    source: &str,
    collection: Option<&str>,
) -> Result<DeleteDocumentResponse, AppError> {
    match collection {
        Some(collection_id) => {
            let deleted = store
                .delete_by_source_in_collection(source, collection_id)
                .await
                .map_err(AppError::internal)?;

            let deleted_chunks = ensure_deleted(source, Some(collection_id), deleted)?;

            tracing::info!(
                source = %source,
                collection = %collection_id,
                chunks = deleted_chunks,
                "document deleted in collection"
            );

            Ok(DeleteDocumentResponse {
                deleted_chunks,
                collection_id: Some(collection_id.to_string()),
                collections_affected: None,
            })
        }
        None => {
            // 先查再删：删完再聚合只能得到空集，跨集合范围就丢失了。
            let affected = store
                .collections_for_source(source)
                .await
                .map_err(AppError::internal)?;

            let deleted = store
                .delete_by_source(source)
                .await
                .map_err(AppError::internal)?;

            let deleted_chunks = ensure_deleted(source, None, deleted)?;

            tracing::info!(
                source = %source,
                chunks = deleted_chunks,
                collections = affected.len(),
                "document deleted across collections"
            );

            Ok(DeleteDocumentResponse {
                deleted_chunks,
                collection_id: None,
                collections_affected: Some(affected),
            })
        }
    }
}

/// 删除行数校验 → 业务错误；抽成纯函数以便不起 `AppState` 就能单测两种分支。
fn ensure_deleted(
    source: &str,
    collection_id: Option<&str>,
    deleted: usize,
) -> Result<usize, AppError> {
    if deleted == 0 {
        let message = match collection_id {
            Some(id) => format!("document `{source}` not found in collection `{id}`"),
            None => format!("document `{source}` not found"),
        };
        return Err(AppError::not_found(message));
    }
    Ok(deleted)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TestDir;
    use crate::{
        embedder::EMBEDDING_DIM,
        store::{ChunkRecord, ChunkStore, DEFAULT_COLLECTION_ID},
    };

    /// 建独立临时库；`TestDir` 离开作用域自动删除（`dir` 声明在前，`store` 先析构再删目录）。
    async fn temp_store(tag: &str) -> (TestDir, ChunkStore) {
        let dir = TestDir::new(tag);
        let store = ChunkStore::connect(dir.join("chunks.db").to_str().unwrap())
            .await
            .expect("failed to connect to temp sqlite store");
        (dir, store)
    }
    fn record(id: &str, source: &str, collection_id: &str) -> ChunkRecord {
        ChunkRecord {
            id: id.to_string(),
            text: format!("{source} 的正文 {id}"),
            vector: vec![0.0; EMBEDDING_DIM],
            source: source.to_string(),
            chunk_path: String::new(),
            collection_id: collection_id.to_string(),
        }
    }

    /// 无 `indexed_at` 时字段必须**省略**（不是 null），前端类型才成立。
    #[test]
    fn document_item_omits_indexed_at_when_absent() {
        let item = DocumentItem::new(
            SourceSummary {
                source: "sample.md".to_string(),
                chunk_count: 7,
            },
            None,
        );

        let json = serde_json::to_value(&item).expect("serialize failed");

        assert_eq!(json["source"], "sample.md");
        assert_eq!(json["chunk_count"], 7);
        assert!(
            json.get("indexed_at").is_none(),
            "indexed_at 应被省略，实际为 {json}"
        );
        assert!(
            json.get("collection_id").is_none(),
            "全库视角没有单一归属，collection_id 应被省略，实际为 {json}"
        );
        assert!(
            json.get("collection_count").is_none(),
            "按集合查询时不该出现 collection_count，实际为 {json}"
        );
    }

    /// 三态：同 source 在两个集合各 4 块 → 单集合 4 / 单集合 4 / 全库 8。
    #[tokio::test]
    async fn document_list_three_states_around_collection_filter() {
        let (dir, store) = temp_store("documents_three_states").await;

        let mut records = Vec::new();
        for index in 0..4 {
            records.push(record(
                &format!("d-{index}"),
                "multi-heading.pdf",
                DEFAULT_COLLECTION_ID,
            ));
            records.push(record(
                &format!("x-{index}"),
                "multi-heading.pdf",
                "test-a",
            ));
        }
        store.append(&records).await.expect("failed to append");

        let all = store.list_sources().await.unwrap();
        assert_eq!(all.len(), 1, "全库视角仍按 source 聚合，不拆行");
        assert_eq!(all[0].chunk_count, 8, "全库合计 8（4+4）");
        let counts = store.collection_counts_by_source().await.unwrap();
        assert_eq!(counts.get("multi-heading.pdf").copied(), Some(2));
        let all_item = DocumentItem::new(all[0].clone(), None)
            .with_collection_count(counts.get("multi-heading.pdf").copied());
        assert!(all_item.collection_id.is_none());
        assert_eq!(
            all_item.collection_count,
            Some(2),
            "全库视角必须回报跨集合数，前端才能警示"
        );

        let default_docs = store
            .list_sources_in_collection(DEFAULT_COLLECTION_ID)
            .await
            .unwrap();
        assert_eq!(default_docs.len(), 1);
        assert_eq!(default_docs[0].chunk_count, 4);
        let default_item = DocumentItem::new(default_docs[0].clone(), Some("default"));
        assert_eq!(default_item.collection_id.as_deref(), Some("default"));

        let test_a_docs = store.list_sources_in_collection("test-a").await.unwrap();
        assert_eq!(test_a_docs.len(), 1);
        assert_eq!(test_a_docs[0].chunk_count, 4);
        let test_a_item = DocumentItem::new(test_a_docs[0].clone(), Some("test-a"));
        assert_eq!(test_a_item.collection_id.as_deref(), Some("test-a"));

        let json = serde_json::to_value(&test_a_item).unwrap();
        assert_eq!(json["collection_id"], "test-a");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 不存在的集合 → 空列表（不是 404，列表语义）。
    #[tokio::test]
    async fn document_list_for_missing_collection_is_empty() {
        let (dir, store) = temp_store("documents_missing_collection").await;

        store
            .append(&[record("d-1", "keep.md", DEFAULT_COLLECTION_ID)])
            .await
            .expect("failed to append");

        assert!(store
            .list_sources_in_collection("ghost")
            .await
            .unwrap()
            .is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn delete_outcome_is_ok_when_rows_deleted() {
        assert_eq!(ensure_deleted("sample.md", None, 3).unwrap(), 3);
        assert_eq!(ensure_deleted("sample.md", Some("test-a"), 4).unwrap(), 4);
    }

    #[test]
    fn delete_outcome_is_404_when_nothing_deleted() {
        let error = ensure_deleted("ghost.md", None, 0).expect_err("应返回 404");

        match error {
            AppError::NotFound(message) => {
                assert!(message.contains("ghost.md"), "错误信息应带上 source：{message}");
            }
            other => panic!("期望 NotFound，实际 {other:?}"),
        }
    }

    /// A1-1：带集合删除只清该集合，另一集合的同名 source 原样保留。
    #[tokio::test]
    async fn delete_source_scoped_to_collection_only_removes_that_collection() {
        let (dir, store) = temp_store("delete_scoped").await;

        let mut records = Vec::new();
        for index in 0..4 {
            records.push(record(
                &format!("d-{index}"),
                "multi-heading.pdf",
                DEFAULT_COLLECTION_ID,
            ));
            records.push(record(
                &format!("x-{index}"),
                "multi-heading.pdf",
                "test-a",
            ));
        }
        store.append(&records).await.expect("failed to append");

        let response = delete_document_in(&store, "multi-heading.pdf", Some("test-a"))
            .await
            .expect("scoped delete failed");

        assert_eq!(
            response,
            DeleteDocumentResponse {
                deleted_chunks: 4,
                collection_id: Some("test-a".to_string()),
                collections_affected: None,
            }
        );

        // 响应体形状必须与前端契约一致：传集合时只有 collection_id。
        let json = serde_json::to_value(&response).unwrap();
        assert_eq!(json["deleted_chunks"], 4);
        assert_eq!(json["collection_id"], "test-a");
        assert!(
            json.get("collections_affected").is_none(),
            "传集合时不该出现 collections_affected：{json}"
        );

        assert!(
            store
                .list_sources_in_collection("test-a")
                .await
                .unwrap()
                .is_empty(),
            "test-a 应被清空"
        );
        let default_docs = store
            .list_sources_in_collection(DEFAULT_COLLECTION_ID)
            .await
            .unwrap();
        assert_eq!(default_docs.len(), 1);
        assert_eq!(default_docs[0].chunk_count, 4, "default 必须仍是 4 块");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A1-2：不带集合 → 删光所有集合的同名 source，并回报受影响的集合列表。
    #[tokio::test]
    async fn delete_source_without_collection_reports_affected_collections() {
        let (dir, store) = temp_store("delete_cross_collection").await;

        let mut records = Vec::new();
        for index in 0..4 {
            records.push(record(
                &format!("d-{index}"),
                "multi-heading.pdf",
                DEFAULT_COLLECTION_ID,
            ));
            records.push(record(
                &format!("x-{index}"),
                "multi-heading.pdf",
                "test-a",
            ));
        }
        // 干扰项：别的 source 不能被波及。
        records.push(record("keep-1", "keep.md", DEFAULT_COLLECTION_ID));
        store.append(&records).await.expect("failed to append");

        let response = delete_document_in(&store, "multi-heading.pdf", None)
            .await
            .expect("cross-collection delete failed");

        assert_eq!(response.deleted_chunks, 8, "两个集合各 4 块都要删掉");
        assert_eq!(
            response.collections_affected.as_deref(),
            Some(
                [
                    DEFAULT_COLLECTION_ID.to_string(),
                    "test-a".to_string()
                ]
                .as_slice()
            ),
            "应按字典序列出两个集合"
        );
        assert!(response.collection_id.is_none(), "跨集合删除没有单一归属");

        let json = serde_json::to_value(&response).unwrap();
        assert_eq!(json["deleted_chunks"], 8);
        assert_eq!(json["collections_affected"][0], DEFAULT_COLLECTION_ID);
        assert_eq!(json["collections_affected"][1], "test-a");
        assert!(json.get("collection_id").is_none(), "{json}");

        assert_eq!(store.count_all().await.unwrap(), 1, "只剩 keep.md");
        let remaining = store.list_sources().await.unwrap();
        assert_eq!(remaining.len(), 1);
        assert_eq!(remaining[0].source, "keep.md");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A1-3：集合不存在 → 404，且**不能**顺手删掉别的集合里的同名文件。
    #[tokio::test]
    async fn delete_source_in_missing_collection_returns_404() {
        let (dir, store) = temp_store("delete_missing_collection").await;

        store
            .append(&[record("d-1", "multi-heading.pdf", DEFAULT_COLLECTION_ID)])
            .await
            .expect("failed to append");

        match delete_document_in(&store, "multi-heading.pdf", Some("ghost")).await {
            Err(AppError::NotFound(message)) => {
                assert!(message.contains("ghost"), "404 文案应带集合名：{message}");
                assert!(
                    message.contains("multi-heading.pdf"),
                    "404 文案应带 source：{message}"
                );
            }
            other => panic!("期望 NotFound，实际 {other:?}"),
        }

        assert_eq!(
            store.count_all().await.unwrap(),
            1,
            "ghost 集合的 404 不能误伤 default 的同名文件"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
