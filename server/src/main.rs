//! Studia 后端：知识库（混合检索 + 重排 + 流式问答）与本地账号、对话、设置接口，监听 127.0.0.1:3001。
//! 全部数据在单个 SQLite 文件；模型推理走 OpenAI 兼容的 llama.cpp（聊天 9931 / 嵌入 9932 / 重排 9933）。
//! 安全：CORS 白名单 + Origin 守卫；知识库写入与设置保存需要登录（Bearer 令牌）。

mod ai;
mod auth;
mod bm25;
mod chat;
mod chunker;
mod collections;
mod config;
mod db;
mod documents;
mod embedder;
mod error;
mod files;
mod generator;
mod health;
mod ingest;
mod llm;
mod paths;
mod path_guard;
mod query;
mod rank;
mod reranker;
mod retrieve;
mod search;
mod services;
mod settings;
mod setup;
mod state;
mod store;
#[cfg(test)]
mod test_util;
mod tokenizer;
mod system;

use axum::{
    extract::Request,
    http::{
        header::{AUTHORIZATION, CONTENT_TYPE, ORIGIN},
        HeaderValue, Method, StatusCode,
    },
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use tower_http::{
    cors::{AllowOrigin, CorsLayer},
    trace::TraceLayer,
};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

use crate::{
    config::{env_or, ModelConfig, SharedConfigs},
    db::Db,
    embedder::Embedder,
    generator::Generator,
    reranker::Reranker,
    services::ServiceProbe,
    state::AppState,
    store::ChunkStore,
    tokenizer::Tokenizer,
};

const DEFAULT_BIND_ADDR: &str = "127.0.0.1:3001";

/// SQLite 数据库默认值（相对 exe 目录）；`STUDIA_DB_PATH` 可覆盖。
const DEFAULT_DB_FILE_REL: &str = "data/studia.db";

const ENV_DB_PATH: &str = "STUDIA_DB_PATH";

/// 默认日志：业务 info、HTTP 访问日志收敛到 warn（debug 会逐请求刷屏并放大日志体积）。
const DEFAULT_LOG_FILTER: &str = "server=info,tower_http=warn,axum::rejection=warn";

/// 允许访问后端的浏览器来源（仅本应用桌面端 + 本地开发端口）。
/// Tauri WebView 生产环境 Origin 为 `http://tauri.localhost`（Windows）/ `tauri://localhost`。
const ALLOWED_ORIGINS: [&str; 5] = [
    "http://tauri.localhost",
    "https://tauri.localhost",
    "tauri://localhost",
    "http://localhost:1420",
    "http://127.0.0.1:1420",
];

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    init_tracing();

    let db_path = resolve_db_path();
    let config = ModelConfig::from_env();

    tracing::info!(db_path = %db_path, "sqlite path (chunks + accounts + study data + settings)");
    tracing::info!(
        exe_dir = %paths::exe_dir().display(),
        cwd = %current_dir_display(),
        "resolved data paths (defaults are relative to the executable directory)"
    );

    // 单库：知识库（documents / chunks / chunk_vectors）+ 账号、学习数据、应用设置共用一个 SQLite 文件。
    // 结构迁移（PRAGMA user_version）在 Db::open 内完成，不再自动生成任何备份文件。
    let sqlite = Db::open(&db_path)?;
    let store = ChunkStore::new(sqlite.clone());

    // 模型配置：显式环境变量 > 数据库已保存值 > 内置默认；共享句柄让设置页保存后热生效。
    let saved = settings::load_saved_model_config(&sqlite);
    let config = if saved.is_some() {
        tracing::info!("model config: loaded saved settings from app_settings");
        ModelConfig::from_env_or_saved(saved.as_ref())
    } else {
        config
    };
    let configs = SharedConfigs::new(config);

    let embedder = Embedder::shared(configs.embed.clone())?;
    let reranker = Reranker::shared(configs.rerank.clone())?;
    let generator = Generator::shared(configs.chat.clone(), generator::GENERATION_TIMEOUT_SECS)?;

    let tokenizer_started = std::time::Instant::now();
    let tokenizer = Tokenizer::new();

    let snapshot = configs.snapshot();
    tracing::info!(
        uri = %store.uri(),
        table = %store.table_name(),
        "chunk store ready (sqlite)"
    );
    tracing::info!(
        endpoint = %embedder.endpoint(),
        model = %snapshot.embed.model,
        dim = embedder::EMBEDDING_DIM,
        "embedder ready (OpenAI compatible /v1/embeddings)"
    );
    tracing::info!(
        load_ms = (tokenizer_started.elapsed().as_secs_f64() * 1000.0).round(),
        "jieba tokenizer ready (default dictionary)"
    );
    tracing::info!(
        endpoint = %reranker.endpoint(),
        model = %snapshot.rerank.model,
        "reranker ready (OpenAI compatible /v1/rerank)"
    );
    tracing::info!(
        endpoint = %generator.endpoint(),
        model = %snapshot.chat.model,
        timeout_secs = generator::GENERATION_TIMEOUT_SECS,
        stream = true,
        "generator ready (OpenAI compatible /v1/chat/completions)"
    );

    let services = ServiceProbe::shared(configs.clone())?;

    let state = AppState::new(
        store,
        embedder,
        tokenizer,
        reranker,
        generator,
        services,
        sqlite,
        configs,
    );
    let app = build_router(state);

    let bind_addr = env_or("STUDIA_BIND_ADDR", DEFAULT_BIND_ADDR);
    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    let local_addr = listener.local_addr()?;
    tracing::info!("Studia server listening on http://{local_addr}");
    tracing::info!(
        "endpoints: GET /health, GET /api/services/status, GET /api/settings, GET /api/setup/detect, POST /api/ingest, GET /api/collections, DELETE /api/collections/{{id}}, GET /api/documents, DELETE /api/documents/{{source}}, POST /api/retrieve, GET /api/chunk/{{id}}, GET /api/debug/retrieve, POST /api/rank, POST /api/query, POST /api/query/stream (http://{local_addr})"
    );

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal())
        .await?;

    tracing::info!("server shut down cleanly");
    Ok(())
}

