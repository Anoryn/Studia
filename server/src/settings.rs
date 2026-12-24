//! 设置中心（GET/PUT /api/settings）与按模块数据归档（POST /api/data/archive）：
//! 模型配置落库并热生效；换嵌入模型时校验维度并提示重建向量索引。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use base64::Engine;
use rusqlite::{
    params, params_from_iter,
    types::{Value as SqlValue, ValueRef},
    Connection, OptionalExtension,
};
use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::{
    auth::AuthUser,
    config::{env_or, ModelConfig, ServiceConfig},
    db::{self, Db},
    error::AppError,
    llm,
    state::AppState,
};

pub const SETTINGS_KEY_MODEL: &str = "model_config";

/// 知识库当前向量由哪个嵌入模型生成（`base_url|model`）：换模型后与当前配置不一致即为「需要重建索引」。
pub const SETTINGS_KEY_KB_FINGERPRINT: &str = "kb_embed_fingerprint";

/// 嵌入配置指纹：地址（去掉末尾斜杠）+ 模型名。
pub fn embed_fingerprint(cfg: &ServiceConfig) -> String {
    format!(
        "{}|{}",
        cfg.base_url.trim().trim_end_matches('/'),
        cfg.model.trim()
    )
}

/// 把当前嵌入配置指纹写入 `app_settings`（仅测试使用；单文档摄入记录在 `documents.embed_model`）。
#[cfg(test)]
pub fn mark_embed_fingerprint(state: &AppState) {
    let fingerprint = embed_fingerprint(&state.configs.snapshot().embed);
    mark_embed_fingerprint_with(state, &fingerprint);
}

/// 把本次重建实际使用的固定指纹写入 `app_settings`。
/// 重建期间即使切换了模型配置，全局标记也必须与本次写出的向量一致。
pub fn mark_embed_fingerprint_with(state: &AppState, fingerprint: &str) {
    let result = state.db.with(|conn| {
        conn.execute(
            "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![SETTINGS_KEY_KB_FINGERPRINT, fingerprint, db::now_iso()],
        )
    });
    if let Err(error) = result {
        tracing::warn!(error = %error, "failed to persist kb embed fingerprint");
    }
}

fn load_setting(db: &Db, key: &str) -> Option<String> {
    db.with(|conn| {
        conn.query_row(
            "SELECT value FROM app_settings WHERE key = ?1",
            [key],
            |row| row.get(0),
        )
        .optional()
    })
    .ok()
    .flatten()
}

fn chunk_count(db: &Db) -> i64 {
    db.with_read_conn(|conn| conn.query_row("SELECT COUNT(*) FROM chunks", [], |row| row.get(0)))
        .unwrap_or(0)
}

/// 是否存在用旧嵌入模型（或未记录模型指纹的老数据）生成的文档 → 需要重建索引。
///
/// 按文档判定：
/// - 任一文档的 `embed_model` 非空且与当前指纹不同 → 过期；
/// - 任一文档 `embed_model` 为空，且全局已记录过指纹并与当前不同 → 过期；
/// - 没有任何文档 / 没有分片，或既无单文档指纹也无全局指纹 → 不过期。
fn embed_is_stale(state: &AppState, current: &ServiceConfig) -> bool {
    let current_fingerprint = embed_fingerprint(current);
    let Ok(summary) = state
        .store
        .embed_fingerprint_summary(&current_fingerprint)
    else {
        // 读库失败时保持与旧实现一致：不误报过期。
        return false;
    };
    if summary.total_documents == 0 || chunk_count(&state.db) == 0 {
        return false;
    }
    if summary.mismatched_documents > 0 {
        return true;
    }
    if summary.missing_documents > 0 {
        if let Some(stored) = load_setting(&state.db, SETTINGS_KEY_KB_FINGERPRINT) {
            let stored = stored.trim();
            if !stored.is_empty() && stored != current_fingerprint {
                return true;
            }
        }
    }
    false
}

const DEFAULT_BIND_ADDR: &str = "127.0.0.1:3001";

/// 会覆盖设置页的环境变量（显式设置了就会优先于数据库保存值）。
const MODEL_ENV_KEYS: [&str; 9] = [
    "CHAT_BASE_URL",
    "CHAT_MODEL",
    "CHAT_API_KEY",
    "EMBED_BASE_URL",
    "EMBED_MODEL",
    "EMBED_API_KEY",
    "RERANK_BASE_URL",
    "RERANK_MODEL",
    "RERANK_API_KEY",
];

/// 归档格式标识与版本。
const ARCHIVE_FORMAT: &str = "studia-archive";
const ARCHIVE_VERSION: i64 = 1;

/// 固定 3 个模块（表顺序兼顾外键依赖）。
const ARCHIVE_MODULES: [&str; 3] = ["documents", "ai", "settings"];

fn module_tables(module: &str) -> Option<&'static [&'static str]> {
    match module {
        "documents" => Some(&["documents", "chunks"]),
        "ai" => Some(&["ai_chats", "chat_sessions"]),
        "settings" => Some(&["app_settings"]),
        _ => None,
    }
}

