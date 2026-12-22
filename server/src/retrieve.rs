//! `POST /api/retrieve` —— 混合检索：向量 Top-20 + BM25 Top-20 → RRF 融合，不做生成。

use std::{cmp::Ordering, collections::HashMap, sync::Arc, time::Instant};

use axum::{extract::{Path, Query, State}, Json};
use serde::{Deserialize, Serialize};

use crate::{
    bm25::{Bm25Hit, Bm25Index},
    error::AppError,
    state::{AppState, Bm25CacheEntry},
    store::RetrievedChunk,
};

const RECALL_TOP_K: usize = 20;

const RRF_K: f64 = 60.0;

const DEFAULT_TOP_K: usize = 10;

const MAX_TOP_K: usize = 100;

const RRF_SCORE_DECIMALS: f64 = 1_000_000.0;

const RERANK_CANDIDATES: usize = 10;

/// RRF 纯按 rank 融合，两腿同 rank 贡献均为 `1/(k+rank)`，等价于等权。
const VECTOR_WEIGHT: f64 = 1.0;

const BM25_WEIGHT: f64 = 1.0;

#[derive(Debug, Deserialize)]
pub struct RetrieveRequest {
    pub query: String,
    #[serde(default = "default_top_k")]
    pub top_k: usize,
    /// 轻集合过滤；缺省 / 空串 = 全库，与未引入集合时行为一致。
    #[serde(default)]
    pub collection_id: Option<String>,
}

fn default_top_k() -> usize {
    DEFAULT_TOP_K
}

#[derive(Debug, Serialize)]
pub struct RetrieveResponse {
    pub results: Vec<RetrieveHit>,
}

#[derive(Debug, Serialize)]
pub struct RetrieveHit {
    pub id: String,
    pub text: String,
    pub source: String,
    pub chunk_path: String,
    pub rrf_score: f64,
}

impl RetrieveHit {
    pub fn indexed_text(&self) -> String {
        crate::store::indexed_text(&self.chunk_path, &self.text)
    }
}

/// 各阶段候选数，供 SSE `trace` 事件观测。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetrievalTrace {
    pub vector_hits: usize,
    pub bm25_hits: usize,
    pub rrf_count: usize,
}

#[derive(Debug)]
pub struct RetrievalOutcome {
    pub hits: Vec<RetrieveHit>,
    pub trace: RetrievalTrace,
}

/// 向量 / BM25 段的命中，契约字段名 `score`（两段量纲不同：L2 距离 / BM25 分）。
#[derive(Debug, Clone, Serialize)]
pub struct DebugHit {
    pub chunk_id: String,
    pub chunk_path: String,
    pub preview: String,
    pub score: f64,
}

/// RRF 段的命中，契约字段名 `rrf_score`。与 `score` 分开发字段，避免前端把三套量纲混读。
#[derive(Debug, Clone, Serialize)]
pub struct DebugRrfHit {
    pub chunk_id: String,
    pub chunk_path: String,
    pub preview: String,
    #[serde(rename = "rrf_score")]
    pub score: f64,
}

/// 重排段的命中，契约字段名 `rerank_score`（cross-encoder logit）。
#[derive(Debug, Clone, Serialize)]
pub struct DebugRerankHit {
    pub chunk_id: String,
    pub chunk_path: String,
    pub preview: String,
    #[serde(rename = "rerank_score")]
    pub score: f64,
}

/// 由 `run_retrieval_detailed` 就地填充前三阶段，重排结果由调用方追加。
#[derive(Debug, Default)]
pub struct DebugTrace {
    pub vector_hits: Vec<DebugHit>,
    pub bm25_hits: Vec<DebugHit>,
    pub fused: Vec<DebugRrfHit>,
}

