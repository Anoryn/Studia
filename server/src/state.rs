//! 共享应用状态。

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use crate::{
    bm25::Bm25Index, config::SharedConfigs, db::Db, embedder::Embedder, generator::Generator,
    path_guard::PathGuard, reranker::Reranker, services::ServiceProbe,
    store::{ChunkStore, RetrievedChunk}, tokenizer::Tokenizer,
};

/// BM25 倒排缓存条目：`version` 对齐 `ChunkStore::version`，知识库写入 / 删除后自动失效。
#[derive(Clone)]
pub struct Bm25CacheEntry {
    pub version: u64,
    pub chunks: Arc<Vec<RetrievedChunk>>,
    pub index: Arc<Bm25Index>,
}

/// 通过 `axum::extract::State` 注入各 handler；字段均为廉价克隆。
#[derive(Clone)]
pub struct AppState {
    pub store: Arc<ChunkStore>,
    pub embedder: Arc<Embedder>,
    pub tokenizer: Arc<Tokenizer>,
    pub reranker: Arc<Reranker>,
    pub generator: Arc<Generator>,
    /// 探活客户端与推理客户端分开：自带 2s 硬超时，不共用长超时。
    pub services: Arc<ServiceProbe>,
    /// 本地 SQLite：账号、学习计划 / 打卡 / 诊断 / AI 问答 / 应用设置。
    pub db: Arc<Db>,
    /// 三类模型服务的共享配置（设置中心保存后热生效）。
    pub configs: SharedConfigs,
    /// BM25 缓存：键为归一化集合（None = 全库），按知识库版本号失效。
    pub bm25_cache: Arc<RwLock<HashMap<Option<String>, Bm25CacheEntry>>>,
    /// 路径安全守卫：拦截对数据库本体、备份目录、系统目录的读写。
    pub path_guard: Arc<PathGuard>,
}

impl AppState {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        store: ChunkStore,
        embedder: Embedder,
        tokenizer: Tokenizer,
        reranker: Reranker,
        generator: Generator,
        services: ServiceProbe,
        db: Db,
        configs: SharedConfigs,
    ) -> Self {
        let path_guard = PathGuard::new(db.db_path(), db.backups_dir().as_deref());

        Self {
            store: Arc::new(store),
            embedder: Arc::new(embedder),
            tokenizer: Arc::new(tokenizer),
            reranker: Arc::new(reranker),
            generator: Arc::new(generator),
            services: Arc::new(services),
            db: Arc::new(db),
            configs,
            bm25_cache: Arc::new(RwLock::new(HashMap::new())),
            path_guard: Arc::new(path_guard),
        }
    }
}