/// 全局表：导出/导入整表；其余用户表按 `user_id` 过滤并强制归属当前账号。
fn is_global_table(table: &str) -> bool {
    matches!(table, "documents" | "chunks" | "app_settings")
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/settings", get(get_settings).put(update_settings))
        .route("/api/data/archive", post(data_archive))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct DataArchiveRequest {
    mode: String,
    modules: Vec<String>,
    target_path: Option<String>,
    source_path: Option<String>,
}

fn validate_modules(modules: &[String]) -> Result<Vec<String>, AppError> {
    if modules.is_empty() {
        return Err(AppError::bad_request("请至少选择一个数据模块"));
    }
    let mut normalized = Vec::new();
    for raw in modules {
        let key = raw.trim();
        if module_tables(key).is_none() {
            return Err(AppError::bad_request(format!("不支持的数据模块：`{raw}`")));
        }
        if !normalized.iter().any(|existing: &String| existing == key) {
            normalized.push(key.to_string());
        }
    }
    Ok(normalized)
}

/// 用 rusqlite 列名 + `ValueRef` 通用读取一张表，每行序列化为 JSON 对象。
/// `user_id` 为 Some 时只读取当前用户行；None 时导出全表。
fn read_table_rows(
    conn: &Connection,
    table: &str,
    user_id: Option<&str>,
) -> rusqlite::Result<Vec<Value>> {
    let sql = if user_id.is_some() {
        format!("SELECT * FROM {table} WHERE user_id = ?1")
    } else {
        format!("SELECT * FROM {table}")
    };
    let mut stmt = conn.prepare(&sql)?;
    let columns: Vec<String> = stmt.column_names().into_iter().map(str::to_string).collect();
    let decode = |row: &rusqlite::Row<'_>| -> rusqlite::Result<Value> {
        let mut object = Map::new();
        for (index, name) in columns.iter().enumerate() {
            let value = match row.get_ref(index)? {
                ValueRef::Null => Value::Null,
                ValueRef::Integer(v) => Value::from(v),
                ValueRef::Real(v) => Value::from(v),
                ValueRef::Text(v) => Value::from(String::from_utf8_lossy(v).into_owned()),
                ValueRef::Blob(v) => {
                    Value::from(base64::engine::general_purpose::STANDARD.encode(v))
                }
            };
            object.insert(name.clone(), value);
        }
        Ok(Value::Object(object))
    };
    match user_id {
        Some(uid) => stmt
            .query_map(params![uid], decode)?
            .collect::<rusqlite::Result<Vec<_>>>(),
        None => stmt
            .query_map([], decode)?
            .collect::<rusqlite::Result<Vec<_>>>(),
    }
}

fn export_archive_json(db: &Db, user_id: &str, modules: &[String]) -> Result<Value, AppError> {
    let mut data = Map::new();
    db.with(|conn| {
        for module in modules {
            for &table in module_tables(module).unwrap_or(&[]) {
                let scope = if is_global_table(table) {
                    None
                } else {
                    Some(user_id)
                };
                let rows = read_table_rows(conn, table, scope)?;
                data.insert(table.to_string(), Value::Array(rows));
            }
        }
        Ok(())
    })?;
    Ok(json!({
        "format": ARCHIVE_FORMAT,
        "version": ARCHIVE_VERSION,
        "createdAt": db::now_iso(),
        "modules": modules,
        "data": data,
    }))
}

fn export_archive_to_file(
    db: &Db,
    user_id: &str,
    modules: &[String],
    target: &Path,
) -> Result<PathBuf, AppError> {
    let archive = export_archive_json(db, user_id, modules)?;
    if let Some(parent) = target.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|error| AppError::internal(error.into()))?;
        }
    }
    let text = serde_json::to_string_pretty(&archive)
        .map_err(|error| AppError::internal(error.into()))?;
    std::fs::write(target, text).map_err(|error| AppError::internal(error.into()))?;
    Ok(target.to_path_buf())
}

fn json_to_sql(value: &Value) -> Option<SqlValue> {
    match value {
        Value::Null => Some(SqlValue::Null),
        Value::Bool(flag) => Some(SqlValue::Integer(i64::from(*flag))),
        Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                Some(SqlValue::Integer(int))
            } else {
                number.as_f64().map(SqlValue::Real)
            }
        }
        Value::String(text) => Some(SqlValue::Text(text.clone())),
        Value::Array(_) | Value::Object(_) => None,
    }
}

fn table_columns(conn: &Connection, table: &str) -> rusqlite::Result<HashSet<String>> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let columns = stmt
        .query_map([], |row| row.get::<_, String>(1))?
        .collect::<rusqlite::Result<HashSet<String>>>()?;
    Ok(columns)
}

/// 校验归档格式并找出归档中实际存在的模块（按固定模块顺序）。
fn parse_archive(raw: &str) -> Result<Map<String, Value>, AppError> {
    let value: Value = serde_json::from_str(raw)
        .map_err(|error| AppError::bad_request(format!("归档文件不是有效的 JSON：{error}")))?;
    if value.get("format").and_then(Value::as_str) != Some(ARCHIVE_FORMAT) {
        return Err(AppError::bad_request("归档文件格式标识不正确"));
    }
    if value.get("version").and_then(Value::as_i64) != Some(ARCHIVE_VERSION) {
        return Err(AppError::bad_request("归档文件版本不受支持"));
    }
    let data = value
        .get("data")
        .and_then(Value::as_object)
        .ok_or_else(|| AppError::bad_request("归档文件缺少 data 对象"))?
        .clone();
    Ok(data)
}

fn archive_present_modules(data: &Map<String, Value>) -> Vec<String> {
    ARCHIVE_MODULES
        .iter()
        .filter(|module| {
            module_tables(module)
                .unwrap_or(&[])
                .iter()
                .any(|table| data.get(*table).is_some_and(Value::is_array))
        })
        .map(|module| (*module).to_string())
        .collect()
}

fn validate_archive_rows(data: &Map<String, Value>, modules: &[String]) -> Result<(), AppError> {
    for module in modules {
        for &table in module_tables(module).unwrap_or(&[]) {
            let Some(rows) = data.get(table).and_then(Value::as_array) else {
                continue;
            };
            for (index, row) in rows.iter().enumerate() {
                let object = row.as_object().ok_or_else(|| {
                    AppError::bad_request(format!("表 `{table}` 第 {} 行不是 JSON 对象", index + 1))
                })?;
                for (column, value) in object {
                    if json_to_sql(value).is_none() {
                        return Err(AppError::bad_request(format!(
                            "表 `{table}` 第 {} 行字段 `{column}` 值类型不受支持",
                            index + 1
                        )));
                    }
                }
            }
        }
    }
    Ok(())
}

