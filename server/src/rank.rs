//! `POST /api/rank` —— 检索 Top-10 候选 + cross-encoder 重排序，按分数降序取 Top-K。

use std::time::Instant;

use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};

use crate::{error::AppError, retrieve, state::AppState};

const RERANK_CANDIDATES: usize = 10;

const DEFAULT_TOP_K: usize = 3;

const MAX_TOP_K: usize = 20;

#[derive(Debug, Deserialize)]
pub struct RankRequest {
    pub query: String,
    #[serde(default = "default_top_k")]
    pub top_k: usize,
}

fn default_top_k() -> usize {
    DEFAULT_TOP_K
}

#[derive(Debug, Serialize)]
pub struct RankResponse {
    pub results: Vec<RankHit>,
}

#[derive(Debug, Serialize)]
pub struct RankHit {
    pub id: String,
    pub text: String,
    pub source: String,
    pub chunk_path: String,
    pub rrf_score: f64,
    pub rerank_score: f32,
}

pub async fn rank(
    State(state): State<AppState>,
    Json(request): Json<RankRequest>,
) -> Result<Json<RankResponse>, AppError> {
    let query = request.query.trim().to_string();
    if query.is_empty() {
        return Err(AppError::bad_request("`query` must not be empty"));
    }
    let top_k = request.top_k.clamp(1, MAX_TOP_K);

    let candidates = retrieve::run_retrieval(&state, &query, RERANK_CANDIDATES, None).await?;

    if candidates.is_empty() {
        tracing::warn!(query_chars = query.chars().count(), "no candidate retrieved, skip reranking");
        return Ok(Json(RankResponse {
            results: Vec::new(),
        }));
    }

    let before: Vec<String> = candidates
        .iter()
        .map(|candidate| candidate.chunk_path.clone())
        .collect();

    // 文本与 BM25 共用 `indexed_text`，只喂 `chunk.text` 会让标题词对模型不可见，正确章节被挤出 Top-K。
    let documents: Vec<String> = candidates
        .iter()
        .map(|candidate| candidate.indexed_text())
        .collect();
    let pair_count = documents.len();
    let rerank_model = state.reranker.model().to_string();

    let rerank_started = Instant::now();
    let ranked = state
        .reranker
        .rerank(&query, &documents)
        .await
        .map_err(AppError::internal)?;
    let rerank_ms = elapsed_ms(rerank_started);

    let results: Vec<RankHit> = ranked
        .into_iter()
        .take(top_k)
        .filter_map(|(index, score)| {
            candidates.get(index).map(|candidate| RankHit {
                id: candidate.id.clone(),
                text: candidate.text.clone(),
                source: candidate.source.clone(),
                chunk_path: candidate.chunk_path.clone(),
                rrf_score: candidate.rrf_score,
                rerank_score: score,
            })
        })
        .collect();

    let after: Vec<String> = results
        .iter()
        .map(|hit| hit.chunk_path.clone())
        .collect();
    let order_changed = before.iter().take(top_k).collect::<Vec<_>>()
        != after.iter().collect::<Vec<_>>();

    tracing::info!(
        leg = "rerank",
        model = %rerank_model,
        pairs = pair_count,
        ms = rerank_ms,
        "rerank leg finished"
    );
    tracing::info!(
        query_chars = query.chars().count(),
        top_k,
        candidates = pair_count,
        returned = results.len(),
        order_changed,
        before = ?before,
        after = ?after,
        "rerank completed"
    );

    Ok(Json(RankResponse { results }))
}

fn elapsed_ms(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0
}