fn is_allowed_origin(origin: &str) -> bool {
    let normalized = origin.trim().trim_end_matches('/');
    ALLOWED_ORIGINS.contains(&normalized)
}

/// Origin 守卫：浏览器跨站请求（带 Origin 且不在白名单）直接 403。
/// 不带 Origin 的请求（PowerShell 冒烟脚本、本机工具）放行；CORS 层仍只给白名单来源发跨域头。
async fn guard_origin(request: Request, next: Next) -> Response {
    if let Some(origin) = request
        .headers()
        .get(ORIGIN)
        .and_then(|value| value.to_str().ok())
    {
        if !is_allowed_origin(origin) {
            tracing::warn!(%origin, path = %request.uri().path(), "blocked request from untrusted Origin");
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({
                    "error": "不允许的请求来源（仅允许 Studia 桌面端与本地开发端口访问）"
                })),
            )
                .into_response();
        }
    }
    next.run(request).await
}

/// 组装路由与中间件栈（由外到内：Trace -> CORS -> Origin 守卫 -> Router）。
fn build_router(state: AppState) -> Router {
    let origins: Vec<HeaderValue> = ALLOWED_ORIGINS
        .iter()
        .filter_map(|origin| HeaderValue::from_str(origin).ok())
        .collect();
    let cors = CorsLayer::new()
        .allow_origin(AllowOrigin::list(origins))
        .allow_methods([
            Method::GET,
            Method::POST,
            Method::PUT,
            Method::DELETE,
            Method::OPTIONS,
        ])
        .allow_headers([CONTENT_TYPE, AUTHORIZATION])
        .max_age(std::time::Duration::from_secs(3600));

    Router::new()
        .route("/health", get(health::health))
        .route("/api/services/status", get(services::services_status))
        .route("/api/ingest", post(ingest::ingest))
        .route("/api/ingest/jobs", post(ingest::start_ingest_job))
        .route("/api/ingest/jobs/{id}", get(ingest::get_ingest_job))
        .route("/api/ingest/jobs/{id}/cancel", post(ingest::cancel_ingest_job))
        .route("/api/kb/reindex", post(ingest::reindex_vectors))
        .route("/api/collections", get(collections::list_collections))
        .route(
            "/api/collections/{id}",
            delete(collections::delete_collection),
        )
        .route("/api/documents", get(documents::list_documents))
        .route(
            "/api/documents/{source}",
            delete(documents::delete_document),
        )
        .route("/api/retrieve", post(retrieve::retrieve))
        .route("/api/chunk/{id}", get(retrieve::get_chunk))
        .route("/api/debug/retrieve", get(retrieve::debug_retrieve))
        .route("/api/rank", post(rank::rank))
        .route("/api/query", post(query::query))
        .route("/api/query/stream", post(query::query_stream))
        .merge(auth::router())
        // chat::router() 仅为 PUT /api/chat/sessions/{id} 单独放宽 DefaultBodyLimit（8 MiB），其余路由仍走默认 2 MiB。
        .merge(chat::router())
        .merge(ai::router())
        .merge(settings::router())
        .merge(setup::router())
        .merge(files::router())
        .merge(system::router())
        .merge(search::router())
        .with_state(state)
        .layer(middleware::from_fn(guard_origin))
        .layer(cors)
        .layer(TraceLayer::new_for_http())
}