/// 按行对象列名做参数化 INSERT；`user_id` 为 Some 时强制覆盖为当前登录账号。
fn insert_rows(
    conn: &Connection,
    table: &str,
    rows: &[Value],
    user_id: Option<&str>,
) -> rusqlite::Result<()> {
    let columns = table_columns(conn, table)?;
    for row in rows {
        let Some(object) = row.as_object() else {
            return Err(rusqlite::Error::InvalidQuery);
        };
        let mut entries: Vec<(String, SqlValue)> = Vec::new();
        for (column, value) in object {
            if !columns.contains(column) {
                continue; // 忽略多余列，防止归档列名进入 SQL
            }
            let sql_value = if user_id.is_some() && column == "user_id" {
                SqlValue::Text(user_id.unwrap().to_string())
            } else {
                json_to_sql(value).unwrap_or(SqlValue::Null)
            };
            entries.push((column.clone(), sql_value));
        }
        if user_id.is_some() && !entries.iter().any(|(name, _)| name == "user_id") {
            entries.push((
                "user_id".to_string(),
                SqlValue::Text(user_id.unwrap().to_string()),
            ));
        }
        if entries.is_empty() {
            continue;
        }
        let column_names: Vec<&str> = entries.iter().map(|(name, _)| name.as_str()).collect();
        let placeholders: Vec<String> =
            (1..=entries.len()).map(|index| format!("?{index}")).collect();
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({})",
            column_names.join(", "),
            placeholders.join(", ")
        );
        conn.execute(
            &sql,
            params_from_iter(entries.iter().map(|(_, value)| value.clone())),
        )?;
    }
    Ok(())
}

/// 在单个事务内按请求的模块与归档交集替换数据；任一步失败整体回滚。
fn import_archive_json(
    db: &Db,
    user_id: &str,
    modules: &[String],
    raw: &str,
) -> Result<Vec<String>, AppError> {
    let data = parse_archive(raw)?;
    let present = archive_present_modules(&data);
    let selected: Vec<String> = ARCHIVE_MODULES
        .iter()
        .filter(|module| modules.iter().any(|m| m == *module) && present.iter().any(|m| m == *module))
        .map(|module| (*module).to_string())
        .collect();
    if selected.is_empty() {
        return Err(AppError::bad_request("归档中不包含所选模块的数据"));
    }
    validate_archive_rows(&data, &selected)?;

    db.with(|conn| {
        let tx = conn.transaction()?;
        for module in &selected {
            let tables: Vec<&str> = module_tables(module)
                .unwrap_or(&[])
                .iter()
                .copied()
                .filter(|table| data.get(*table).is_some_and(Value::is_array))
                .collect();

            if module == "documents" {
                // 先删 documents 触发 chunks 级联，再按 documents → chunks 顺序插入。
                if tables.contains(&"documents") {
                    tx.execute("DELETE FROM documents", [])?;
                    tx.execute("DELETE FROM chunks", [])?;
                } else if tables.contains(&"chunks") {
                    tx.execute("DELETE FROM chunks", [])?;
                }
                for &table in &tables {
                    let rows = data[table].as_array().map(Vec::as_slice).unwrap_or(&[]);
                    insert_rows(&tx, table, rows, None)?;
                }
                continue;
            }

            for &table in &tables {
                let rows = data[table].as_array().map(Vec::as_slice).unwrap_or(&[]);
                let scope = if is_global_table(table) {
                    tx.execute(&format!("DELETE FROM {table}"), [])?;
                    None
                } else {
                    tx.execute(
                        &format!("DELETE FROM {table} WHERE user_id = ?1"),
                        params![user_id],
                    )?;
                    Some(user_id)
                };
                insert_rows(&tx, table, rows, scope)?;
            }
        }
        tx.commit()?;
        Ok(selected)
    })
}

/// 单一数据归档接口 `POST /api/data/archive`：按 mode 导出 JSON 归档或按模块导入。
async fn data_archive(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<DataArchiveRequest>,
) -> Result<Json<Value>, AppError> {
    let modules = validate_modules(&request.modules)?;
    match request.mode.as_str() {
        "export" => {
            let raw_target = request
                .target_path
                .as_deref()
                .ok_or_else(|| AppError::bad_request("导出需指定 targetPath"))?;
            let target = state.path_guard.check_export_target(raw_target)?;
            if target.is_dir() {
                return Err(AppError::bad_request("导出目标不能是目录"));
            }
            let db = state.db.clone();
            let export_modules = modules.clone();
            let path = tokio::task::spawn_blocking(move || {
                export_archive_to_file(&db, &user_id, &export_modules, &target)
            })
            .await
            .map_err(|error| {
                AppError::internal(anyhow::anyhow!("archive export task failed: {error}"))
            })??;
            Ok(Json(json!({
                "message": "已导出数据",
                "path": path.to_string_lossy(),
                "modules": modules,
            })))
        }
        "import" => {
            let raw_source = request
                .source_path
                .as_deref()
                .ok_or_else(|| AppError::bad_request("导入需指定 sourcePath"))?;
            let source = state.path_guard.check_restore_source(raw_source)?;
            if !source.is_file() {
                return Err(AppError::bad_request("归档文件不存在"));
            }
            // 先取消在途导入任务并独占写锁，守卫在导入完成后释放（RAII）。
            let _restore_guard = crate::ingest::acquire_restore_write_guard().await?;
            let db = state.db.clone();
            let raw = tokio::task::spawn_blocking(move || std::fs::read_to_string(&source))
                .await
                .map_err(|error| {
                    AppError::internal(anyhow::anyhow!("archive read task failed: {error}"))
                })??;
            let imported = tokio::task::spawn_blocking(move || {
                import_archive_json(&db, &user_id, &modules, &raw)
            })
            .await
            .map_err(|error| {
                AppError::internal(anyhow::anyhow!("archive import task failed: {error}"))
            })??;
            // 数据已替换：BM25 缓存失效，并重载可能随 settings 模块导入的模型配置。
            state.store.invalidate_cache();
            let restored_config =
                ModelConfig::from_env_or_saved(load_saved_model_config(&state.db).as_ref());
            state.configs.replace(restored_config);
            let needs_reindex = imported.iter().any(|module| module == "documents");
            Ok(Json(json!({
                "message": "已导入数据",
                "modules": imported,
                "needsReindex": needs_reindex,
            })))
        }
        _ => Err(AppError::bad_request("mode 必须为 export 或 import")),
    }
}

