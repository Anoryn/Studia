//! 设置中心（GET/PUT /api/settings）与数据备份（/api/data/backups）：模型配置落库并热生效；
//! 换嵌入模型时校验维度并提示重建向量索引。

use axum::{
    extract::State,
    routing::{get, post},
    Json, Router,
};
use rusqlite::OptionalExtension;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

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

/// 把当前嵌入配置指纹写入 `app_settings`（测试 / 非重建场景使用）。
/// 单文档摄入不再调用它：每份文档的模型指纹记录在 `documents.embed_model`。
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

/// 学习偏好（提醒开关 / 每日提醒时间 / 默认专注时长）在 `app_settings` 中的 key。
pub const SETTINGS_KEY_STUDY_PREFS: &str = "study_prefs";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StudyPrefs {
    pub reminders_enabled: bool,
    /// 本地时间 HH:MM；每日类提醒只在当前时间达到该时刻后才生成。
    pub reminder_time: String,
    /// 打卡页默认专注时长（分钟）。
    pub focus_minutes: i64,
}

impl Default for StudyPrefs {
    fn default() -> Self {
        Self {
            reminders_enabled: true,
            reminder_time: "20:00".to_string(),
            focus_minutes: 60,
        }
    }
}

impl StudyPrefs {
    /// 校验提交值：提醒时间必须为合法 HH:MM，专注时长收敛到 5–240 分钟。
    fn validate(mut self) -> Result<Self, AppError> {
        if !valid_hhmm(&self.reminder_time) {
            return Err(AppError::bad_request("提醒时间格式应为 HH:MM（例如 20:00）"));
        }
        self.focus_minutes = self.focus_minutes.clamp(5, 240);
        Ok(self)
    }

    /// 读库容错：脏数据回退默认值，不因设置损坏阻塞业务。
    fn normalized(mut self) -> Self {
        if !valid_hhmm(&self.reminder_time) {
            self.reminder_time = Self::default().reminder_time;
        }
        self.focus_minutes = self.focus_minutes.clamp(5, 240);
        self
    }
}

fn valid_hhmm(value: &str) -> bool {
    let bytes = value.as_bytes();
    if bytes.len() != 5 || bytes[2] != b':' {
        return false;
    }
    if !bytes[..2].iter().all(u8::is_ascii_digit) || !bytes[3..].iter().all(u8::is_ascii_digit) {
        return false;
    }
    let hour = value[..2].parse::<u32>().unwrap_or(99);
    let minute = value[3..].parse::<u32>().unwrap_or(99);
    hour < 24 && minute < 60
}

/// 读取学习偏好；未保存或损坏时返回默认值。
pub fn load_study_prefs(db: &Db) -> StudyPrefs {
    load_setting(db, SETTINGS_KEY_STUDY_PREFS)
        .and_then(|raw| serde_json::from_str::<StudyPrefs>(&raw).ok())
        .map(StudyPrefs::normalized)
        .unwrap_or_default()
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

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/settings", get(get_settings).put(update_settings))
        .route("/api/data/backups", get(list_backups).post(create_backup))
        .route("/api/data/backups/restore", post(restore_backup))
        .route("/api/data/backups/export", post(export_backup))
}

#[derive(Debug, Deserialize)]
struct RestoreBackupRequest {
    /// 备份目录内的文件名（`manual-*.db` / `studia-*.db` 等）。
    name: Option<String>,
    /// 或者任意位置的 `.db` 快照绝对路径（外带备份恢复）。
    path: Option<String>,
}

