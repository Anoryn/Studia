//! `GET /health` —— 服务健康与运行配置 { status, model, embed_model, rerank_model, chunk_count }。

use axum::{extract::State, Json};
use serde::Serialize;

use crate::{error::AppError, state::AppState};

/// 响应体，与前端 `src/lib/api.ts` 的 `HealthInfo` 对应。
#[derive(Debug, Serialize)]
pub struct HealthInfo {
    pub status: &'static str,
    pub model: String,
    pub embed_model: String,
    pub rerank_model: String,
    pub chunk_count: usize,
}

/// `GET /health`
pub async fn health(State(state): State<AppState>) -> Result<Json<HealthInfo>, AppError> {
    let chunk_count = state.store.count_all().await.map_err(AppError::internal)?;
    let model = state.generator.model();
    let embed_model = state.embedder.model();
    let rerank_model = state.reranker.model();

    Ok(Json(build_health_info(
        &model,
        &embed_model,
        &rerank_model,
        chunk_count,
    )))
}

/// 组装响应。抽成纯函数，便于单测。
fn build_health_info(
    model: &str,
    embed_model: &str,
    rerank_model: &str,
    chunk_count: usize,
) -> HealthInfo {
    HealthInfo {
        status: "ok",
        model: model.to_string(),
        embed_model: embed_model.to_string(),
        rerank_model: rerank_model.to_string(),
        chunk_count,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_status_models_and_chunk_count() {
        let info = build_health_info("gemma-4-12b", "bge-m3", "bge-reranker-v2-m3", 42);

        assert_eq!(info.status, "ok");
        assert_eq!(info.model, "gemma-4-12b");
        assert_eq!(info.embed_model, "bge-m3");
        assert_eq!(info.rerank_model, "bge-reranker-v2-m3");
        assert_eq!(info.chunk_count, 42);
    }

    #[test]
    fn serializes_exactly_the_five_agreed_fields() {
        let json = serde_json::to_value(build_health_info("m", "e", "r", 1))
            .expect("serialize failed");

        let object = json.as_object().expect("payload should be a JSON object");
        let mut keys: Vec<&str> = object.keys().map(String::as_str).collect();
        keys.sort_unstable();

        assert_eq!(
            keys,
            vec!["chunk_count", "embed_model", "model", "rerank_model", "status"]
        );
    }
}