/// 从数据库读取已保存的模型配置；缺失或损坏返回 `None`（回退环境变量 / 默认值）。
pub fn load_saved_model_config(db: &Db) -> Option<ModelConfig> {
    let raw: Option<String> = db
        .with(|conn| {
            conn.query_row(
                "SELECT value FROM app_settings WHERE key = ?1",
                [SETTINGS_KEY_MODEL],
                |row| row.get(0),
            )
            .optional()
        })
        .ok()
        .flatten();
    raw.and_then(|text| serde_json::from_str::<ModelConfig>(&text).ok())
}

fn port_from_url(url: &str) -> Option<u16> {
    let after_scheme = url.split("://").nth(1).unwrap_or(url);
    let host_port = after_scheme.split('/').next().unwrap_or(after_scheme);
    host_port.rsplit_once(':').and_then(|(_, port)| port.parse().ok())
}

/// 对外只暴露配置地址、模型名与「是否已保存 Key」；不回传任何密钥片段。
fn service_view(cfg: &ServiceConfig) -> Value {
    json!({
        "baseUrl": cfg.base_url,
        "model": cfg.model,
        "hasApiKey": !cfg.api_key.trim().is_empty(),
    })
}

fn env_locked_keys() -> Vec<String> {
    MODEL_ENV_KEYS
        .iter()
        .filter(|key| {
            std::env::var(key)
                .map(|value| !value.trim().is_empty())
                .unwrap_or(false)
        })
        .map(|key| key.to_string())
        .collect()
}

fn settings_payload(state: &AppState) -> Value {
    let config = state.configs.snapshot();
    let defaults = ModelConfig::from_env_or_saved(None);
    let bind_addr = env_or("STUDIA_BIND_ADDR", DEFAULT_BIND_ADDR);
    let backend_port = port_from_url(&format!("http://{bind_addr}"));
    let saved_in_db = load_saved_model_config(&state.db).is_some();

    json!({
        "model": {
            "chat": service_view(&config.chat),
            "embed": service_view(&config.embed),
            "rerank": service_view(&config.rerank),
        },
        "defaults": {
            "chat": { "baseUrl": defaults.chat.base_url, "model": defaults.chat.model },
            "embed": { "baseUrl": defaults.embed.base_url, "model": defaults.embed.model },
            "rerank": { "baseUrl": defaults.rerank.base_url, "model": defaults.rerank.model },
        },
        "ports": {
            "backend": backend_port,
            "chat": port_from_url(&config.chat.base_url),
            "embed": port_from_url(&config.embed.base_url),
            "rerank": port_from_url(&config.rerank.base_url),
        },
        "server": {
            "persisted": saved_in_db,
            "envLocked": env_locked_keys(),
        },
        "knowledge": {
            "embedStale": embed_is_stale(state, &config.embed),
            "chunks": chunk_count(&state.db),
        },
    })
}

async fn get_settings(State(state): State<AppState>) -> Json<Value> {
    Json(settings_payload(&state))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServiceUpdate {
    base_url: Option<String>,
    model: Option<String>,
    /// `None` 表示保持现有 Key 不变；`Some("")` 表示清空 Key。
    api_key: Option<String>,
}

#[derive(Debug, Deserialize)]
struct UpdateSettingsRequest {
    chat: Option<ServiceUpdate>,
    embed: Option<ServiceUpdate>,
    rerank: Option<ServiceUpdate>,
}

fn merge_service(
    current: &ServiceConfig,
    update: &Option<ServiceUpdate>,
    label: &str,
) -> Result<ServiceConfig, AppError> {
    let Some(update) = update else {
        return Ok(current.clone());
    };

    let raw_base = update
        .base_url
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| current.base_url.clone());
    let base_url = llm::normalize_api_base(&raw_base);
    let host_part = base_url
        .split("://")
        .nth(1)
        .unwrap_or("")
        .split('/')
        .next()
        .unwrap_or("");
    if !(base_url.starts_with("http://") || base_url.starts_with("https://"))
        || host_part.is_empty()
        || host_part.contains(char::is_whitespace)
    {
        return Err(AppError::bad_request(format!(
            "{label} 服务地址格式不正确（示例：http://127.0.0.1:9931/v1 或 https://api.example.com/v1）"
        )));
    }

    let model = update
        .model
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| current.model.clone());
    if model.is_empty() {
        return Err(AppError::bad_request(format!("{label} 模型名不能为空")));
    }

    let api_key = match &update.api_key {
        Some(value) => value.trim().to_string(),
        None => current.api_key.clone(),
    };

    Ok(ServiceConfig {
        base_url,
        model,
        api_key,
    })
}

