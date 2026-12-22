//! 重排客户端（OpenAI 兼容 /v1/rerank，bge-reranker-v2-m3）。

use std::{
    collections::{hash_map::DefaultHasher, VecDeque},
    hash::{Hash, Hasher},
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::{
    config::ServiceConfig,
    llm::{bearer_header, join_url, normalize_api_base},
};

pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:9933/v1";

pub const DEFAULT_MODEL: &str = "bge-reranker-v2-m3";

/// 首次请求可能触发模型加载，给足余量。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// 重排结果缓存：同一 query + 同一候选集合（如重试、调试面板重复请求）直接复用。
const RERANK_CACHE_CAPACITY: usize = 32;

#[derive(Serialize)]
struct RerankRequest<'a> {
    model: &'a str,
    query: &'a str,
    documents: &'a [String],
    top_n: usize,
}

#[derive(Deserialize)]
struct RerankResponse {
    results: Vec<RerankResult>,
}

#[derive(Deserialize)]
struct RerankResult {
    index: usize,
    relevance_score: f32,
}

#[derive(Debug, Clone)]
pub struct Reranker {
    client: reqwest::Client,
    config: Arc<RwLock<ServiceConfig>>,
    cache: Arc<Mutex<VecDeque<(u64, Vec<(usize, f32)>)>>>,
}

impl Reranker {
    #[allow(dead_code)]
    pub fn new(base_url: impl AsRef<str>, model: impl Into<String>) -> Result<Self> {
        Self::with_api_key(base_url, model, "")
    }

    pub fn with_api_key(
        base_url: impl AsRef<str>,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        let config = ServiceConfig {
            base_url: base_url.as_ref().to_string(),
            model: model.into(),
            api_key: api_key.into(),
        };
        Self::shared(Arc::new(RwLock::new(config)))
    }

    /// 与设置中心共用同一份配置句柄。
    pub fn shared(config: Arc<RwLock<ServiceConfig>>) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self {
            client,
            config,
            cache: Arc::new(Mutex::new(VecDeque::with_capacity(RERANK_CACHE_CAPACITY))),
        })
    }

    pub fn model(&self) -> String {
        self.config.read().unwrap().model.clone()
    }

    pub fn endpoint(&self) -> String {
        let cfg = self.config.read().unwrap().clone();
        join_url(&normalize_api_base(&cfg.base_url), "rerank")
    }

    /// 对每条 `(query, document)` 打分，按分数降序返回 `(原始下标, 分数)`。
    pub async fn rerank(&self, query: &str, documents: &[String]) -> Result<Vec<(usize, f32)>> {
        if documents.is_empty() {
            return Ok(Vec::new());
        }

        let cfg = self.config.read().unwrap().clone();
        let cache_key = rerank_cache_key(&cfg, query, documents);
        if let Some(hit) = self
            .cache
            .lock()
            .unwrap()
            .iter()
            .find(|(key, _)| *key == cache_key)
            .map(|(_, ranked)| ranked.clone())
        {
            return Ok(hit);
        }

        let endpoint = join_url(&normalize_api_base(&cfg.base_url), "rerank");
        let mut request = self.client.post(&endpoint).json(&RerankRequest {
            model: &cfg.model,
            query,
            documents,
            top_n: documents.len(),
        });
        if let Some(value) = bearer_header(&cfg.api_key) {
            request = request.header(reqwest::header::AUTHORIZATION, value);
        }

        let response = request
            .send()
            .await
            .with_context(|| format!("failed to reach rerank service at {endpoint}"))?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            bail!(
                "rerank API returned {} for model `{}`: {}",
                status,
                cfg.model,
                body.trim()
            );
        }

        let payload: RerankResponse = response
            .json()
            .await
            .context("failed to decode rerank response")?;

        let mut ranked: Vec<(usize, f32)> = payload
            .results
            .into_iter()
            .filter(|result| result.index < documents.len())
            .map(|result| (result.index, result.relevance_score))
            .collect();

        ranked.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));

        // 服务端若因截断漏掉部分文档，按原始顺序补到末尾（最低优先），避免候选凭空消失。
        if ranked.len() < documents.len() {
            let seen: std::collections::HashSet<usize> = ranked.iter().map(|(i, _)| *i).collect();
            for index in 0..documents.len() {
                if !seen.contains(&index) {
                    ranked.push((index, f32::MIN));
                }
            }
        }

        {
            let mut cache = self.cache.lock().unwrap();
            if cache.len() >= RERANK_CACHE_CAPACITY {
                cache.pop_back();
            }
            cache.push_front((cache_key, ranked.clone()));
        }

        Ok(ranked)
    }
}

/// 缓存键：包含服务地址、模型、query 与全部候选文档，配置切换或候选变化自动失效。
fn rerank_cache_key(cfg: &ServiceConfig, query: &str, documents: &[String]) -> u64 {
    let mut hasher = DefaultHasher::new();
    cfg.base_url.hash(&mut hasher);
    cfg.model.hash(&mut hasher);
    query.hash(&mut hasher);
    documents.len().hash(&mut hasher);
    for document in documents {
        document.hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_normalizes_base_url() {
        let reranker = Reranker::new("127.0.0.1:9933", "bge-reranker-v2-m3").unwrap();
        assert_eq!(reranker.endpoint(), "http://127.0.0.1:9933/v1/rerank");
        assert_eq!(reranker.model(), "bge-reranker-v2-m3");
    }

    #[test]
    fn rerank_with_no_documents_returns_empty() {
        let reranker = Reranker::new("http://127.0.0.1:9", "m").unwrap();
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let ranked = runtime.block_on(reranker.rerank("q", &[])).unwrap();
        assert!(ranked.is_empty());
    }

    #[test]
    fn cache_key_tracks_model_query_and_documents() {
        let cfg = ServiceConfig {
            base_url: "http://127.0.0.1:9933/v1".into(),
            model: "bge-reranker-v2-m3".into(),
            api_key: String::new(),
        };
        let docs = vec!["甲".to_string(), "乙".to_string()];
        let base = rerank_cache_key(&cfg, "q", &docs);
        assert_eq!(base, rerank_cache_key(&cfg, "q", &docs));
        assert_ne!(base, rerank_cache_key(&cfg, "q2", &docs));
        assert_ne!(base, rerank_cache_key(&cfg, "q", &["甲".to_string()]));
        let mut other = cfg.clone();
        other.model = "other".into();
        assert_ne!(base, rerank_cache_key(&other, "q", &docs));
    }
}