impl DebugTrace {
    /// `vector_distances` 与 `vector_chunks` 由存储层保证等长。
    fn record_recall(
        &mut self,
        vector_chunks: &[RetrievedChunk],
        vector_distances: &[f32],
        all_chunks: &[RetrievedChunk],
        bm25_hits: &[Bm25Hit],
    ) {
        self.vector_hits = vector_chunks
            .iter()
            .zip(vector_distances.iter())
            .map(|(chunk, &distance)| DebugHit {
                chunk_id: chunk.id.clone(),
                chunk_path: chunk.chunk_path.clone(),
                preview: truncate_preview(&chunk.text),
                score: f64::from(distance),
            })
            .collect();

        self.bm25_hits = bm25_hits
            .iter()
            .filter_map(|hit| {
                let chunk = all_chunks.get(hit.doc_index)?;
                Some(DebugHit {
                    chunk_id: chunk.id.clone(),
                    chunk_path: chunk.chunk_path.clone(),
                    preview: truncate_preview(&chunk.text),
                    score: hit.score,
                })
            })
            .collect();
    }

    /// 已按 `top_k` 截断，即真正进入重排的输入域。
    fn record_fused(&mut self, results: &[RetrieveHit]) {
        self.fused = results
            .iter()
            .map(|hit| DebugRrfHit {
                chunk_id: hit.id.clone(),
                chunk_path: hit.chunk_path.clone(),
                preview: truncate_preview(&hit.text),
                score: hit.rrf_score,
            })
            .collect();
    }
}

const PREVIEW_MAX_CHARS: usize = 120;

fn truncate_preview(text: &str) -> String {
    if text.chars().count() <= PREVIEW_MAX_CHARS {
        return text.to_string();
    }
    let mut truncated: String = text.chars().take(PREVIEW_MAX_CHARS).collect();
    truncated.push('…');
    truncated
}

pub async fn retrieve(
    State(state): State<AppState>,
    Json(request): Json<RetrieveRequest>,
) -> Result<Json<RetrieveResponse>, AppError> {
    let query = request.query.trim().to_string();
    if query.is_empty() {
        return Err(AppError::bad_request("`query` must not be empty"));
    }
    let top_k = request.top_k.clamp(1, MAX_TOP_K);

    let collection = normalize_collection_id(request.collection_id.as_deref());
    let results = run_retrieval(&state, &query, top_k, collection.as_deref()).await?;
    Ok(Json(RetrieveResponse { results }))
}

/// 复用存储层的归一化定义，避免两处对「空串」的解释分叉。
pub use crate::store::normalize_collection_id;

/// 混合检索核心：向量召回 + BM25 召回 + RRF 融合，`/api/retrieve` 与 `/api/rank` 共用。
///
/// `collection_id` 只作用于两路召回（向量 ANN 与 BM25 语料载入），RRF 与重排逻辑不感知集合。
pub async fn run_retrieval(
    state: &AppState,
    query: &str,
    top_k: usize,
    collection_id: Option<&str>,
) -> Result<Vec<RetrieveHit>, AppError> {
    Ok(
        run_retrieval_detailed(state, query, top_k, collection_id, None)
            .await?
            .hits,
    )
}

