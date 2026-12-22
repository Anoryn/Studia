//! 轻集合接口：GET /api/collections、DELETE /api/collections/{id}（集合由 ingest 隐式创建）。

use axum::{
    extract::{Path, State},
    Json,
};
use serde::Serialize;

use crate::{
    auth::AuthUser,
    error::AppError,
    state::AppState,
    store::{ChunkStore, CollectionSummary, DEFAULT_COLLECTION_ID},
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CollectionItem {
    pub id: String,
    pub name: String,
    pub chunk_count: usize,
    /// 该集合下不同 `source` 的数量（用户看到的是「几个文档」）。
    pub source_count: usize,
}

impl From<CollectionSummary> for CollectionItem {
    fn from(summary: CollectionSummary) -> Self {
        Self {
            name: display_name(&summary.id),
            id: summary.id,
            chunk_count: summary.chunk_count,
            source_count: summary.source_count,
        }
    }
}

/// 默认集合本地化为「默认」；其余集合暂无自定义名称来源，直接用 id（不做重命名）。
fn display_name(id: &str) -> String {
    if id == DEFAULT_COLLECTION_ID {
        "默认".to_string()
    } else {
        id.to_string()
    }
}

/// handler 的全部业务逻辑；抽出来便于不起 `AppState` 就能测聚合与命名。
pub async fn collect_collections(store: &ChunkStore) -> Result<Vec<CollectionItem>, AppError> {
    let summaries = store.list_collections().await.map_err(AppError::internal)?;
    Ok(summaries.into_iter().map(CollectionItem::from).collect())
}

/// 列出全部集合；空库返回 `[]` 而非 404。
pub async fn list_collections(
    State(state): State<AppState>,
) -> Result<Json<Vec<CollectionItem>>, AppError> {
    Ok(Json(collect_collections(&state.store).await?))
}

#[derive(Debug, Serialize)]
pub struct DeleteCollectionResponse {
    pub deleted_chunks: usize,
}

/// 删除集合结果 → HTTP 状态。抽成纯函数以便单测三分支（default / 不存在 / 成功）。
pub fn delete_outcome(collection_id: &str, deleted: usize) -> Result<usize, AppError> {
    if collection_id == DEFAULT_COLLECTION_ID {
        return Err(AppError::bad_request("cannot delete default collection"));
    }
    if deleted == 0 {
        return Err(AppError::not_found(format!(
            "collection `{collection_id}` not found"
        )));
    }
    Ok(deleted)
}

/// `DELETE /api/collections/{id}` —— 级联删除该集合下所有 chunk；拒删 `default`。
///
/// 前端负责二次确认，后端不做额外确认（调用即执行）。
pub async fn delete_collection(
    _auth: AuthUser,
    State(state): State<AppState>,
    Path(collection_id): Path<String>,
) -> Result<Json<DeleteCollectionResponse>, AppError> {
    let id = collection_id.trim().to_string();

    // 先拦 default：否则会先真的删掉默认集合再去报错。
    if id == DEFAULT_COLLECTION_ID {
        return Err(AppError::bad_request("cannot delete default collection"));
    }

    let deleted = state
        .store
        .delete_by_collection(&id)
        .await
        .map_err(AppError::internal)?;

    let deleted_chunks = delete_outcome(&id, deleted)?;

    tracing::info!(collection = %id, chunks = deleted_chunks, "collection deleted");

    Ok(Json(DeleteCollectionResponse { deleted_chunks }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TestDir;
    use crate::{
        embedder::EMBEDDING_DIM,
        store::{ChunkRecord, DEFAULT_COLLECTION_ID},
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

    /// `GET /api/collections` 的聚合口径必须与 `GET /api/documents` 的总数一致。
    #[tokio::test]
    async fn collections_endpoint_returns_aggregated_counts() {
        let (dir, store) = temp_store("collections_endpoint").await;

        store
            .append(&[
                record("d-1", "a.md", DEFAULT_COLLECTION_ID),
                record("d-2", "b.md", DEFAULT_COLLECTION_ID),
                record("x-1", "a.md", "test-a"),
            ])
            .await
            .expect("failed to append");

        let items = collect_collections(&store).await.expect("collect failed");

        assert_eq!(
            items,
            vec![
                CollectionItem {
                    id: "default".to_string(),
                    name: "默认".to_string(),
                    chunk_count: 2,
                    source_count: 2,
                },
                CollectionItem {
                    id: "test-a".to_string(),
                    name: "test-a".to_string(),
                    chunk_count: 1,
                    source_count: 1,
                },
            ]
        );

        let total_chunks: usize = items.iter().map(|item| item.chunk_count).sum();
        let documents_total: usize = store
            .list_sources()
            .await
            .expect("list_sources failed")
            .iter()
            .map(|summary| summary.chunk_count)
            .sum();

        assert_eq!(
            total_chunks, documents_total,
            "集合聚合总数必须等于 /api/documents 的 chunk 总数"
        );
        assert_eq!(total_chunks, store.count_all().await.unwrap());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn collections_endpoint_is_empty_on_empty_store() {
        let (dir, store) = temp_store("collections_empty").await;

        assert!(collect_collections(&store).await.unwrap().is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn default_collection_is_localized() {
        assert_eq!(display_name("default"), "默认");
        assert_eq!(display_name("test-a"), "test-a");
    }

    /// `source_count` 是去重后的文档数，不是 chunk 数。
    #[tokio::test]
    async fn source_count_counts_distinct_sources() {
        let (dir, store) = temp_store("collections_source_count").await;

        store
            .append(&[
                record("a-1", "a.md", "test-a"),
                record("a-2", "a.md", "test-a"),
                record("a-3", "a.md", "test-a"),
                record("b-1", "b.md", "test-a"),
            ])
            .await
            .expect("failed to append");

        let items = collect_collections(&store).await.unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].chunk_count, 4);
        assert_eq!(items[0].source_count, 2, "a.md 的 3 个 chunk 只算 1 个文档");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 删非空集合：chunk 全部消失，其它集合不受影响。
    #[tokio::test]
    async fn delete_collection_removes_all_its_chunks() {
        let (dir, store) = temp_store("collections_delete").await;

        store
            .append(&[
                record("d-1", "keep.md", DEFAULT_COLLECTION_ID),
                record("x-1", "a.md", "test-a"),
                record("x-2", "b.md", "test-a"),
            ])
            .await
            .expect("failed to append");

        let deleted = store.delete_by_collection("test-a").await.unwrap();
        assert_eq!(delete_outcome("test-a", deleted).unwrap(), 2);

        let items = collect_collections(&store).await.unwrap();
        assert_eq!(items.len(), 1, "test-a 应从聚合结果中消失");
        assert_eq!(items[0].id, DEFAULT_COLLECTION_ID);
        assert_eq!(items[0].chunk_count, 1, "default 不受影响");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 删不存在的集合 → 404；删 default → 400。
    #[tokio::test]
    async fn delete_collection_outcomes_for_missing_and_default() {
        let (dir, store) = temp_store("collections_delete_guards").await;

        store
            .append(&[record("d-1", "keep.md", DEFAULT_COLLECTION_ID)])
            .await
            .expect("failed to append");

        let deleted = store.delete_by_collection("ghost").await.unwrap();
        assert_eq!(deleted, 0);
        match delete_outcome("ghost", deleted) {
            Err(AppError::NotFound(message)) => {
                assert!(message.contains("ghost"), "404 文案应带集合名：{message}");
            }
            other => panic!("期望 NotFound，实际 {other:?}"),
        }

        // default 必须被拦在删除之前：调用方在 handler 里先判，纯函数也要守住。
        match delete_outcome(DEFAULT_COLLECTION_ID, 33) {
            Err(AppError::BadRequest(message)) => {
                assert_eq!(message, "cannot delete default collection");
            }
            other => panic!("期望 BadRequest，实际 {other:?}"),
        }
        assert_eq!(store.count_all().await.unwrap(), 1, "default 一行都不能少");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
