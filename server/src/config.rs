//! 模型服务配置（聊天 / 嵌入 / 重排）：环境变量 > 设置中心落库 > 内置默认，热更新走 SharedConfigs。

use std::sync::{Arc, RwLock};

use serde::{Deserialize, Serialize};

use crate::{embedder, generator, reranker};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServiceConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelConfig {
    pub chat: ServiceConfig,
    pub embed: ServiceConfig,
    pub rerank: ServiceConfig,
}

pub type SharedServiceConfig = Arc<RwLock<ServiceConfig>>;

/// 三类模型服务的共享配置句柄：各客户端与设置接口持有同一份 Arc。
#[derive(Debug, Clone)]
pub struct SharedConfigs {
    pub chat: SharedServiceConfig,
    pub embed: SharedServiceConfig,
    pub rerank: SharedServiceConfig,
}

impl SharedConfigs {
    pub fn new(config: ModelConfig) -> Self {
        Self {
            chat: Arc::new(RwLock::new(config.chat)),
            embed: Arc::new(RwLock::new(config.embed)),
            rerank: Arc::new(RwLock::new(config.rerank)),
        }
    }

    pub fn snapshot(&self) -> ModelConfig {
        ModelConfig {
            chat: self.chat.read().unwrap().clone(),
            embed: self.embed.read().unwrap().clone(),
            rerank: self.rerank.read().unwrap().clone(),
        }
    }

    pub fn replace(&self, config: ModelConfig) {
        *self.chat.write().unwrap() = config.chat;
        *self.embed.write().unwrap() = config.embed;
        *self.rerank.write().unwrap() = config.rerank;
    }
}

impl ModelConfig {
    pub fn from_env() -> Self {
        Self::from_env_or_saved(None)
    }

    /// 优先级：显式环境变量 > 数据库已保存配置 > 内置默认。
    pub fn from_env_or_saved(saved: Option<&ModelConfig>) -> Self {
        let pick = |env_key: &str, saved_value: Option<&str>, default: &str| -> String {
            env_opt(env_key)
                .or_else(|| {
                    saved_value
                        .map(|v| v.trim().to_string())
                        .filter(|v| !v.is_empty())
                })
                .unwrap_or_else(|| default.to_string())
        };
        // API Key 允许为空（外部服务不需要鉴权时）；仅当 env 和 DB 都没有记录时用 `local` 占位。
        let pick_key = |env_key: &str, saved_value: Option<&str>| -> String {
            env_opt(env_key).unwrap_or_else(|| {
                saved_value
                    .map(|v| v.trim().to_string())
                    .unwrap_or_else(|| "local".to_string())
            })
        };

        Self {
            chat: ServiceConfig {
                base_url: pick(
                    "CHAT_BASE_URL",
                    saved.map(|s| s.chat.base_url.as_str()),
                    generator::DEFAULT_BASE_URL,
                ),
                model: pick(
                    "CHAT_MODEL",
                    saved.map(|s| s.chat.model.as_str()),
                    generator::DEFAULT_MODEL,
                ),
                api_key: pick_key("CHAT_API_KEY", saved.map(|s| s.chat.api_key.as_str())),
            },
            embed: ServiceConfig {
                base_url: pick(
                    "EMBED_BASE_URL",
                    saved.map(|s| s.embed.base_url.as_str()),
                    embedder::DEFAULT_BASE_URL,
                ),
                model: pick(
                    "EMBED_MODEL",
                    saved.map(|s| s.embed.model.as_str()),
                    embedder::DEFAULT_MODEL,
                ),
                api_key: pick_key("EMBED_API_KEY", saved.map(|s| s.embed.api_key.as_str())),
            },
            rerank: ServiceConfig {
                base_url: pick(
                    "RERANK_BASE_URL",
                    saved.map(|s| s.rerank.base_url.as_str()),
                    reranker::DEFAULT_BASE_URL,
                ),
                model: pick(
                    "RERANK_MODEL",
                    saved.map(|s| s.rerank.model.as_str()),
                    reranker::DEFAULT_MODEL,
                ),
                api_key: pick_key("RERANK_API_KEY", saved.map(|s| s.rerank.api_key.as_str())),
            },
        }
    }
}

/// 读环境变量；未设置或空白时回退默认值。
pub fn env_or(key: &str, default: &str) -> String {
    env_opt(key).unwrap_or_else(|| default.to_string())
}

fn env_opt(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn env_or_falls_back_on_blank() {
        std::env::set_var("STUDIA_TEST_BLANK", "   ");
        assert_eq!(env_or("STUDIA_TEST_BLANK", "fallback"), "fallback");
        std::env::remove_var("STUDIA_TEST_BLANK");
    }

    #[test]
    fn saved_config_is_used_when_env_is_absent() {
        let saved = ModelConfig {
            chat: ServiceConfig {
                base_url: "https://api.example.com/v1".into(),
                model: "gpt-4o-mini".into(),
                api_key: "sk-test".into(),
            },
            embed: ServiceConfig {
                base_url: "https://embed.example.com/v1".into(),
                model: "text-embedding-3-small".into(),
                api_key: String::new(),
            },
            rerank: ServiceConfig {
                base_url: "http://127.0.0.1:9933/v1".into(),
                model: "bge-reranker-v2-m3".into(),
                api_key: "local".into(),
            },
        };
        let config = ModelConfig::from_env_or_saved(Some(&saved));
        assert_eq!(config.chat.base_url, "https://api.example.com/v1");
        assert_eq!(config.chat.model, "gpt-4o-mini");
        assert_eq!(config.embed.api_key, "");
        assert_eq!(config.rerank.model, "bge-reranker-v2-m3");
    }

    #[test]
    fn shared_configs_snapshot_and_replace() {
        let shared = SharedConfigs::new(ModelConfig::from_env());
        let mut next = shared.snapshot();
        next.chat.model = "demo-model".into();
        shared.replace(next);
        assert_eq!(shared.snapshot().chat.model, "demo-model");
    }
}
