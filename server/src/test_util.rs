//! 测试公共工具（cfg(test)）：
//! TestDir 在 .test-tmp 下建临时目录并随作用域自动删除（须声明在 ChunkStore 之前）；test_state 构造内存库 AppState。

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

static SEQ: AtomicU64 = AtomicU64::new(0);

pub struct TestDir {
    path: PathBuf,
}

impl TestDir {
    pub fn new(tag: &str) -> Self {
        // tag 里可能出现 Windows 文件名不允许的字符，统一替换掉。
        let safe_tag: String = tag
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
            .collect();
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join(".test-tmp")
            .join(format!("{safe_tag}_{}_{seq}", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(&path).expect("failed to create test dir");
        Self { path }
    }

}

impl Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.path);
        // 兜底：个别句柄还没释放时稍等重试。
        for _ in 0..5 {
            if !self.path.exists() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
            let _ = std::fs::remove_dir_all(&self.path);
        }
        // 临时根目录空了就顺手删掉，不在仓库里留空目录。
        if let Some(parent) = self.path.parent() {
            let _ = std::fs::remove_dir(parent);
        }
    }
}

/// 纯构造测试用 `AppState`（不发起任何网络请求；数据库为内存 SQLite）。
pub fn test_state() -> crate::state::AppState {
    let config = crate::config::ModelConfig {
        chat: crate::config::ServiceConfig {
            base_url: "http://127.0.0.1:9931/v1".to_string(),
            model: crate::generator::DEFAULT_MODEL.to_string(),
            api_key: "local".to_string(),
        },
        embed: crate::config::ServiceConfig {
            base_url: "http://127.0.0.1:9932/v1".to_string(),
            model: crate::embedder::DEFAULT_MODEL.to_string(),
            api_key: "local".to_string(),
        },
        rerank: crate::config::ServiceConfig {
            base_url: "http://127.0.0.1:9933/v1".to_string(),
            model: crate::reranker::DEFAULT_MODEL.to_string(),
            api_key: "local".to_string(),
        },
    };
    let db = crate::db::Db::open_in_memory().expect("open in-memory db");
    let store = crate::store::ChunkStore::new(db.clone());
    crate::state::AppState::new(
        store,
        crate::embedder::Embedder::with_api_key(
            &config.embed.base_url,
            &config.embed.model,
            &config.embed.api_key,
        )
        .expect("embedder"),
        crate::tokenizer::Tokenizer::new(),
        crate::reranker::Reranker::with_api_key(
            &config.rerank.base_url,
            &config.rerank.model,
            &config.rerank.api_key,
        )
        .expect("reranker"),
        crate::generator::Generator::with_api_key(
            &config.chat.base_url,
            &config.chat.model,
            120,
            &config.chat.api_key,
        )
        .expect("generator"),
        crate::services::ServiceProbe::new(&config).expect("service probe"),
        db,
        crate::config::SharedConfigs::new(config),
    )
}

pub fn test_auth_user() -> crate::auth::AuthUser {
    crate::auth::AuthUser {
        id: "test-user".to_string(),
        username: "tester".to_string(),
        nickname: "tester".to_string(),
    }
}
