//! 嵌入客户端（OpenAI 兼容 /v1/embeddings，固定 1024 维）。

use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, RwLock},
    time::Duration,
};

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};

use crate::{
    config::ServiceConfig,
    llm::{bearer_header, join_url, normalize_api_base},
};

pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:9932/v1";

pub const DEFAULT_MODEL: &str = "bge-m3";

/// `bge-m3` 的输出维度，与 SQLite chunks 表 `vector` 列的长度必须一致。
pub const EMBEDDING_DIM: usize = 1024;

/// 首次调用需要把模型加载进显存/内存，超时给足余量。
const REQUEST_TIMEOUT: Duration = Duration::from_secs(300);

/// 查询向量缓存容量：重复提问 / 重试 / 调试检索时省掉一次嵌入请求。
const QUERY_CACHE_CAPACITY: usize = 128;

#[derive(Serialize)]
struct EmbeddingRequest<'a> {
    model: &'a str,
    input: &'a str,
}

#[derive(Serialize)]
struct EmbeddingBatchRequest<'a> {
    model: &'a str,
    input: &'a [String],
}

#[derive(Deserialize)]
struct EmbeddingResponse {
    data: Vec<EmbeddingDatum>,
}

#[derive(Deserialize)]
struct EmbeddingDatum {
    #[serde(default)]
    index: usize,
    embedding: Vec<f32>,
}

#[derive(Debug, Clone)]
pub struct Embedder {
    client: reqwest::Client,
    config: Arc<RwLock<ServiceConfig>>,
    /// 最近查询文本的嵌入结果（键包含 base_url + model，设置切换后自动不命中）。
    query_cache: Arc<Mutex<VecDeque<(String, Vec<f32>)>>>,
}

impl Embedder {
    #[allow(dead_code)]
    pub fn new(base_url: impl AsRef<str>, model: impl Into<String>) -> Result<Self> {
        Self::with_api_key(base_url, model, "")
    }

    pub fn with_api_key(
        base_url: impl AsRef<str>,
        model: impl Into<String>,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        Self::with_api_key_timeout(base_url, model, api_key, REQUEST_TIMEOUT)
    }

