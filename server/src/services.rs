//! GET /api/services/status：探活三类模型服务（GET /v1/models，2s 超时，不可达返回 reachable=false）。

use std::time::Duration;

use anyhow::{Context, Result};
use axum::{extract::State, Json};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    config::{ModelConfig, ServiceConfig, SharedConfigs},
    llm::{bearer_header, join_url, normalize_api_base},
    state::AppState,
};

pub const PROBE_TIMEOUT: Duration = Duration::from_secs(2);

const UNREACHABLE_MESSAGE: &str = "无法连接模型服务";

/// 单个模型服务的探活结果。
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ServiceStatus {
    pub reachable: bool,
    pub base_url: String,
    pub model: String,
    pub models: Vec<String>,
    /// 配置的模型名是否出现在 `/v1/models` 列表里（llama-server 不校验模型名，仅作提示）。
    pub model_found: bool,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ServicesStatus {
    pub chat: ServiceStatus,
    pub embed: ServiceStatus,
    pub rerank: ServiceStatus,
}

#[derive(Debug, Deserialize)]
struct ModelsResponse {
    data: Vec<ModelEntry>,
}

#[derive(Debug, Deserialize)]
struct ModelEntry {
    id: String,
}

#[derive(Debug, Clone)]
pub struct ServiceProbe {
    client: reqwest::Client,
    configs: SharedConfigs,
}

impl ServiceProbe {
    #[allow(dead_code)]
    pub fn new(config: &ModelConfig) -> Result<Self> {
        Self::shared(SharedConfigs::new(config.clone()))
    }

    /// 与设置中心共用同一份配置句柄，保存设置后探活立即指向新地址。
    pub fn shared(configs: SharedConfigs) -> Result<Self> {
        let client = reqwest::Client::builder()
            .build()
            .context("failed to build HTTP client for service probe")?;
        Ok(Self { client, configs })
    }

    pub async fn probe_all(&self) -> ServicesStatus {
        let snapshot = self.configs.snapshot();
        let (chat, embed, rerank) = tokio::join!(
            self.probe_one(&snapshot.chat),
            self.probe_one(&snapshot.embed),
            self.probe_one(&snapshot.rerank),
        );
        ServicesStatus {
            chat,
            embed,
            rerank,
        }
    }

    async fn probe_one(&self, service: &ServiceConfig) -> ServiceStatus {
        let base = normalize_api_base(&service.base_url);
        let url = join_url(&base, "models");

        match tokio::time::timeout(PROBE_TIMEOUT, self.fetch_models(&url, &service.api_key)).await {
            Ok(Ok(models)) => status_from_models(&base, &service.model, models),
            Ok(Err(error)) => {
                tracing::debug!(url = %url, error = %format!("{error:#}"), "model service probe failed");
                unreachable_status(&base, &service.model)
            }
            Err(_) => {
                tracing::debug!(url = %url, "model service probe timed out");
                unreachable_status(&base, &service.model)
            }
        }
    }

    async fn fetch_models(&self, url: &str, api_key: &str) -> Result<Vec<String>> {
        let mut request = self.client.get(url);
        if let Some(value) = bearer_header(api_key) {
            request = request.header(reqwest::header::AUTHORIZATION, value);
        }

        let response = request
            .send()
            .await
            .with_context(|| format!("failed to reach {url}"))?;
        let status = response.status();
        if !status.is_success() {
            anyhow::bail!("GET {url} returned {status}");
        }
        let body = response
            .text()
            .await
            .with_context(|| format!("failed to read response body from {url}"))?;
        parse_models_response(&body)
    }
}

/// 对外只暴露「是否可达」；不回传服务地址、模型文件列表（`/v1/models` 里可能带本机路径）。
pub fn public_view(status: &ServicesStatus) -> Value {
    json!({
        "chat": { "reachable": status.chat.reachable },
        "embed": { "reachable": status.embed.reachable },
        "rerank": { "reachable": status.rerank.reachable },
    })
}

/// 永远返回 200：不可达由 `reachable: false` 表达，便于区分本应用后端挂与模型服务挂。
pub async fn services_status(State(state): State<AppState>) -> Json<Value> {
    let status = state.services.probe_all().await;
    Json(public_view(&status))
}

fn parse_models_response(body: &str) -> Result<Vec<String>> {
    let payload: ModelsResponse =
        serde_json::from_str(body).context("failed to decode /v1/models response")?;
    Ok(payload.data.into_iter().map(|entry| entry.id).collect())
}

fn status_from_models(base_url: &str, model: &str, models: Vec<String>) -> ServiceStatus {
    let model_found = match_model(model, &models);
    ServiceStatus {
        reachable: true,
        base_url: base_url.to_string(),
        model: model.to_string(),
        models,
        model_found,
        error: None,
    }
}

fn unreachable_status(base_url: &str, model: &str) -> ServiceStatus {
    ServiceStatus {
        reachable: false,
        base_url: base_url.to_string(),
        model: model.to_string(),
        models: Vec::new(),
        model_found: false,
        error: Some(UNREACHABLE_MESSAGE.to_string()),
    }
}

/// 模型名匹配：
/// - 精确相等（忽略 `:latest` 后缀）；
/// - 或 llama-server 未设 `--alias` 时返回的文件路径里包含同名路径段
///   （例如 `E:\AIModels\bge-m3\bge-m3-Q8_0.gguf` 匹配 `bge-m3`）。
/// 不做宽松前缀匹配，避免把 `bge-m3-large` 误判为 `bge-m3`。
fn match_model(configured: &str, models: &[String]) -> bool {
    let target = strip_latest(configured);
    models.iter().any(|name| {
        let candidate = strip_latest(name);
        if candidate == target {
            return true;
        }
        let normalized = candidate.replace('\\', "/");
        normalized
            .split('/')
            .any(|segment| segment.eq_ignore_ascii_case(target))
    })
}

fn strip_latest(name: &str) -> &str {
    name.strip_suffix(":latest").unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MODELS_JSON: &str = r#"{
        "data": [
            { "id": "google/gemma-4-12B-it-qat-q4_0-gguf:Q4_0", "object": "model" },
            { "id": "bge-m3", "object": "model" }
        ]
    }"#;

    #[test]
    fn parses_model_ids() {
        let models = parse_models_response(MODELS_JSON).expect("parse failed");
        assert_eq!(
            models,
            vec![
                "google/gemma-4-12B-it-qat-q4_0-gguf:Q4_0".to_string(),
                "bge-m3".to_string()
            ]
        );
    }

    #[test]
    fn rejects_malformed_body() {
        assert!(parse_models_response("<html>502</html>").is_err());
    }

    #[test]
    fn matches_exact_and_latest_only() {
        let models = vec!["bge-m3:latest".to_string()];
        assert!(match_model("bge-m3", &models));
        assert!(!match_model("bge-m3-large", &models));
        assert!(!match_model("bge", &models));
    }

    #[test]
    fn matches_windows_model_path_segments() {
        let models = vec!["E:\\AIModels\\bge-m3\\bge-m3-Q8_0.gguf".to_string()];
        assert!(match_model("bge-m3", &models));
        assert!(!match_model("bge-reranker-v2-m3", &models));
    }

    #[test]
    fn reachable_status_has_null_error() {
        let status = status_from_models("http://127.0.0.1:9932/v1", "bge-m3", vec!["bge-m3".to_string()]);
        assert!(status.reachable);
        assert!(status.model_found);
        let json = serde_json::to_value(&status).unwrap();
        assert!(json.get("error").is_some());
        assert!(json["error"].is_null());
    }

    #[test]
    fn unreachable_status_shape() {
        let status = unreachable_status("http://127.0.0.1:9932/v1", "bge-m3");
        assert!(!status.reachable);
        assert!(!status.model_found);
        assert_eq!(status.error.as_deref(), Some("无法连接模型服务"));
    }
}