/// 保存设置：写库 + 更新共享配置（客户端与探活立即生效）。
async fn update_settings(
    AuthUser { .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<UpdateSettingsRequest>,
) -> Result<Json<Value>, AppError> {
    let current = state.configs.snapshot();
    let next = ModelConfig {
        chat: merge_service(&current.chat, &request.chat, "对话模型")?,
        embed: merge_service(&current.embed, &request.embed, "嵌入模型")?,
        rerank: merge_service(&current.rerank, &request.rerank, "重排模型")?,
    };

    // 嵌入模型变更保护：本地向量索引固定 1024 维（sqlite-vec 表结构写死），
    // 先用新配置试调一次嵌入服务，维度不符直接拒绝保存；服务不可达则放行（允许离线先改配置）。
    let embed_changed = next.embed.base_url != current.embed.base_url
        || next.embed.model != current.embed.model
        || next.embed.api_key != current.embed.api_key;
    if embed_changed {
        // 维度探测单独使用短超时：不可达地址不能把保存请求卡住几分钟。
        if let Ok(probe) = crate::embedder::Embedder::with_api_key_timeout(
            &next.embed.base_url,
            &next.embed.model,
            &next.embed.api_key,
            std::time::Duration::from_secs(5),
        ) {
            match probe.embed("dimension probe").await {
                Ok(vector) if vector.len() != crate::embedder::EMBEDDING_DIM => {
                    return Err(AppError::bad_request(format!(
                        "嵌入模型输出 {} 维向量，与本地向量索引的 {} 维不兼容",
                        vector.len(),
                        crate::embedder::EMBEDDING_DIM
                    )));
                }
                Ok(_) => {}
                Err(error) => {
                    let message = format!("{error:#}");
                    if message.contains("unexpected embedding dimension") {
                        return Err(AppError::bad_request(format!(
                            "嵌入模型输出维度不是 {}，与本地向量索引不兼容：{message}",
                            crate::embedder::EMBEDDING_DIM
                        )));
                    }
                    tracing::warn!(%message, "embedding probe failed; saving settings without verification");
                }
            }
        }
    }

    // 全部校验完成后再持久化模型配置并热替换内存配置。
    let serialized =
        serde_json::to_string(&next).map_err(|error| AppError::internal(error.into()))?;
    let now = db::now_iso();
    state.db.with(|conn| {
        conn.execute(
            "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![SETTINGS_KEY_MODEL, serialized, now],
        )?;
        Ok(())
    })?;

    state.configs.replace(next);
    tracing::info!("settings updated and persisted to app_settings");

    Ok(Json(settings_payload(&state)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_ports_from_urls() {
        assert_eq!(port_from_url("http://127.0.0.1:9931/v1"), Some(9931));
        assert_eq!(port_from_url("https://api.example.com/v1"), None);
        assert_eq!(port_from_url("127.0.0.1:3001"), Some(3001));
    }

    #[test]
    fn merge_service_normalizes_and_keeps_existing_key() {
        let current = ServiceConfig {
            base_url: "http://127.0.0.1:9931/v1".into(),
            model: "old".into(),
            api_key: "secret-key".into(),
        };
        let update = Some(ServiceUpdate {
            base_url: Some("https://api.example.com".into()),
            model: Some("new-model".into()),
            api_key: None,
        });
        let merged = merge_service(&current, &update, "对话模型").unwrap();
        assert_eq!(merged.base_url, "https://api.example.com/v1");
        assert_eq!(merged.model, "new-model");
        assert_eq!(merged.api_key, "secret-key");
    }

    #[test]
    fn merge_service_rejects_blank_model() {
        let current = ServiceConfig {
            base_url: "http://127.0.0.1:9931/v1".into(),
            model: "old".into(),
            api_key: "local".into(),
        };
        let update = Some(ServiceUpdate {
            base_url: None,
            model: Some("   ".into()),
            api_key: None,
        });
        // 空白模型名回退现有值，不应报错
        assert_eq!(merge_service(&current, &update, "对话模型").unwrap().model, "old");
    }
}
#[cfg(test)]
mod stale_tests {
    use super::*;
    use crate::embedder::EMBEDDING_DIM;
    use crate::store::ChunkRecord;
    use crate::test_util::test_state;

    #[test]
    fn fingerprint_ignores_trailing_slash() {
        let a = ServiceConfig {
            base_url: "http://127.0.0.1:9932/v1/".to_string(),
            model: "bge-m3".to_string(),
            api_key: String::new(),
        };
        let b = ServiceConfig {
            base_url: "http://127.0.0.1:9932/v1".to_string(),
            model: "bge-m3".to_string(),
            api_key: String::new(),
        };
        assert_eq!(embed_fingerprint(&a), embed_fingerprint(&b));
        assert!(embed_fingerprint(&a).contains("bge-m3"));
    }

    #[test]
    fn mark_embed_fingerprint_with_uses_pinned_value_not_current_snapshot() {
        let state = test_state();
        let mut changed = state.configs.snapshot().embed.clone();
        changed.model = "another-embed-model".to_string();
        state.configs.replace({
            let mut cfg = state.configs.snapshot();
            cfg.embed = changed;
            cfg
        });

        let pinned = "http://127.0.0.1:9932/v1|reindex-model-a".to_string();
        mark_embed_fingerprint_with(&state, &pinned);
        assert_eq!(
            load_setting(&state.db, SETTINGS_KEY_KB_FINGERPRINT).as_deref(),
            Some(pinned.as_str()),
            "全局标记必须写入本次重建固定的指纹，而非当前配置快照"
        );
    }

    #[tokio::test]
    async fn embed_stale_flag_tracks_model_changes() {
        let state = test_state();
        let current = state.configs.snapshot().embed.clone();
        // 空知识库：永远不算过期
        assert!(!embed_is_stale(&state, &current));

        let vector = vec![0.0_f32; EMBEDDING_DIM];
        state
            .store
            .append(&[ChunkRecord {
                id: "s-1".to_string(),
                text: "正文".to_string(),
                vector,
                source: "a.md".to_string(),
                chunk_path: "第一章".to_string(),
                collection_id: crate::store::DEFAULT_COLLECTION_ID.to_string(),
            }])
            .await
            .unwrap();

        // 还没有记录过指纹：不误报
        assert!(!embed_is_stale(&state, &current));

        // 摄入 / 重建索引后写入指纹：当前配置不过期，换模型后判定过期
        mark_embed_fingerprint(&state);
        assert!(!embed_is_stale(&state, &current));

        let mut changed = current.clone();
        changed.model = "another-embed-model".to_string();
        assert!(embed_is_stale(&state, &changed));
    }

    #[tokio::test]
    async fn per_document_embed_fingerprint_detects_partial_old_documents() {
        use crate::store::DEFAULT_COLLECTION_ID;

        let state = test_state();
        let model_a = state.configs.snapshot().embed.clone();
        let mut model_b = model_a.clone();
        model_b.model = "another-embed-model".to_string();
        let fp_a = embed_fingerprint(&model_a);
        let fp_b = embed_fingerprint(&model_b);

        let vector = vec![0.0_f32; EMBEDDING_DIM];
        let records: Vec<ChunkRecord> = ["a-1", "b-1"]
            .iter()
            .enumerate()
            .map(|(index, id)| ChunkRecord {
                id: (*id).to_string(),
                text: format!("正文 {id}"),
                vector: vector.clone(),
                source: format!("doc{index}.md"),
                chunk_path: String::new(),
                collection_id: DEFAULT_COLLECTION_ID.to_string(),
            })
            .collect();
        state.store.append(&records).await.unwrap();
        state
            .store
            .set_document_embed_model("doc0.md", DEFAULT_COLLECTION_ID, &fp_a)
            .await
            .unwrap();
        state
            .store
            .set_document_embed_model("doc1.md", DEFAULT_COLLECTION_ID, &fp_a)
            .await
            .unwrap();
        mark_embed_fingerprint(&state);
        assert!(!embed_is_stale(&state, &model_a));

        // 换成模型 B 后只有一份文档改用 B：另一份仍是 A → 必须仍判定过期。
        let mut config_b = state.configs.snapshot();
        config_b.embed = model_b.clone();
        state.configs.replace(config_b);
        state
            .store
            .set_document_embed_model("doc0.md", DEFAULT_COLLECTION_ID, &fp_b)
            .await
            .unwrap();
        assert!(
            embed_is_stale(&state, &model_b),
            "只更新一份文档时，旧模型生成的文档仍应触发 stale"
        );

        // 全量重建：所有分片向量用 B 重写，文档指纹统一为 B，再记录全局指纹 → 不再过期。
        let replaced = state
            .store
            .replace_vectors_for_chunks(
                &[
                    ("a-1".to_string(), DEFAULT_COLLECTION_ID.to_string(), vector.clone()),
                    ("b-1".to_string(), DEFAULT_COLLECTION_ID.to_string(), vector),
                ],
                &fp_b,
            )
            .await
            .unwrap();
        assert_eq!(replaced, 2);
        mark_embed_fingerprint(&state);
        assert!(
            !embed_is_stale(&state, &model_b),
            "全量重建后不应再提示过期"
        );
    }
}

#[cfg(test)]
mod archive_tests {
    use super::*;
    use crate::test_util::{test_state, TestDir};

    fn insert_session(db: &Db, id: &str, user_id: &str, title: &str) {
        db.with(|conn| {
            conn.execute(
                "INSERT INTO chat_sessions (user_id, id, title, pinned, updated_at, data)
                 VALUES (?1, ?2, ?3, 0, 1, '{}')",
                params![user_id, id, title],
            )
        })
        .unwrap();
    }

    fn all_modules() -> Vec<String> {
        ARCHIVE_MODULES.iter().map(|m| (*m).to_string()).collect()
    }

    #[test]
    fn archive_request_accepts_camel_case_fields() {
        let request: DataArchiveRequest = serde_json::from_value(json!({
            "mode": "export",
            "modules": ["documents", "settings"],
            "targetPath": "C:/tmp/studia-archive.json"
        }))
        .unwrap();
        assert_eq!(request.mode, "export");
        assert_eq!(request.modules, vec!["documents", "settings"]);
        assert_eq!(request.target_path.as_deref(), Some("C:/tmp/studia-archive.json"));
        assert!(request.source_path.is_none());
        assert_eq!(validate_modules(&[]).unwrap_err().to_string(), "请至少选择一个数据模块");
        assert!(validate_modules(&["documents".into(), "unknown".into()]).is_err());
        for removed in ["plans", "mistakes", "messages"] {
            assert!(validate_modules(&[removed.into()]).is_err(), "已移除模块 `{removed}` 不应再被接受");
        }
        assert_eq!(
            validate_modules(&["documents".into(), "documents".into(), " ai ".into()]).unwrap(),
            vec!["documents", "ai"]
        );
    }

    #[test]
    fn read_table_rows_encodes_all_sqlite_types() {
        let state = test_state();
        state
            .db
            .with(|conn| {
                conn.execute_batch(
                    "CREATE TABLE archive_types_probe (a INTEGER, b REAL, c TEXT, d BLOB, e TEXT);
                     INSERT INTO archive_types_probe VALUES (NULL, 2.5, '中文', X'0102FF', 'id-1');",
                )
            })
            .unwrap();
        let rows = state
            .db
            .with(|conn| read_table_rows(conn, "archive_types_probe", None))
            .unwrap();
        assert_eq!(rows.len(), 1);
        let object = rows[0].as_object().unwrap();
        assert_eq!(object["a"], Value::Null);
        assert_eq!(object["b"], json!(2.5));
        assert_eq!(object["c"], json!("中文"));
        assert_eq!(
            object["d"],
            json!(base64::engine::general_purpose::STANDARD.encode([1_u8, 2, 255]))
        );
        assert_eq!(object["e"], json!("id-1"));
    }

    #[test]
    fn archive_export_has_expected_structure_and_user_filter() {
        let state = test_state();
        state
            .db
            .with(|conn| {
                conn.execute_batch(
                    "INSERT INTO users (id, username, password_hash, nickname, role, is_disabled, created_at, updated_at)
                     VALUES ('u1','u1','h','U1','user',0,'2026-01-01','2026-01-01'),
                            ('u2','u2','h','U2','user',0,'2026-01-01','2026-01-01');
                     INSERT INTO chat_sessions (user_id, id, title, pinned, updated_at, data)
                     VALUES ('u1','s1','会话A',0,1,'{}'), ('u2','s2','会话B',0,1,'{}');
                     INSERT INTO ai_chats (id, user_id, role, content, created_at)
                     VALUES ('c1','u1','user','问题A','2026-01-01'), ('c2','u2','assistant','答案B','2026-01-01');
                     INSERT INTO documents (id, source, collection_id, indexed_at)
                     VALUES ('d1','a.md','default','2026-01-01');
                     INSERT INTO chunks (id, document_id, text, chunk_path)
                     VALUES ('c1','d1','正文','');
                     INSERT INTO app_settings (key, value, updated_at)
                     VALUES ('k1','v1','2026-01-01');"
                )
            })
            .unwrap();

        let modules = all_modules();
        let archive = export_archive_json(&state.db, "u1", &modules).unwrap();
        assert_eq!(archive["format"], ARCHIVE_FORMAT);
        assert_eq!(archive["version"], ARCHIVE_VERSION);
        assert!(archive["createdAt"].as_str().is_some_and(|s| !s.is_empty()));
        assert_eq!(archive["modules"], json!(modules));

        let data = archive["data"].as_object().unwrap();
        assert_eq!(data.len(), 5, "应只包含知识库、AI 记录与设置相关的 5 张表：{:?}", data.keys());
        for legacy in ["users", "sessions", "study_plans", "mistake_records", "review_records", "messages", "ai_diagnoses"] {
            assert!(data.get(legacy).is_none(), "归档不应包含 `{legacy}`");
        }

        let chats = data["ai_chats"].as_array().unwrap();
        assert_eq!(chats.len(), 1, "用户表只导出当前用户行");
        assert_eq!(chats[0]["user_id"], json!("u1"));
        assert_eq!(chats[0]["content"], json!("问题A"));
        let sessions = data["chat_sessions"].as_array().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(sessions[0]["user_id"], json!("u1"));
        assert_eq!(sessions[0]["title"], json!("会话A"));
        assert_eq!(data["documents"].as_array().unwrap().len(), 1, "documents 导出全表");
        assert_eq!(data["chunks"].as_array().unwrap().len(), 1, "chunks 导出全表");
        assert_eq!(data["app_settings"].as_array().unwrap().len(), 1, "app_settings 导出全表");
    }

    #[test]
    fn archive_import_replaces_selected_modules_and_overrides_user_id() {
        let source = test_state();
        insert_session(&source.db, "s-src", "u1", "源会话");
        source
            .db
            .with(|conn| {
                conn.execute_batch(
                    "INSERT INTO documents (id, source, collection_id, indexed_at)
                     VALUES ('d-src','src.md','default','2026-01-01');
                     INSERT INTO chunks (id, document_id, text, chunk_path)
                     VALUES ('c-src','d-src','源正文','');
                     INSERT INTO app_settings (key, value, updated_at)
                     VALUES ('model_config','{\"tag\":\"src\"}','2026-01-01');"
                )
            })
            .unwrap();
        let raw = serde_json::to_string(
            &export_archive_json(&source.db, "u1", &all_modules()).unwrap(),
        )
        .unwrap();

        let target = test_state();
        insert_session(&target.db, "s-keep-u1", "u1", "保留U1会话");
        insert_session(&target.db, "s-dst-u2", "u2", "目标U2会话");
        target
            .db
            .with(|conn| {
                conn.execute_batch(
                    "INSERT INTO documents (id, source, collection_id, indexed_at)
                     VALUES ('d-dst','dst.md','default','2026-01-01');
                     INSERT INTO chunks (id, document_id, text, chunk_path)
                     VALUES ('c-dst','d-dst','目标正文','');
                     INSERT INTO app_settings (key, value, updated_at)
                     VALUES ('other','keep','2026-01-01');"
                )
            })
            .unwrap();

        // 仅导入 ai：源 u1 的会话导入后归属 u2，其他用户与其他模块不受影响。
        let imported = import_archive_json(&target.db, "u2", &["ai".into()], &raw).unwrap();
        assert_eq!(imported, vec!["ai"]);
        let sessions: Vec<(String, String, String)> = target
            .db
            .with(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT id, user_id, title FROM chat_sessions ORDER BY user_id, id",
                )?;
                let rows = stmt
                    .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?
                    .collect();
                rows
            })
            .unwrap();
        assert_eq!(
            sessions,
            vec![
                ("s-keep-u1".into(), "u1".into(), "保留U1会话".into()),
                ("s-src".into(), "u2".into(), "源会话".into()),
            ]
        );
        let (doc_sources, setting_keys): (Vec<String>, Vec<String>) = target
            .db
            .with(|conn| {
                let mut stmt = conn.prepare("SELECT source FROM documents")?;
                let docs = stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                let mut stmt = conn.prepare("SELECT key FROM app_settings")?;
                let keys = stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                Ok((docs, keys))
            })
            .unwrap();
        assert_eq!(doc_sources, vec!["dst.md"], "未选中的 documents 模块不得被清空");
        assert_eq!(setting_keys, vec!["other"], "未选中的 settings 模块不得被清空");

        // 导入 documents + settings：全表替换，chunks 随 documents 级联清理后按归档重建。
        let imported = import_archive_json(
            &target.db,
            "u2",
            &["settings".into(), "documents".into()],
            &raw,
        )
        .unwrap();
        assert_eq!(imported, vec!["documents", "settings"]);
        let (docs, chunks, settings): (Vec<String>, Vec<String>, Vec<String>) = target
            .db
            .with(|conn| {
                let mut stmt = conn.prepare("SELECT source FROM documents")?;
                let docs = stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                let mut stmt = conn.prepare("SELECT text FROM chunks")?;
                let chunks = stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                let mut stmt = conn.prepare("SELECT key FROM app_settings")?;
                let settings = stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                Ok((docs, chunks, settings))
            })
            .unwrap();
        assert_eq!(docs, vec!["src.md"]);
        assert_eq!(chunks, vec!["源正文"]);
        assert_eq!(settings, vec!["model_config"]);
    }

    #[test]
    fn archive_file_roundtrip_paths_and_validation() {
        let dir = TestDir::new("archive_roundtrip");
        let export_dir = TestDir::new("archive_export_out");
        let db_path = dir.join("studia.db");
        let db = Db::open(db_path.to_str().unwrap()).unwrap();
        insert_session(&db, "s1", "u1", "会话一");

        // 数据目录受路径守卫保护，归档文件需导出到数据目录之外。
        let target = export_dir.join("studia-archive.json");
        let modules = vec!["ai".to_string()];
        let saved = export_archive_to_file(&db, "u1", &modules, &target).unwrap();
        assert_eq!(saved, target);
        let raw = std::fs::read_to_string(&target).unwrap();
        let parsed: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed["format"], "studia-archive");
        assert_eq!(parsed["data"]["chat_sessions"].as_array().unwrap().len(), 1);

        let guard = crate::path_guard::PathGuard::new(Some(&db_path), Some(&dir.join("backups")));
        assert!(guard.check_export_target(target.to_str().unwrap()).is_ok());
        assert!(guard.check_restore_source(target.to_str().unwrap()).is_ok());
        assert!(guard.check_restore_source(db_path.to_str().unwrap()).is_err());

        db.with(|conn| conn.execute("DELETE FROM chat_sessions", [])).unwrap();
        let imported = import_archive_json(&db, "u2", &modules, &raw).unwrap();
        assert_eq!(imported, vec!["ai"]);
        let user_id: String = db
            .with(|conn| {
                conn.query_row(
                    "SELECT user_id FROM chat_sessions WHERE id = 's1'",
                    [],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert_eq!(user_id, "u2", "跨账号导入必须强制改写 user_id");

        // 格式 / 版本 / data / 模块交集 / 字段类型校验
        assert!(import_archive_json(&db, "u2", &modules, "not json").is_err());
        assert!(import_archive_json(&db, "u2", &modules, &raw.replace("studia-archive", "other")).is_err());
        assert!(import_archive_json(&db, "u2", &modules, &raw.replace("\"version\": 1", "\"version\": 2")).is_err());
        assert!(import_archive_json(&db, "u2", &modules, &raw.replace("\"data\"", "\"payload\"")).is_err());
        assert!(import_archive_json(&db, "u2", &["documents".into()], &raw).is_err());
        let bad_title = raw.replace("\"title\": \"会话一\"", "\"title\": [1, 2]");
        assert_ne!(bad_title, raw);
        assert!(import_archive_json(&db, "u2", &modules, &bad_title).is_err());
        drop(db);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn archive_import_rolls_back_entire_transaction_on_failure() {
        let state = test_state();
        insert_session(&state.db, "s-keep", "u1", "保留会话");
        state
            .db
            .with(|conn| {
                conn.execute_batch(
                    "INSERT INTO documents (id, source, collection_id, indexed_at)
                     VALUES ('d1','a.md','default','2026-01-01');
                     INSERT INTO chunks (id, document_id, text, chunk_path)
                     VALUES ('c1','d1','正文','');"
                )
            })
            .unwrap();

        // 文档先被替换并成功写入；随后导入 AI 会话时第二条主键冲突 → 两个模块都应整体回滚。
        let broken = json!({
            "format": "studia-archive",
            "version": 1,
            "modules": ["documents", "ai"],
            "data": {
                "documents": [
                    {"id": "d-new", "source": "new.md", "collection_id": "default", "indexed_at": "2026-01-01"}
                ],
                "chunks": [
                    {"id": "c-new", "document_id": "d-new", "text": "新正文", "chunk_path": ""}
                ],
                "chat_sessions": [
                    {"user_id": "u1", "id": "s-new", "title": "新会话", "pinned": 0, "updated_at": 1, "data": "{}"},
                    {"user_id": "u1", "id": "s-new", "title": "重复主键", "pinned": 0, "updated_at": 1, "data": "{}"}
                ]
            }
        });
        assert!(
            import_archive_json(&state.db, "u1", &["documents".into(), "ai".into()], &broken.to_string())
                .is_err()
        );
        let (doc_sources, chunk_texts, sessions): (Vec<String>, Vec<String>, Vec<String>) = state
            .db
            .with(|conn| {
                let mut stmt = conn.prepare("SELECT source FROM documents")?;
                let docs = stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                let mut stmt = conn.prepare("SELECT text FROM chunks")?;
                let chunks = stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                let mut stmt = conn.prepare("SELECT id FROM chat_sessions")?;
                let sessions = stmt.query_map([], |row| row.get(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
                Ok((docs, chunks, sessions))
            })
            .unwrap();
        assert_eq!(doc_sources, vec!["a.md"]);
        assert_eq!(chunk_texts, vec!["正文"]);
        assert_eq!(sessions, vec!["s-keep"]);
    }
}