/// 解析 SQLite 路径：环境变量 > debug 构建仓库根 `data/studia.db` > release exe 旁 `data/studia.db`。
fn resolve_db_path() -> String {
    if let Ok(value) = std::env::var(ENV_DB_PATH) {
        let trimmed = value.trim().to_string();
        if !trimmed.is_empty() {
            return trimmed;
        }
    }
    default_db_path()
}

fn default_db_path() -> String {
    if cfg!(debug_assertions) {
        paths::resolve_under(
            std::path::Path::new(env!("CARGO_MANIFEST_DIR")),
            "../data/studia.db",
        )
        .to_string_lossy()
        .into_owned()
    } else {
        paths::default_under_exe(DEFAULT_DB_FILE_REL)
    }
}

fn current_dir_display() -> String {
    std::env::current_dir()
        .map(|dir| dir.display().to_string())
        .unwrap_or_else(|_| "<unknown>".to_string())
}

fn init_tracing() {
    tracing_subscriber::registry()
        .with(EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER)))
        .with(tracing_subscriber::fmt::layer())
        .init();
}

async fn shutdown_signal() {
    if let Err(err) = tokio::signal::ctrl_c().await {
        tracing::error!("failed to listen for shutdown signal: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allows_tauri_and_dev_origins_only() {
        assert!(is_allowed_origin("http://tauri.localhost"));
        assert!(is_allowed_origin("http://tauri.localhost/"));
        assert!(is_allowed_origin("tauri://localhost"));
        assert!(is_allowed_origin("http://localhost:1420"));
        assert!(!is_allowed_origin("https://evil.example.com"));
        assert!(!is_allowed_origin("http://localhost:9999"));
        assert!(!is_allowed_origin("null"));
    }

    #[tokio::test]
    async fn removed_learning_routes_are_not_registered() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind test listener");
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            axum::serve(listener, build_router(crate::test_util::test_state()))
                .await
                .unwrap();
        });
        let client = reqwest::Client::new();

        let removed = [
            ("GET", "/api/plan/list"),
            ("POST", "/api/plan/create"),
            ("GET", "/api/task/list"),
            ("POST", "/api/checkin/submit"),
            ("GET", "/api/data/overview"),
            ("GET", "/api/data/weak-point"),
            ("GET", "/api/message/list"),
            ("GET", "/api/mistake/list"),
            ("GET", "/api/review/list"),
            ("POST", "/api/ai/diagnosis/create"),
            ("GET", "/api/ai/diagnosis/history"),
        ];
        for (method, path) in removed {
            let response = client
                .request(
                    reqwest::Method::from_bytes(method.as_bytes()).unwrap(),
                    format!("{base}{path}"),
                )
                .send()
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::NOT_FOUND, "{method} {path} 应已删除");
        }

        // 保留的功能路由继续生效：健康检查公开，AI 答疑与搜索仍需登录。
        let health = client.get(format!("{base}/health")).send().await.unwrap();
        assert_eq!(health.status(), StatusCode::OK);
        let settings = client.get(format!("{base}/api/settings")).send().await.unwrap();
        assert_eq!(settings.status(), StatusCode::OK);
        let settings_body: serde_json::Value = settings.json().await.unwrap();
        assert!(settings_body.get("study").is_none(), "设置响应不应再包含学习偏好");
        for path in ["/api/ai/chat/history", "/api/search?q=test"] {
            let response = client.get(format!("{base}{path}")).send().await.unwrap();
            assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{path} 应保留");
        }
        server.abort();
    }
}