/// 同 `run_retrieval`，额外带回各阶段候选数（供 SSE `trace`）。
pub async fn run_retrieval_detailed(
    state: &AppState,
    query: &str,
    top_k: usize,
    collection_id: Option<&str>,
    mut debug_trace: Option<&mut DebugTrace>,
) -> Result<RetrievalOutcome, AppError> {
    // 空知识库（尚未摄入任何文档）是正常状态：直接返回空结果，避免上层报错或无谓地调用嵌入服务。
    let chunk_count = state.store.count_all().await.map_err(AppError::internal)?;
    if chunk_count == 0 {
        tracing::info!("knowledge base is empty (0 chunks), skip retrieval");
        return Ok(RetrievalOutcome {
            hits: Vec::new(),
            trace: RetrievalTrace {
                vector_hits: 0,
                bm25_hits: 0,
                rrf_count: 0,
            },
        });
    }

    let embed_started = Instant::now();
    let query_vector = state.embedder.embed_query(query).await.map_err(|error| {
        AppError::upstream(format!("failed to embed query: {error:#}"))
    })?;
    let embed_ms = elapsed_ms(embed_started);

    let vector_started = Instant::now();
    let (vector_chunks, vector_distances) = state
        .store
        .vector_search_with_distance(&query_vector, RECALL_TOP_K, collection_id)
        .await
        .map_err(AppError::internal)?;
    let vector_ms = elapsed_ms(vector_started);

    tracing::info!(
        leg = "vector",
        embed_ms,
        search_ms = vector_ms,
        hits = vector_chunks.len(),
        collection = collection_id.unwrap_or("<all>"),
        "retrieval leg finished"
    );

    let bm25_started = Instant::now();
    let (all_chunks, index, cache_hit) = cached_bm25(state, collection_id).await?;

    let search_started = Instant::now();
    let query_tokens = state.tokenizer.tokenize(query);
    let bm25_hits = index.search(&query_tokens, RECALL_TOP_K);
    let search_ms = elapsed_ms(search_started);

    let bm25_ms = elapsed_ms(bm25_started);

    tracing::info!(
        leg = "bm25",
        cache_hit,
        search_ms,
        total_ms = bm25_ms,
        docs = index.len(),
        query_terms = query_tokens.len(),
        hits = bm25_hits.len(),
        "retrieval leg finished"
    );

    if let Some(ref mut trace) = debug_trace {
        trace.record_recall(&vector_chunks, &vector_distances, &all_chunks, &bm25_hits);
    }

    let vector_count = vector_chunks.len();
    let bm25_count = bm25_hits.len();

    let mut results = fuse_rrf(vector_chunks, &all_chunks, &bm25_hits);

    let rrf_count = results.len();
    results.truncate(top_k);

    if let Some(ref mut trace) = debug_trace {
        trace.record_fused(&results);
    }

    tracing::info!(
        query_chars = query.chars().count(),
        top_k,
        rrf_count,
        vector_hits = vector_count,
        bm25_hits = bm25_count,
        returned = results.len(),
        "hybrid retrieval completed"
    );

    Ok(RetrievalOutcome {
        hits: results,
        trace: RetrievalTrace {
            vector_hits: vector_count,
            bm25_hits: bm25_count,
            rrf_count,
        },
    })
}

/// BM25 召回用的语料与倒排索引：按「集合 + 知识库版本号」缓存，
/// 同一版本下只有首次检索会读库并分词建索引，后续提问直接复用（知识库写入 / 删除后版本号递增自动失效）。
async fn cached_bm25(
    state: &AppState,
    collection_id: Option<&str>,
) -> Result<(Arc<Vec<RetrievedChunk>>, Arc<Bm25Index>, bool), AppError> {
    let key = crate::store::normalize_collection_id(collection_id);
    let version = state.store.version();

    if let Ok(cache) = state.bm25_cache.read() {
        if let Some(entry) = cache.get(&key) {
            if entry.version == version {
                return Ok((entry.chunks.clone(), entry.index.clone(), true));
            }
        }
    }

    let chunks = state
        .store
        .load_all_cached(collection_id)
        .await
        .map_err(AppError::internal)?;
    let tokenized_docs: Vec<Vec<String>> = chunks
        .iter()
        .map(|chunk| state.tokenizer.tokenize(&chunk.indexed_text()))
        .collect();
    let index = Arc::new(Bm25Index::build(tokenized_docs));

    if let Ok(mut cache) = state.bm25_cache.write() {
        cache.insert(
            key,
            Bm25CacheEntry {
                version,
                chunks: chunks.clone(),
                index: index.clone(),
            },
        );
    }

    Ok((chunks, index, false))
}

/// RRF 单项贡献：`1 / (k + rank)`，`rank` 从 1 开始。
fn rrf_contribution(zero_based_rank: usize) -> f64 {
    1.0 / (RRF_K + (zero_based_rank + 1) as f64)
}