    /// 自定义超时的构造器：设置页保存前的维度探测使用短超时，避免不可达地址卡住请求。
    pub fn with_api_key_timeout(
        base_url: impl AsRef<str>,
        model: impl Into<String>,
        api_key: impl Into<String>,
        timeout: Duration,
    ) -> Result<Self> {
        let config = ServiceConfig {
            base_url: base_url.as_ref().to_string(),
            model: model.into(),
            api_key: api_key.into(),
        };
        let client = reqwest::Client::builder()
            .timeout(timeout)
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self {
            client,
            config: Arc::new(RwLock::new(config)),
            query_cache: Arc::new(Mutex::new(VecDeque::with_capacity(QUERY_CACHE_CAPACITY))),
        })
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
            query_cache: Arc::new(Mutex::new(VecDeque::with_capacity(QUERY_CACHE_CAPACITY))),
        })
    }

    pub fn model(&self) -> String {
        self.config.read().unwrap().model.clone()
    }

    pub fn endpoint(&self) -> String {
        let cfg = self.config.read().unwrap().clone();
        join_url(&normalize_api_base(&cfg.base_url), "embeddings")
    }

    pub async fn embed(&self, text: &str) -> Result<Vec<f32>> {
        let cfg = self.config.read().unwrap().clone();
        let endpoint = join_url(&normalize_api_base(&cfg.base_url), "embeddings");
        let mut request = self.client.post(&endpoint).json(&EmbeddingRequest {
            model: &cfg.model,
            input: text,
        });
        if let Some(value) = bearer_header(&cfg.api_key) {
            request = request.header(reqwest::header::AUTHORIZATION, value);
        }

        let response = request
            .send()
            .await
            .with_context(|| format!("failed to reach embedding service at {endpoint}"))?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            bail!(
                "embeddings API returned {} for model `{}`: {}",
                status,
                cfg.model,
                body.trim()
            );
        }

        let payload: EmbeddingResponse = response
            .json()
            .await
            .context("failed to decode embeddings response")?;

        let embedding = payload
            .data
            .into_iter()
            .next()
            .map(|datum| datum.embedding)
            .ok_or_else(|| anyhow::anyhow!("embeddings response contained no data"))?;

        if embedding.len() != EMBEDDING_DIM {
            bail!(
                "unexpected embedding dimension: got {}, expected {} (is model `{}` correct?)",
                embedding.len(),
                EMBEDDING_DIM,
                cfg.model
            );
        }

        Ok(embedding)
    }

    /// 检索查询专用：命中最近查询缓存时直接返回，避免重复调 bge-m3。
    /// 仅用于用户查询文本；文档切片摄入走 `embed_batch`，不进缓存。
    pub async fn embed_query(&self, text: &str) -> Result<Vec<f32>> {
        let cfg = self.config.read().unwrap().clone();
        let key = format!("{}\u{1f}{}\u{1f}{text}", cfg.base_url, cfg.model);
        if let Some(hit) = self
            .query_cache
            .lock()
            .unwrap()
            .iter()
            .find(|(cached_key, _)| cached_key == &key)
            .map(|(_, vector)| vector.clone())
        {
            return Ok(hit);
        }

        let vector = self.embed(text).await?;
        let mut cache = self.query_cache.lock().unwrap();
        if cache.len() >= QUERY_CACHE_CAPACITY {
            cache.pop_back();
        }
        cache.push_front((key, vector.clone()));
        Ok(vector)
    }

    /// 批量嵌入（OpenAI `input: [...]`）。bge-m3 在 llama-server 上一次请求处理多条比逐条 HTTP
    /// 更快（实测 8 条约 2 倍吞吐）；返回顺序与 `texts` 严格一致。
    pub async fn embed_batch(&self, texts: &[String]) -> Result<Vec<Vec<f32>>> {
        if texts.is_empty() {
            return Ok(Vec::new());
        }
        if texts.len() == 1 {
            return Ok(vec![self.embed(&texts[0]).await?]);
        }

        let cfg = self.config.read().unwrap().clone();
        let endpoint = join_url(&normalize_api_base(&cfg.base_url), "embeddings");
        let mut request = self.client.post(&endpoint).json(&EmbeddingBatchRequest {
            model: &cfg.model,
            input: texts,
        });
        if let Some(value) = bearer_header(&cfg.api_key) {
            request = request.header(reqwest::header::AUTHORIZATION, value);
        }

        let response = request
            .send()
            .await
            .with_context(|| format!("failed to reach embedding service at {endpoint}"))?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            bail!(
                "embeddings API returned {} for model `{}`: {}",
                status,
                cfg.model,
                body.trim()
            );
        }

        let payload: EmbeddingResponse = response
            .json()
            .await
            .context("failed to decode embeddings response")?;

        let mut slots: Vec<Option<Vec<f32>>> = vec![None; texts.len()];
        for datum in payload.data {
            if datum.index >= texts.len() {
                bail!(
                    "embeddings response index {} out of range for {} inputs",
                    datum.index,
                    texts.len()
                );
            }
            if datum.embedding.len() != EMBEDDING_DIM {
                bail!(
                    "unexpected embedding dimension: got {}, expected {} (is model `{}` correct?)",
                    datum.embedding.len(),
                    EMBEDDING_DIM,
                    cfg.model
                );
            }
            slots[datum.index] = Some(datum.embedding);
        }

        slots
            .into_iter()
            .enumerate()
            .map(|(index, slot)| {
                slot.ok_or_else(|| {
                    anyhow::anyhow!(
                        "embeddings response missing item #{index} of {} (model `{}`)",
                        texts.len(),
                        cfg.model
                    )
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn endpoint_normalizes_base_url() {
        let embedder = Embedder::new("127.0.0.1:9932", "bge-m3").unwrap();
        assert_eq!(
            embedder.endpoint(),
            "http://127.0.0.1:9932/v1/embeddings"
        );
        assert_eq!(embedder.model(), "bge-m3");
    }

    #[test]
    fn shared_config_changes_are_visible_immediately() {
        let config = Arc::new(RwLock::new(ServiceConfig {
            base_url: "http://127.0.0.1:9932".into(),
            model: "bge-m3".into(),
            api_key: "local".into(),
        }));
        let embedder = Embedder::shared(config.clone()).unwrap();
        assert_eq!(embedder.model(), "bge-m3");
        {
            let mut guard = config.write().unwrap();
            guard.base_url = "https://api.example.com/v1".into();
            guard.model = "text-embedding-3-small".into();
        }
        assert_eq!(embedder.model(), "text-embedding-3-small");
        assert_eq!(
            embedder.endpoint(),
            "https://api.example.com/v1/embeddings"
        );
    }
}