/// 从快照恢复：从备份列表选或从外部文件恢复；恢复前服务端会自动留一份 `pre-restore-*.db`。
async fn restore_backup(
    AuthUser { .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<RestoreBackupRequest>,
) -> Result<Json<Value>, AppError> {
    let source = match (request.name.as_deref().map(str::trim), request.path.as_deref().map(str::trim)) {
        (Some(name), _) if !name.is_empty() => {
            if name.contains(['/', '\\', ':']) || name.contains("..") || !name.ends_with(".db") {
                return Err(AppError::bad_request("备份名称无效"));
            }
            let dir = state
                .db
                .backups_dir()
                .ok_or_else(|| AppError::bad_request("当前数据库不支持备份恢复"))?;
            let candidate = dir.join(name);
            if !candidate.is_file() {
                return Err(AppError::bad_request("备份文件不存在"));
            }
            candidate
        }
        (_, Some(path)) if !path.is_empty() => {
            // 外带恢复：允许任意位置的 .db 快照，但拒绝把数据库本体当恢复源（自我覆盖）。
            let candidate = state.path_guard.check_restore_source(path)?;
            if !candidate.is_file() {
                return Err(AppError::bad_request("所选文件不存在"));
            }
            candidate
        }
        _ => return Err(AppError::bad_request("请指定要恢复的备份")),
    };
    let label = source
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default();
    // 恢复前先取消在途导入任务并阻止新导入，再独占写锁等待当前写入/重建收尾；
    // 守卫在恢复完成后才释放，保证旧任务不会向恢复后的数据库继续写入。
    let _restore_guard = crate::ingest::acquire_restore_write_guard().await?;
    let db = state.db.clone();
    let source_for_task = source.clone();
    tokio::task::spawn_blocking(move || db.restore_from(&source_for_task))
        .await
        .map_err(|error| AppError::internal(anyhow::anyhow!("restore task failed: {error}")))?
        .map_err(AppError::internal)?;
    // 库内容已被整体替换：让 BM25 缓存失效，下次检索自动重建；
    // 同时重新加载恢复出来的模型配置，避免运行期继续沿用恢复前的内存配置。
    state.store.invalidate_cache();
    let restored_config = ModelConfig::from_env_or_saved(load_saved_model_config(&state.db).as_ref());
    state.configs.replace(restored_config);
    tracing::info!(backup = %label, "database restored from backup snapshot");
    Ok(Json(json!({ "message": "已从备份恢复", "restored": label })))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ExportBackupRequest {
    name: String,
    target_path: String,
}

/// 导出备份：把 `backups/` 里的快照复制到用户选择的位置（如 U 盘 / 网盘目录）。
async fn export_backup(
    AuthUser { .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<ExportBackupRequest>,
) -> Result<Json<Value>, AppError> {
    let name = request.name.trim().to_string();
    // 保留自选导出位置，但拒绝系统目录 / 启动项 / 数据库本体 / 备份目录等危险目标。
    let target = state.path_guard.check_export_target(&request.target_path)?;
    let db = state.db.clone();
    let saved = tokio::task::spawn_blocking(move || db.export_backup(&name, &target))
        .await
        .map_err(|error| AppError::internal(anyhow::anyhow!("export task failed: {error}")))?
        .map_err(AppError::internal)?;
    tracing::info!(path = %saved.display(), "backup snapshot exported");
    Ok(Json(json!({ "message": "已导出备份", "path": saved.to_string_lossy() })))
}

/// 备份列表：自动（每日 / 每周 / 迁移前）与手动快照，新 → 旧。
async fn list_backups(
    _auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let items = state.db.list_backups().map_err(AppError::internal)?;
    let dir = state
        .db
        .backups_dir()
        .map(|path| path.to_string_lossy().into_owned());
    Ok(Json(json!({ "dir": dir, "items": items })))
}

/// 立即备份：`VACUUM INTO backups/manual-时间戳.db`。
/// `VACUUM INTO` 是同步的重 I/O，放到阻塞线程池执行，避免卡住 tokio worker 与其他请求。
async fn create_backup(
    _auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let db = state.db.clone();
    let item = tokio::task::spawn_blocking(move || db.backup_now())
        .await
        .map_err(|error| AppError::internal(anyhow::anyhow!("backup task failed: {error}")))?
        .map_err(AppError::internal)?;
    Ok(Json(json!({ "item": item })))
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
        "study": load_study_prefs(&state.db),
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
    study: Option<StudyPrefs>,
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

    // 先完成全部校验，再在同一事务里写入模型配置与学习偏好，最后热替换内存配置。
    // 否则 study 非法时会返回 400，但模型配置已经被写入并生效。
    let study_update = match request.study {
        Some(study) => Some(study.validate()?),
        None => None,
    };
    let serialized =
        serde_json::to_string(&next).map_err(|error| AppError::internal(error.into()))?;
    let serialized_study = study_update
        .as_ref()
        .map(serde_json::to_string)
        .transpose()
        .map_err(|error| AppError::internal(error.into()))?;
    let now = db::now_iso();
    state.db.with(|conn| {
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
            rusqlite::params![SETTINGS_KEY_MODEL, serialized, now],
        )?;
        if let Some(study_json) = &serialized_study {
            tx.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                rusqlite::params![SETTINGS_KEY_STUDY_PREFS, study_json, now],
            )?;
        }
        tx.commit()?;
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
    fn study_prefs_validate_and_fallback() {
        assert!(valid_hhmm("00:00") && valid_hhmm("23:59") && valid_hhmm("20:00"));
        assert!(!valid_hhmm("24:00") && !valid_hhmm("9:00") && !valid_hhmm("20:60") && !valid_hhmm("ab:cd"));

        let ok = StudyPrefs { reminders_enabled: false, reminder_time: "07:30".into(), focus_minutes: 25 }
            .validate()
            .unwrap();
        assert_eq!(ok.focus_minutes, 25);
        assert!(!ok.reminders_enabled);

        // 专注时长越界被收敛
        let clamped = StudyPrefs { reminders_enabled: true, reminder_time: "20:00".into(), focus_minutes: 9999 }
            .validate()
            .unwrap();
        assert_eq!(clamped.focus_minutes, 240);

        // 非法时间被拒绝
        let bad = StudyPrefs { reminders_enabled: true, reminder_time: "25:99".into(), focus_minutes: 60 };
        assert!(bad.validate().is_err());

        // 读库容错回退默认值
        let dirty = StudyPrefs { reminders_enabled: true, reminder_time: "bad".into(), focus_minutes: 1 }.normalized();
        assert_eq!(dirty.reminder_time, "20:00");
        assert_eq!(dirty.focus_minutes, 5);
    }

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