/// 纯函数；BM25 索引只存词频，需 `all_chunks` 把下标还原成 chunk。
fn fuse_rrf(
    vector_chunks: Vec<RetrievedChunk>,
    all_chunks: &[RetrievedChunk],
    bm25_hits: &[Bm25Hit],
) -> Vec<RetrieveHit> {
    let mut fused: HashMap<String, (RetrievedChunk, f64)> = HashMap::new();

    for (rank, chunk) in vector_chunks.into_iter().enumerate() {
        let contribution = rrf_contribution(rank) * VECTOR_WEIGHT;
        fused
            .entry(chunk.id.clone())
            .and_modify(|(_, score)| *score += contribution)
            .or_insert_with(|| (chunk, contribution));
    }

    for (rank, hit) in bm25_hits.iter().enumerate() {
        let Some(chunk) = all_chunks.get(hit.doc_index) else {
            continue;
        };
        let contribution = rrf_contribution(rank) * BM25_WEIGHT;
        fused
            .entry(chunk.id.clone())
            .and_modify(|(_, score)| *score += contribution)
            .or_insert_with(|| (chunk.clone(), contribution));
    }

    let mut results: Vec<RetrieveHit> = fused
        .into_values()
        .map(|(chunk, score)| RetrieveHit {
            id: chunk.id,
            text: chunk.text,
            source: chunk.source,
            chunk_path: chunk.chunk_path,
            rrf_score: (score * RRF_SCORE_DECIMALS).round() / RRF_SCORE_DECIMALS,
        })
        .collect();

    // 同分时按 id 兜底排序，保证结果稳定可复现
    results.sort_by(|a, b| {
        b.rrf_score
            .partial_cmp(&a.rrf_score)
            .unwrap_or(Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });

    results
}


#[derive(Debug, Deserialize)]
pub struct DebugRetrieveQuery {
    pub q: String,
    /// 轻集合过滤；缺省 / 空串 = 全库。
    #[serde(default)]
    pub collection_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct DebugRetrieveResponse {
    pub query: String,
    /// 实际生效的集合过滤；`None` 表示全库（响应中省略该字段）。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub collection: Option<String>,
    pub vector: Vec<DebugHit>,
    pub bm25: Vec<DebugHit>,
    pub fused: Vec<DebugRrfHit>,
    pub reranked: Vec<DebugRerankHit>,
    pub params: DebugParams,
}

/// 参数直接取自本模块常量，保证接口报的值与实际生效值一致。
#[derive(Debug, Serialize)]
pub struct DebugParams {
    pub rrf_k: f64,
    pub vector_weight: f64,
    pub bm25_weight: f64,
    pub recall_top_k: usize,
    pub rerank_top_n: usize,
}

impl DebugParams {
    fn current() -> Self {
        Self {
            rrf_k: RRF_K,
            vector_weight: VECTOR_WEIGHT,
            bm25_weight: BM25_WEIGHT,
            recall_top_k: RECALL_TOP_K,
            rerank_top_n: RERANK_CANDIDATES,
        }
    }
}

/// 重排打分映射成 debug 输出；越界下标静默丢弃（同 `/api/rank` 的防御）。
fn reranked_hits(hits: &[RetrieveHit], ranked: &[(usize, f32)]) -> Vec<DebugRerankHit> {
    ranked
        .iter()
        .filter_map(|&(index, score)| {
            hits.get(index).map(|hit| DebugRerankHit {
                chunk_id: hit.id.clone(),
                chunk_path: hit.chunk_path.clone(),
                preview: truncate_preview(&hit.text),
                score: f64::from(score),
            })
        })
        .collect()
}

/// `GET /api/debug/retrieve?q=` —— 旁路暴露四阶段中间结果，与 SSE 链路独立。
pub async fn debug_retrieve(
    State(state): State<AppState>,
    Query(params): Query<DebugRetrieveQuery>,
) -> Result<Json<DebugRetrieveResponse>, AppError> {
    let query = params.q.trim().to_string();
    if query.is_empty() {
        return Err(AppError::bad_request("`q` must not be empty"));
    }

    let mut debug_trace = DebugTrace::default();
    let collection = normalize_collection_id(params.collection_id.as_deref());
    let outcome = run_retrieval_detailed(
        &state,
        &query,
        RERANK_CANDIDATES,
        collection.as_deref(),
        Some(&mut debug_trace),
    )
    .await?;

    let reranked = if outcome.hits.is_empty() {
        Vec::new()
    } else {
        let documents: Vec<String> = outcome
            .hits
            .iter()
            .map(|hit| hit.indexed_text())
            .collect();

        let ranked = state
            .reranker
            .rerank(&query, &documents)
            .await
            .map_err(AppError::internal)?;

        reranked_hits(&outcome.hits, &ranked)
    };

    Ok(Json(DebugRetrieveResponse {
        query,
        collection,
        vector: debug_trace.vector_hits,
        bm25: debug_trace.bm25_hits,
        fused: debug_trace.fused,
        reranked,
        params: DebugParams::current(),
    }))
}

/// `GET /api/chunk/:id` —— 取单条 chunk 原文，不存在返回 404。
pub async fn get_chunk(
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<RetrieveHit>, AppError> {
    let chunk = state
        .store
        .get_by_id(&id)
        .await
        .map_err(AppError::internal)?
        .ok_or_else(|| AppError::not_found(format!("chunk `{id}` not found")))?;

    Ok(Json(RetrieveHit {
        id: chunk.id,
        text: chunk.text,
        source: chunk.source,
        chunk_path: chunk.chunk_path,
        rrf_score: 0.0,
    }))
}

fn elapsed_ms(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TestDir;

    fn chunk(path: &str, text: &str) -> RetrievedChunk {
        RetrievedChunk {
            id: "test-0000".to_string(),
            text: text.to_string(),
            source: "sample.md".to_string(),
            chunk_path: path.to_string(),
            collection_id: crate::store::DEFAULT_COLLECTION_ID.to_string(),
        }
    }

    #[test]
    fn heading_terms_become_searchable() {
        // 修复前：标题只存在于 chunk_path，"第二章" 对 BM25 不可见
        let tokenizer = crate::tokenizer::Tokenizer::new();
        let item = chunk("第二章 检索架构 > 2.1 混合检索", "混合检索的执行流程分为三路。");

        let indexed = tokenizer.tokenize(&item.indexed_text());
        let index = Bm25Index::build(vec![indexed]);

        let query = tokenizer.tokenize("第二章");
        let hits = index.search(&query, 10);
        assert_eq!(hits.len(), 1, "标题词应能被 BM25 命中");
    }

    #[tokio::test]
    async fn get_by_id_returns_chunk_or_none() {
        use crate::store::{ChunkRecord, ChunkStore};

        let temp_dir = TestDir::new("get_by_id");
        let db_path = temp_dir.join("chunks.db");

        let store = ChunkStore::connect(db_path.to_str().unwrap())
            .await
            .expect("failed to connect to temp sqlite store");

        let record = ChunkRecord {
            id: "chunk-001".to_string(),
            text: "混合检索分三路。".to_string(),
            vector: vec![0.0; crate::embedder::EMBEDDING_DIM],
            source: "sample.md".to_string(),
            chunk_path: "第二章 > 2.1".to_string(),
            collection_id: crate::store::DEFAULT_COLLECTION_ID.to_string(),
        };
        store.append(&[record]).await.expect("failed to append");

        let found = store
            .get_by_id("chunk-001")
            .await
            .expect("get_by_id failed")
            .expect("chunk should exist");
        assert_eq!(found.id, "chunk-001");
        assert_eq!(found.text, "混合检索分三路。");
        assert_eq!(found.source, "sample.md");
        assert_eq!(found.chunk_path, "第二章 > 2.1");

        let not_found = store
            .get_by_id("nonexistent-id")
            .await
            .expect("get_by_id failed");
        assert!(not_found.is_none(), "nonexistent id should return None");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }


    #[test]
    fn truncate_preview_respects_char_limit() {
        let short = "短文本";
        assert_eq!(truncate_preview(short), "短文本");

        let long: String = "测".repeat(200);
        let result = truncate_preview(&long);
        assert_eq!(result.chars().count(), 121, "120 字 + 省略号");
        assert!(result.ends_with('…'));
    }

    #[test]
    fn truncate_preview_handles_empty() {
        assert_eq!(truncate_preview(""), "");
    }

    #[test]
    fn debug_hit_serializes_with_expected_fields() {
        let hit = DebugHit {
            chunk_id: "abc-123".to_string(),
            chunk_path: "第一章 > 1.1".to_string(),
            preview: "预览文本".to_string(),
            score: 0.82,
        };
        let json = serde_json::to_value(&hit).expect("serialization failed");
        assert_eq!(json["chunk_id"], "abc-123");
        assert_eq!(json["chunk_path"], "第一章 > 1.1");
        assert_eq!(json["preview"], "预览文本");
        assert_eq!(json["score"], 0.82);
        assert_eq!(json.as_object().unwrap().len(), 4, "只应有 4 个字段");
    }

    /// 契约：四段字段名按段区分，`fused` / `reranked` 不得再发裸 `score`。
    #[test]
    fn debug_response_uses_per_stage_score_field_names() {
        let response = DebugRetrieveResponse {
            query: "q".to_string(),
            collection: None,
            vector: vec![DebugHit {
                chunk_id: "v".to_string(),
                chunk_path: "p".to_string(),
                preview: "x".to_string(),
                score: 0.5,
            }],
            bm25: vec![DebugHit {
                chunk_id: "b".to_string(),
                chunk_path: "p".to_string(),
                preview: "x".to_string(),
                score: 1.5,
            }],
            fused: vec![DebugRrfHit {
                chunk_id: "f".to_string(),
                chunk_path: "p".to_string(),
                preview: "x".to_string(),
                score: 0.032_787,
            }],
            reranked: vec![DebugRerankHit {
                chunk_id: "r".to_string(),
                chunk_path: "p".to_string(),
                preview: "x".to_string(),
                score: -0.75,
            }],
            params: DebugParams::current(),
        };

        let json = serde_json::to_value(&response).expect("serialization failed");

        assert_eq!(json["vector"][0]["score"], 0.5);
        assert!(json["vector"][0].get("rrf_score").is_none());
        assert_eq!(json["bm25"][0]["score"], 1.5);
        assert!(json["bm25"][0].get("rerank_score").is_none());

        assert_eq!(json["fused"][0]["rrf_score"], 0.032_787);
        assert!(json["fused"][0].get("score").is_none(), "fused 不得再发裸 score");

        assert_eq!(json["reranked"][0]["rerank_score"], -0.75);
        assert!(
            json["reranked"][0].get("score").is_none(),
            "reranked 不得再发裸 score"
        );

        for section in ["vector", "bm25", "fused", "reranked"] {
            assert_eq!(
                json[section][0].as_object().unwrap().len(),
                4,
                "`{section}` 段应只有 4 个字段"
            );
        }
    }

    #[test]
    fn debug_trace_default_is_empty() {
        let trace = DebugTrace::default();
        assert!(trace.vector_hits.is_empty());
        assert!(trace.bm25_hits.is_empty());
        assert!(trace.fused.is_empty());
    }

    #[test]
    fn debug_params_match_configured_constants() {
        let params = DebugParams::current();
        assert_eq!(params.rrf_k, 60.0);
        assert_eq!(params.vector_weight, 1.0);
        assert_eq!(params.bm25_weight, 1.0);
        assert_eq!(params.recall_top_k, 20);
        assert_eq!(params.rerank_top_n, 10);
    }

    #[test]
    fn debug_params_serialize_with_expected_fields() {
        let json = serde_json::to_value(DebugParams::current()).expect("serialization failed");
        for key in ["rrf_k", "vector_weight", "bm25_weight", "recall_top_k", "rerank_top_n"] {
            assert!(json.get(key).is_some(), "params 缺少字段 `{key}`");
        }
        assert_eq!(json["rrf_k"], 60.0);
        assert_eq!(json.as_object().unwrap().len(), 5, "只应有 5 个字段");
    }

    #[tokio::test]
    async fn vector_search_with_distance_returns_parallel_arrays() {
        use crate::store::{ChunkRecord, ChunkStore};

        let temp_dir = TestDir::new("vec_dist");
        let db_path = temp_dir.join("chunks.db");

        let store = ChunkStore::connect(db_path.to_str().unwrap())
            .await
            .expect("failed to connect to temp sqlite store");

        store
            .append(&[
                ChunkRecord {
                    id: "v-1".to_string(),
                    text: "向量检索测试一".to_string(),
                    vector: vec![1.0; crate::embedder::EMBEDDING_DIM],
                    source: "test.md".to_string(),
                    chunk_path: "section > 1".to_string(),
                    collection_id: crate::store::DEFAULT_COLLECTION_ID.to_string(),
                },
                ChunkRecord {
                    id: "v-2".to_string(),
                    text: "向量检索测试二".to_string(),
                    vector: vec![0.5; crate::embedder::EMBEDDING_DIM],
                    source: "test.md".to_string(),
                    chunk_path: "section > 2".to_string(),
                    collection_id: crate::store::DEFAULT_COLLECTION_ID.to_string(),
                },
            ])
            .await
            .expect("failed to append");

        let query_vec = vec![0.9; crate::embedder::EMBEDDING_DIM];
        let (chunks, distances) = store
            .vector_search_with_distance(&query_vec, 10, None)
            .await
            .expect("vector_search_with_distance failed");

        assert_eq!(chunks.len(), distances.len(), "chunks 与 distances 必须等长");
        assert_eq!(chunks.len(), 2, "应返回写入的全部 2 条");

        let _ = std::fs::remove_dir_all(&temp_dir);
    }


    /// 打分器用固定分数注入：ONNX 模型不保证存在于测试机。
    #[tokio::test]
    async fn debug_trace_covers_all_four_stages() {
        use crate::store::{ChunkRecord, ChunkStore};

        let temp_dir = TestDir::new("debug_trace");

        let store = ChunkStore::connect(temp_dir.join("chunks.db").to_str().unwrap())
            .await
            .expect("failed to connect to temp sqlite store");

        // 第 4 个字段是首维分量，用来构造可预测的向量距离。
        let fixture: [(&str, &str, &str, f32); 4] = [
            (
                "c-1",
                "第二章 检索架构 > 2.1 混合检索",
                "混合检索分三路：向量召回、BM25 召回与 RRF 融合。",
                1.0,
            ),
            (
                "c-2",
                "第二章 检索架构 > 2.2 重排序",
                "重排序用 cross-encoder 对候选精排。",
                0.8,
            ),
            ("c-3", "第三章 数据隐私", "所有数据留在本地，不经过云端。", 0.0),
            (
                "c-4",
                "第一章 项目概述",
                "本项目是一个本地 RAG 混合检索系统。",
                0.5,
            ),
        ];

        let records: Vec<ChunkRecord> = fixture
            .iter()
            .map(|(id, path, text, lead)| {
                let mut vector = vec![0.0_f32; crate::embedder::EMBEDDING_DIM];
                vector[0] = *lead;
                vector[1] = (1.0 - lead * lead).max(0.0).sqrt();
                ChunkRecord {
                    id: id.to_string(),
                    text: text.to_string(),
                    vector,
                    source: "fixture.md".to_string(),
                    chunk_path: path.to_string(),
                    collection_id: crate::store::DEFAULT_COLLECTION_ID.to_string(),
                }
            })
            .collect();

        store.append(&records).await.expect("failed to append");

        let mut query_vector = vec![0.0_f32; crate::embedder::EMBEDDING_DIM];
        query_vector[0] = 1.0;
        let (vector_chunks, vector_distances) = store
            .vector_search_with_distance(&query_vector, RECALL_TOP_K, None)
            .await
            .expect("vector search failed");

        let tokenizer = crate::tokenizer::Tokenizer::new();
        let all_chunks = store.load_all(None).await.expect("load_all failed");
        let tokenized: Vec<Vec<String>> = all_chunks
            .iter()
            .map(|chunk| tokenizer.tokenize(&chunk.indexed_text()))
            .collect();
        let index = Bm25Index::build(tokenized);
        let bm25_hits = index.search(&tokenizer.tokenize("混合检索"), RECALL_TOP_K);

        let mut trace = DebugTrace::default();
        trace.record_recall(&vector_chunks, &vector_distances, &all_chunks, &bm25_hits);

        let vector_count = vector_chunks.len();
        let bm25_count = bm25_hits.len();
        let fused = fuse_rrf(vector_chunks, &all_chunks, &bm25_hits);
        trace.record_fused(&fused);

        let reranked = reranked_hits(&fused, &[(0, 0.91), (2, 0.42)]);

        assert_eq!(trace.vector_hits.len(), 4, "向量腿应召回全部 4 条 fixture");
        assert!(!trace.bm25_hits.is_empty(), "BM25 腿应命中含「混合检索」的 chunk");
        assert!(!trace.fused.is_empty(), "RRF 融合后不应为空");
        assert!(!reranked.is_empty(), "重排映射后不应为空");

        assert!(
            trace.fused.len() <= vector_count + bm25_count,
            "fused({}) 不应超过两路召回之和({})",
            trace.fused.len(),
            vector_count + bm25_count
        );
        assert_eq!(
            fused.len(),
            trace.fused.len(),
            "fixture 规模小于 RERANK_CANDIDATES，融合结果不会被截断"
        );

        let params = DebugParams::current();
        assert_eq!(params.rrf_k, RRF_K);
        assert_eq!(params.rrf_k, 60.0);

        // 上限额外加一个舍入容差：`rrf_score` 已按 RRF_SCORE_DECIMALS 取整。
        let top_rrf = trace.fused[0].score;
        let max_rrf = 2.0 / (RRF_K + 1.0) + 1.0 / RRF_SCORE_DECIMALS;
        assert!(
            top_rrf > 0.0 && top_rrf <= max_rrf,
            "RRF 分数 {top_rrf} 超出理论区间 (0, {max_rrf}]"
        );
        assert_eq!(
            trace.fused[0].chunk_id, "c-1",
            "两路都排第一的 chunk 应融合到榜首"
        );

        for hit in trace.fused.iter() {
            assert!(
                hit.preview.chars().count() <= PREVIEW_MAX_CHARS + 1,
                "preview 超过 120 字上限"
            );
            assert!(!hit.chunk_path.is_empty(), "chunk_path 不应为空");
        }
        for hit in reranked.iter() {
            assert!(
                hit.preview.chars().count() <= PREVIEW_MAX_CHARS + 1,
                "preview 超过 120 字上限"
            );
            assert!(!hit.chunk_path.is_empty(), "chunk_path 不应为空");
        }
        assert_eq!(reranked[0].chunk_id, fused[0].id);
        // 重排分数是 f32，转 f64 后有精度残差，按 1e-6 比较
        assert!((reranked[0].score - 0.91).abs() < 1e-6);
        assert_eq!(reranked.len(), 2);

        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn reranked_hits_drops_out_of_range_index() {
        let hits = vec![RetrieveHit {
            id: "only".to_string(),
            text: "唯一候选".to_string(),
            source: "fixture.md".to_string(),
            chunk_path: "第一章".to_string(),
            rrf_score: 0.03,
        }];

        let reranked = reranked_hits(&hits, &[(0, 0.5), (7, 0.9)]);
        assert_eq!(reranked.len(), 1, "越界下标应被丢弃");
        assert_eq!(reranked[0].chunk_id, "only");
    }
}
