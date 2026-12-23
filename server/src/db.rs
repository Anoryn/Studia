//! SQLite 本地数据层：单文件存知识库与账号、学习数据、设置；WAL + 只读连接池，
//! PRAGMA user_version 迁移，启动时自动生成每日 / 每周快照备份。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;

use rusqlite::{params, Connection, OptionalExtension};

use crate::embedder::EMBEDDING_DIM;
use crate::error::AppError;

/// 当前库结构版本（`PRAGMA user_version`）。
/// v0 → v1：旧 `chunks(vector BLOB)` 升级为 documents / chunks / chunk_vectors(vec0)；
/// v1 → v2：新增 `chat_sessions`；v2 → v3：复习记录加入 SM-2 字段；
/// v3 → v4：`chat_sessions` 主键改为 `(user_id, id)`，支持不同账号使用相同会话 id；
/// v4 → v5：`documents` 新增 `embed_model`，按文档记录生成向量时的嵌入模型指纹。
pub const SCHEMA_VERSION: i64 = 5;

/// 数据库文件旁自动备份目录名。
const BACKUP_DIR: &str = "backups";
const DAILY_BACKUP_KEEP: usize = 7;
const WEEKLY_BACKUP_KEEP: usize = 4;
/// 手动快照（`manual-*.db`）最多保留的份数，避免无限累积。
const MANUAL_BACKUP_KEEP: usize = 10;
const READ_POOL_SIZE: usize = 4;

const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS users (
    id            TEXT PRIMARY KEY,
    username      TEXT NOT NULL UNIQUE,
    password_hash TEXT NOT NULL,
    nickname      TEXT NOT NULL,
    avatar_url    TEXT,
    role          TEXT NOT NULL DEFAULT 'user',
    is_disabled   INTEGER NOT NULL DEFAULT 0,
    created_at    TEXT NOT NULL,
    updated_at    TEXT NOT NULL
);

CREATE TABLE IF NOT EXISTS sessions (
    token      TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL,
    expires_at TEXT NOT NULL,
    created_at TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_sessions_user ON sessions(user_id);

CREATE TABLE IF NOT EXISTS study_plans (
    id             TEXT PRIMARY KEY,
    user_id        TEXT NOT NULL,
    name           TEXT NOT NULL,
    start_date     TEXT NOT NULL,
    end_date       TEXT NOT NULL,
    daily_tasks    TEXT NOT NULL DEFAULT '',
    knowledge_tags TEXT NOT NULL DEFAULT '',
    status         TEXT NOT NULL DEFAULT 'in_progress',
    created_at     TEXT NOT NULL,
    updated_at     TEXT NOT NULL,
    deleted_at     TEXT
);
CREATE INDEX IF NOT EXISTS idx_plan_user ON study_plans(user_id, status);

CREATE TABLE IF NOT EXISTS plan_tasks (
    id           TEXT PRIMARY KEY,
    user_id      TEXT NOT NULL,
    plan_id      TEXT NOT NULL,
    title        TEXT NOT NULL,
    description  TEXT,
    task_date    TEXT,
    sort_order   INTEGER NOT NULL DEFAULT 0,
    completed    INTEGER NOT NULL DEFAULT 0,
    completed_at TEXT,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    deleted_at   TEXT
);
CREATE INDEX IF NOT EXISTS idx_task_user_plan ON plan_tasks(user_id, plan_id, sort_order);

CREATE TABLE IF NOT EXISTS checkin_records (
    id              TEXT PRIMARY KEY,
    user_id         TEXT NOT NULL,
    plan_id         TEXT NOT NULL,
    status          TEXT NOT NULL,
    study_duration  INTEGER NOT NULL DEFAULT 0,
    weak_points     TEXT,
    remark          TEXT,
    date            TEXT NOT NULL,
    is_supplement   INTEGER NOT NULL DEFAULT 0,
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    deleted_at      TEXT,
    UNIQUE(user_id, plan_id, date)
);
CREATE INDEX IF NOT EXISTS idx_checkin_user_date ON checkin_records(user_id, date);

CREATE TABLE IF NOT EXISTS weak_points (
    id         TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL,
    name       TEXT NOT NULL,
    category   TEXT NOT NULL DEFAULT 'default',
    frequency  INTEGER NOT NULL DEFAULT 0,
    level      INTEGER NOT NULL DEFAULT 1,
    status     TEXT NOT NULL DEFAULT 'open',
    created_at TEXT NOT NULL,
    updated_at TEXT NOT NULL,
    deleted_at TEXT,
    UNIQUE(user_id, name)
);

CREATE TABLE IF NOT EXISTS ai_chats (
    id              TEXT PRIMARY KEY,
    user_id         TEXT NOT NULL,
    role            TEXT NOT NULL,
    content         TEXT NOT NULL,
    knowledge_point TEXT,
    citations       TEXT,
    created_at      TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_ai_chat_user ON ai_chats(user_id, created_at);

CREATE TABLE IF NOT EXISTS ai_diagnoses (
    id         TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL,
    plan_id    TEXT NOT NULL,
    title      TEXT NOT NULL,
    content    TEXT NOT NULL,
    data       TEXT,
    created_at TEXT NOT NULL,
    deleted_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_ai_diag_user ON ai_diagnoses(user_id, created_at);

CREATE TABLE IF NOT EXISTS messages (
    id         TEXT PRIMARY KEY,
    user_id    TEXT NOT NULL,
    type       TEXT NOT NULL,
    title      TEXT NOT NULL,
    content    TEXT NOT NULL,
    read       INTEGER NOT NULL DEFAULT 0,
    related_id TEXT,
    created_at TEXT NOT NULL,
    deleted_at TEXT
);
CREATE INDEX IF NOT EXISTS idx_message_user ON messages(user_id, read, created_at);

-- 错题本（移植自 exam-prep 的 mistake_records）
CREATE TABLE IF NOT EXISTS mistake_records (
    id              TEXT PRIMARY KEY,
    user_id         TEXT NOT NULL,
    plan_id         TEXT,
    weak_point_name TEXT,
    title           TEXT NOT NULL,
    content         TEXT NOT NULL,
    answer          TEXT,
    analysis        TEXT,
    tags            TEXT,
    status          TEXT NOT NULL DEFAULT 'open',
    created_at      TEXT NOT NULL,
    updated_at      TEXT NOT NULL,
    deleted_at      TEXT
);
CREATE INDEX IF NOT EXISTS idx_mistake_user ON mistake_records(user_id, status);

-- 复习记录（移植自 exam-prep 的 review_records）
CREATE TABLE IF NOT EXISTS review_records (
    id           TEXT PRIMARY KEY,
    user_id      TEXT NOT NULL,
    plan_id      TEXT,
    title        TEXT NOT NULL,
    content      TEXT NOT NULL,
    weak_points  TEXT,
    action_items TEXT,
    review_date  TEXT NOT NULL,
    status       TEXT NOT NULL DEFAULT 'pending',
    interval_days INTEGER NOT NULL DEFAULT 1,
    ease         REAL NOT NULL DEFAULT 2.5,
    review_count INTEGER NOT NULL DEFAULT 0,
    created_at   TEXT NOT NULL,
    updated_at   TEXT NOT NULL,
    deleted_at   TEXT
);
CREATE INDEX IF NOT EXISTS idx_review_user ON review_records(user_id, review_date);

-- 应用设置（设置中心落库：模型服务地址 / 模型名 / API Key 等，按 key 存 JSON）
CREATE TABLE IF NOT EXISTS app_settings (
    key        TEXT PRIMARY KEY,
    value      TEXT NOT NULL,
    updated_at TEXT NOT NULL
);
"#;

/// v2：对话页会话的服务端持久化（`data` 为前端 Session JSON 整包）。
/// v4 起主键为 `(user_id, id)`：会话 id 由前端生成，不同账号可能产生相同 id，
/// 使用全局单列主键会让后一个账号的写入静默失败。
const CHAT_SESSIONS_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS chat_sessions (
    user_id    TEXT NOT NULL,
    id         TEXT NOT NULL,
    title      TEXT NOT NULL DEFAULT '',
    pinned     INTEGER NOT NULL DEFAULT 0,
    updated_at INTEGER NOT NULL,
    data       TEXT NOT NULL,
    PRIMARY KEY (user_id, id)
);
CREATE INDEX IF NOT EXISTS idx_chat_sessions_user ON chat_sessions(user_id, updated_at);
"#;

/// 知识库三层结构（v1）。
///
/// - `documents` 以 `(source, collection_id)` 唯一标识一份文档，记录 sha256 / 嵌入维度等元数据；
/// - `chunks` 只存正文与标题路径，随文档级联删除；
/// - `chunk_vectors` 是 sqlite-vec `vec0` 虚表：TEXT 主键 + `collection_id` 分区键 + float[1024]。
///   向量只存在这里一份；KNN 由 SQLite 扩展内完成（SIMD 暴力扫描，几万切片毫秒级）。
const KB_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS documents (
    id              TEXT PRIMARY KEY,
    source          TEXT NOT NULL,
    collection_id   TEXT NOT NULL DEFAULT 'default',
    sha256          TEXT,
    size_bytes      INTEGER,
    mime            TEXT,
    embedding_dim   INTEGER,
    embed_model     TEXT,
    indexed_at      TEXT NOT NULL DEFAULT '',
    UNIQUE (source, collection_id)
);
CREATE INDEX IF NOT EXISTS idx_documents_collection ON documents(collection_id);
CREATE INDEX IF NOT EXISTS idx_documents_source ON documents(source);

CREATE TABLE IF NOT EXISTS chunks (
    id          TEXT PRIMARY KEY,
    document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
    text        TEXT NOT NULL,
    chunk_path  TEXT NOT NULL DEFAULT ''
);
CREATE INDEX IF NOT EXISTS idx_chunks_document ON chunks(document_id);

CREATE VIRTUAL TABLE IF NOT EXISTS chunk_vectors USING vec0(
    chunk_id      TEXT PRIMARY KEY,
    collection_id TEXT partition key,
    embedding     float[1024]
);
"#;

/// 整个进程只注册一次 sqlite-vec 扩展；`sqlite3_auto_extension` 对之后打开的每个连接生效。
fn register_vec_extension() {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| unsafe {
        rusqlite::ffi::sqlite3_auto_extension(Some(std::mem::transmute(
            sqlite_vec::sqlite3_vec_init as *const (),
        )));
    });
}

/// 连接级 PRAGMA：写连接开 WAL + NORMAL，读写共用 busy_timeout / 缓存 / mmap。
fn apply_pragmas(conn: &Connection, writable: bool) {
    let _ = conn.busy_timeout(Duration::from_millis(5000));
    let _ = conn.pragma_update(None, "cache_size", -20000_i64);
    let _ = conn.pragma_update(None, "temp_store", "MEMORY");
    let _ = conn.pragma_update(None, "mmap_size", 268_435_456_i64);
    let _ = conn.pragma_update(None, "foreign_keys", "ON");
    if writable {
        // 内存库不支持 WAL，失败可忽略。
        let _ = conn.pragma_update(None, "journal_mode", "WAL");
        let _ = conn.pragma_update(None, "synchronous", "NORMAL");
    } else {
        let _ = conn.pragma_update(None, "query_only", "ON");
    }
}

#[derive(Clone)]
pub struct Db {
    /// 写连接（所有写操作串行经过它）。
    conn: Arc<Mutex<Connection>>,
    /// 只读连接池（WAL 下可与写并发）；内存库为空，读会回落到写连接。
    reads: Arc<Vec<Mutex<Connection>>>,
    next_read: Arc<AtomicUsize>,
    /// 数据库文件路径（内存库为 None）；备份接口据此定位 `<db 目录>/backups`。
    path: Option<Arc<PathBuf>>,
}

/// 一份自动 / 手动备份的元信息（设置页数据备份列表用）。
#[derive(Debug, Clone, serde::Serialize)]
pub struct BackupEntry {
    pub name: String,
    pub size_bytes: u64,
    /// 修改时间（本地时间 `YYYY-MM-DD HH:MM:SS`）。
    pub modified: String,
}

impl Db {
    /// 打开（必要时创建）SQLite 文件：PRAGMA → 完整性快检 → 迁移（迁移前备份）→ 每日快照 → 读池。
    pub fn open(path: &str) -> anyhow::Result<Self> {
        register_vec_extension();
        let is_memory = path == ":memory:" || path.starts_with("file::memory:");
        let db_path = if is_memory { None } else { Some(PathBuf::from(path)) };

        if let Some(path) = &db_path {
            if let Some(parent) = path.parent() {
                if !parent.as_os_str().is_empty() {
                    std::fs::create_dir_all(parent)?;
                }
            }
        }

        let existed_non_empty = db_path
            .as_ref()
            .and_then(|p| std::fs::metadata(p).ok())
            .map(|meta| meta.len() > 0)
            .unwrap_or(false);

        let conn = Connection::open(path)?;
        apply_pragmas(&conn, true);

        match conn.query_row("PRAGMA quick_check", [], |row| row.get::<_, String>(0)) {
            Ok(result) if result.eq_ignore_ascii_case("ok") => {}
            Ok(result) => tracing::warn!(result = %result, "sqlite quick_check reported problems"),
            Err(error) => tracing::warn!(%error, "sqlite quick_check failed to run"),
        }

        let from_version: i64 = conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap_or(0);

        if let (Some(path), true) = (&db_path, existed_non_empty) {
            if from_version < SCHEMA_VERSION {
                match backup_to(path, &conn, &format!("pre-migrate-v{from_version}")) {
                    Ok(dest) => tracing::info!(path = %dest.display(), from_version, "pre-migration sqlite backup written"),
                    Err(error) => tracing::warn!(%error, "pre-migration sqlite backup failed"),
                }
            }
        }

        if migrate_connection(&conn, from_version)? {
            tracing::info!(from_version, to_version = SCHEMA_VERSION, "sqlite schema migrated");
        }

        // 过期会话令牌顺手清理，避免 sessions 表长期只增不减。
        match cleanup_expired_sessions(&conn) {
            Ok(0) => {}
            Ok(removed) => tracing::info!(removed, "expired sessions cleaned up"),
            Err(error) => tracing::warn!(%error, "failed to clean expired sessions"),
        }

        if let Some(path) = &db_path {
            if let Err(error) = daily_backup(path, &conn) {
                tracing::warn!(%error, "daily sqlite backup failed");
            }
        }

        let reads = match &db_path {
            Some(path) => open_read_pool(path)?,
            None => Vec::new(),
        };

        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            reads: Arc::new(reads),
            next_read: Arc::new(AtomicUsize::new(0)),
            path: db_path.map(Arc::new),
        })
    }

    /// 测试用内存库。
    #[allow(dead_code)]
    pub fn open_in_memory() -> anyhow::Result<Self> {
        register_vec_extension();
        let conn = Connection::open_in_memory()?;
        // 内存库没有 WAL（设置会被忽略），其余写连接 PRAGMA 照常生效。
        apply_pragmas(&conn, true);
        migrate_connection(&conn, 0)?;
        Ok(Self {
            conn: Arc::new(Mutex::new(conn)),
            reads: Arc::new(Vec::new()),
            next_read: Arc::new(AtomicUsize::new(0)),
            path: None,
        })
    }

    /// 在写连接上执行一段同步数据库操作，把 rusqlite 错误转成 500。
    pub fn with<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> Result<T, AppError> {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| AppError::internal(anyhow::anyhow!("db mutex poisoned")))?;
        f(&mut guard).map_err(|error| AppError::internal(anyhow::Error::new(error)))
    }

    /// 同 `with`，但保留 `anyhow::Result`（存储层 `store.rs` 使用，错误不转 HTTP 状态码）。
    pub fn with_conn<T>(
        &self,
        f: impl FnOnce(&mut Connection) -> rusqlite::Result<T>,
    ) -> anyhow::Result<T> {
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("db mutex poisoned"))?;
        f(&mut guard).map_err(anyhow::Error::new)
    }

    /// 在读连接池上执行只读查询（轮询选连接）；内存库回落到写连接。
    pub fn with_read_conn<T>(
        &self,
        f: impl FnOnce(&Connection) -> rusqlite::Result<T>,
    ) -> anyhow::Result<T> {
        if self.reads.is_empty() {
            let guard = self
                .conn
                .lock()
                .map_err(|_| anyhow::anyhow!("db mutex poisoned"))?;
            return f(&guard).map_err(anyhow::Error::new);
        }
        let index = self.next_read.fetch_add(1, Ordering::Relaxed) % self.reads.len();
        let guard = self.reads[index]
            .lock()
            .map_err(|_| anyhow::anyhow!("db read mutex poisoned"))?;
        f(&guard).map_err(anyhow::Error::new)
    }

    /// 数据库文件路径（内存库返回 None）。路径守卫据此拦截对数据库本体的覆盖。
    pub fn db_path(&self) -> Option<&Path> {
        self.path.as_ref().map(|path| path.as_path())
    }

    /// 自动备份所在目录（内存库返回 None）。
    pub fn backups_dir(&self) -> Option<PathBuf> {
        self.path.as_ref().map(|path| backup_dir_for(path))
    }

    /// 立即生成一份手动备份 `manual-YYYYMMDD-HHMMSS.mmm.db`（毫秒时间戳，避免同一秒连续备份覆盖；只保留最近 `MANUAL_BACKUP_KEEP` 份）。
    pub fn backup_now(&self) -> anyhow::Result<BackupEntry> {
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("内存数据库不支持备份"))?;
        let dest = {
            let guard = self
                .conn
                .lock()
                .map_err(|_| anyhow::anyhow!("db mutex poisoned"))?;
            backup_to(path, &guard, "manual")?
        };
        if let Some(dir) = dest.parent() {
            let _ = prune_backups(dir, "manual-", MANUAL_BACKUP_KEEP);
        }
        tracing::info!(path = %dest.display(), "manual sqlite snapshot written");
        Ok(entry_from_path(&dest))
    }

    /// 用指定快照覆盖当前数据库（SQLite Online Backup API，在线恢复，无需停进程）。
    ///
    /// 安全流程：
    /// 1. 把备份复制到系统临时目录，在临时副本上做完整校验（quick_check、Studia 表结构）与迁移；
    ///    校验失败直接中止，绝不触碰线上库；
    /// 2. 为线上库生成 `pre-restore-*.db` 快照，失败则中止恢复；
    /// 3. 用 Backup API 把已迁移的临时副本写入线上库，并校验 quick_check / user_version；
    /// 4. 任一步在覆盖后失败，自动从 `pre-restore-*.db` 回滚并返回带回滚结果的错误。
    pub fn restore_from(&self, source: &Path) -> anyhow::Result<()> {
        register_vec_extension();
        let path = self
            .path
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("内存数据库不支持恢复"))?;
        if !source.is_file() {
            anyhow::bail!("备份文件不存在：{}", source.display());
        }

        // 1) 在临时目录的副本上校验 + 迁移，任何失败都不影响线上库。
        let temp_dir = TempRestoreDir(std::env::temp_dir().join(format!(
            "studia-restore-{}-{}",
            std::process::id(),
            new_id()
        )));
        std::fs::create_dir_all(&temp_dir.0)
            .map_err(|error| anyhow::anyhow!("无法创建恢复临时目录：{error}"))?;
        let temp_path = temp_dir.0.join("restore-copy.db");
        std::fs::copy(source, &temp_path)
            .map_err(|error| anyhow::anyhow!("无法复制备份文件到临时目录：{error}"))?;

        let temp_conn = Connection::open(&temp_path)
            .map_err(|error| anyhow::anyhow!("无法打开备份临时副本：{error}"))?;
        apply_pragmas(&temp_conn, true);
        let check: String = temp_conn
            .query_row("PRAGMA quick_check", [], |row| row.get(0))
            .map_err(|error| anyhow::anyhow!("备份文件不是有效的 SQLite 数据库：{error}"))?;
        if !check.eq_ignore_ascii_case("ok") {
            anyhow::bail!("备份文件完整性检查未通过：{check}");
        }
        for table in ["users", "app_settings", "study_plans"] {
            let exists: i64 = temp_conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                    params![table],
                    |row| row.get(0),
                )
                .map_err(|error| anyhow::anyhow!("检查备份表结构失败：{error}"))?;
            if exists == 0 {
                anyhow::bail!("备份文件不是 Studia 数据库（缺少表 `{table}`）");
            }
        }
        let version: i64 = temp_conn
            .query_row("PRAGMA user_version", [], |row| row.get(0))
            .unwrap_or(0);
        migrate_connection(&temp_conn, version)
            .map_err(|error| anyhow::anyhow!("备份迁移失败，已中止恢复：{error:#}"))?;

        // 2) 写锁内：先做恢复前快照（失败即中止），再把已迁移的临时副本写入线上库。
        let mut guard = self
            .conn
            .lock()
            .map_err(|_| anyhow::anyhow!("db mutex poisoned"))?;
        let pre_restore = match backup_to(path, &guard, "pre-restore") {
            Ok(dest) => {
                tracing::info!(path = %dest.display(), "pre-restore snapshot written");
                dest
            }
            Err(error) => {
                anyhow::bail!("恢复前快照失败，已中止恢复：{error:#}");
            }
        };

        let restore_result: anyhow::Result<()> = (|| {
            {
                let backup = rusqlite::backup::Backup::new(&temp_conn, &mut guard)
                    .map_err(|error| anyhow::anyhow!("初始化恢复失败：{error}"))?;
                backup
                    .run_to_completion(256, Duration::from_millis(5), None)
                    .map_err(|error| anyhow::anyhow!("恢复失败：{error}"))?;
            }
            // 3) 恢复后校验：完整性 + schema 版本（临时副本已迁移到当前版本）。
            let check: String = guard
                .query_row("PRAGMA quick_check", [], |row| row.get(0))
                .map_err(|error| anyhow::anyhow!("恢复后完整性检查失败：{error}"))?;
            if !check.eq_ignore_ascii_case("ok") {
                anyhow::bail!("恢复后完整性检查未通过：{check}");
            }
            let restored_version: i64 = guard
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .map_err(|error| anyhow::anyhow!("读取恢复后 schema 版本失败：{error}"))?;
            if restored_version != SCHEMA_VERSION {
                anyhow::bail!(
                    "恢复后 schema 版本异常：期望 {SCHEMA_VERSION}，实际 {restored_version}"
                );
            }
            Ok(())
        })();

        if let Err(error) = restore_result {
            // 4) 覆盖已开始后失败：自动从恢复前快照回滚线上库。
            let rollback = backup_file_into_connection(&pre_restore, &mut guard);
            drop(guard);
            return Err(match rollback {
                Ok(()) => anyhow::anyhow!(
                    "恢复失败，已从恢复前快照回滚（{}）：{error:#}",
                    pre_restore.display()
                ),
                Err(rollback_error) => anyhow::anyhow!(
                    "恢复失败且回滚失败（恢复前快照：{}）：{error:#}；回滚错误：{rollback_error:#}",
                    pre_restore.display()
                ),
            });
        }

        let _ = cleanup_expired_sessions(&guard);
        drop(guard);
        let _ = prune_backups(&backup_dir_for(path), "pre-restore-", 3);
        tracing::info!(
            source = %source.display(),
            pre_restore = %pre_restore.display(),
            "database restored from snapshot"
        );
        Ok(())
    }

    /// 把 `backups/` 里的某个快照导出到指定路径（覆盖已存在的目标文件）。
    pub fn export_backup(&self, name: &str, target: &Path) -> anyhow::Result<PathBuf> {
        let dir = self
            .backups_dir()
            .ok_or_else(|| anyhow::anyhow!("内存数据库不支持导出"))?;
        if name.contains(['/', '\\', ':']) || name.contains("..") || !name.ends_with(".db") {
            anyhow::bail!("备份名称无效：{name}");
        }
        let src = dir.join(name);
        if !src.is_file() {
            anyhow::bail!("备份文件不存在：{name}");
        }
        if let Some(parent) = target.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::copy(&src, target).map_err(|error| anyhow::anyhow!("导出失败：{error}"))?;
        Ok(target.to_path_buf())
    }

    /// 列出 `backups/` 下的全部 `.db` 快照（新 → 旧）。
    pub fn list_backups(&self) -> anyhow::Result<Vec<BackupEntry>> {
        let Some(dir) = self.backups_dir() else {
            return Ok(Vec::new());
        };
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Ok(Vec::new());
        };
        let mut items: Vec<BackupEntry> = entries
            .filter_map(|entry| entry.ok())
            .map(|entry| entry.path())
            .filter(|path| path.extension().and_then(|ext| ext.to_str()) == Some("db"))
            .map(|path| entry_from_path(&path))
            .collect();
        items.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| b.name.cmp(&a.name)));
        Ok(items)
    }
}

/// 恢复流程的临时目录守卫：无论成功失败，离开作用域时整体清理。
struct TempRestoreDir(PathBuf);

impl Drop for TempRestoreDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// 把磁盘上的 SQLite 快照整体写回目标连接（恢复失败时回滚用）。
fn backup_file_into_connection(source: &Path, target: &mut Connection) -> anyhow::Result<()> {
    let src = Connection::open(source)
        .map_err(|error| anyhow::anyhow!("无法打开快照 {}：{error}", source.display()))?;
    let backup = rusqlite::backup::Backup::new(&src, target)
        .map_err(|error| anyhow::anyhow!("初始化回滚失败：{error}"))?;
    backup
        .run_to_completion(256, Duration::from_millis(5), None)
        .map_err(|error| anyhow::anyhow!("回滚失败：{error}"))?;
    Ok(())
}

fn entry_from_path(path: &Path) -> BackupEntry {
    let metadata = std::fs::metadata(path).ok();
    let size_bytes = metadata.as_ref().map(|meta| meta.len()).unwrap_or(0);
    let modified = metadata
        .and_then(|meta| meta.modified().ok())
        .map(|time| {
            let datetime: chrono::DateTime<chrono::Local> = time.into();
            datetime.format("%Y-%m-%d %H:%M:%S").to_string()
        })
        .unwrap_or_default();
    BackupEntry {
        name: path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or_default()
            .to_string(),
        size_bytes,
        modified,
    }
}

fn migrate_connection(conn: &Connection, from_version: i64) -> anyhow::Result<bool> {
    conn.execute_batch(SCHEMA)?;
    let mut migrated = false;

    if from_version < 1 {
        if table_has_column(conn, "chunks", "vector")? {
            migrate_legacy_chunks(conn)?;
            migrated = true;
        } else {
            conn.execute_batch(KB_SCHEMA)?;
        }
    }
    if from_version < 2 {
        conn.execute_batch(CHAT_SESSIONS_SCHEMA)?;
        migrated = true;
    }
    // v3：复习记录加入间隔重复（SM-2）字段；老库按列是否存在逐列补。
    if from_version < 3 {
        for (column, ddl) in [
            ("interval_days", "ALTER TABLE review_records ADD COLUMN interval_days INTEGER NOT NULL DEFAULT 1"),
            ("ease", "ALTER TABLE review_records ADD COLUMN ease REAL NOT NULL DEFAULT 2.5"),
            ("review_count", "ALTER TABLE review_records ADD COLUMN review_count INTEGER NOT NULL DEFAULT 0"),
        ] {
            if !table_has_column(conn, "review_records", column)? {
                conn.execute(ddl, [])?;
                migrated = true;
            }
        }
    }
    // v4：旧版 chat_sessions 以 id 为单列主键，重建为 (user_id, id) 复合主键。
    if from_version < 4 && chat_sessions_has_legacy_pk(conn)? {
        rebuild_chat_sessions_primary_key(conn)?;
        migrated = true;
    }
    // v5：documents 按文档记录嵌入模型指纹；老库用全局指纹回填已有文档。
    if from_version < 5 {
        // 先确保知识库表存在（新建的 documents 已带 embed_model 列）。
        conn.execute_batch(KB_SCHEMA)?;
        if !table_has_column(conn, "documents", "embed_model")? {
            conn.execute("ALTER TABLE documents ADD COLUMN embed_model TEXT", [])?;
            migrated = true;
        }
        let fingerprint: Option<String> = conn
            .query_row(
                "SELECT value FROM app_settings WHERE key = 'kb_embed_fingerprint'",
                [],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(fingerprint) = fingerprint
            .map(|value| value.trim().to_string())
            .filter(|value| !value.is_empty())
        {
            let updated = conn.execute(
                "UPDATE documents SET embed_model = ?1 WHERE embed_model IS NULL",
                params![fingerprint],
            )?;
            if updated > 0 {
                migrated = true;
            }
        }
    }
    // 幂等兜底：确保知识库表与虚表存在；版本号推进到当前值。
    conn.execute_batch(KB_SCHEMA)?;
    let current: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
    if current < SCHEMA_VERSION {
        conn.pragma_update(None, "user_version", SCHEMA_VERSION)?;
    }

    Ok(migrated)
}

fn table_has_column(conn: &Connection, table: &str, column: &str) -> anyhow::Result<bool> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
        params![table],
        |row| row.get(0),
    )?;
    if exists == 0 {
        return Ok(false);
    }
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({table})"))?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        if name == column {
            return Ok(true);
        }
    }
    Ok(false)
}

/// 旧版 `chat_sessions` 是否是 `id` 单列主键（需要迁移到 `(user_id, id)` 复合主键）。
fn chat_sessions_has_legacy_pk(conn: &Connection) -> anyhow::Result<bool> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = 'chat_sessions'",
        [],
        |row| row.get(0),
    )?;
    if exists == 0 {
        return Ok(false);
    }
    let mut stmt = conn.prepare("PRAGMA table_info(chat_sessions)")?;
    let mut rows = stmt.query([])?;
    let mut pk_columns: Vec<(i64, String)> = Vec::new();
    while let Some(row) = rows.next()? {
        let name: String = row.get(1)?;
        let pk: i64 = row.get(5)?;
        if pk > 0 {
            pk_columns.push((pk, name));
        }
    }
    pk_columns.sort_by_key(|(order, _)| *order);
    Ok(pk_columns.len() == 1 && pk_columns[0].1 == "id")
}

fn rebuild_chat_sessions_primary_key(conn: &Connection) -> anyhow::Result<()> {
    let tx = conn.unchecked_transaction()?;
    tx.execute_batch(
        "CREATE TABLE chat_sessions_v4 (
            user_id    TEXT NOT NULL,
            id         TEXT NOT NULL,
            title      TEXT NOT NULL DEFAULT '',
            pinned     INTEGER NOT NULL DEFAULT 0,
            updated_at INTEGER NOT NULL,
            data       TEXT NOT NULL,
            PRIMARY KEY (user_id, id)
        );
        INSERT OR REPLACE INTO chat_sessions_v4 (user_id, id, title, pinned, updated_at, data)
            SELECT user_id, id, title, pinned, updated_at, data FROM chat_sessions;
        DROP TABLE chat_sessions;
        ALTER TABLE chat_sessions_v4 RENAME TO chat_sessions;
        CREATE INDEX IF NOT EXISTS idx_chat_sessions_user ON chat_sessions(user_id, updated_at);",
    )?;
    tx.commit()?;
    Ok(())
}

/// v0 → v1：把旧 `chunks(id, text, vector BLOB, source, chunk_path[, collection_id])` 搬迁为
/// `documents` + `chunks` + `chunk_vectors`。保留原 chunk id、正文顺序与向量字节。
fn migrate_legacy_chunks(conn: &Connection) -> anyhow::Result<()> {
    struct LegacyRow {
        id: String,
        text: String,
        vector: Vec<u8>,
        source: String,
        chunk_path: String,
        collection_id: String,
    }

    let has_collection = table_has_column(conn, "chunks", "collection_id")?;
    let select_sql = if has_collection {
        "SELECT id, text, vector, source, chunk_path, collection_id FROM chunks ORDER BY rowid ASC"
    } else {
        "SELECT id, text, vector, source, chunk_path, 'default' FROM chunks ORDER BY rowid ASC"
    };

    let mut legacy_rows = Vec::new();
    {
        let mut stmt = conn.prepare(select_sql)?;
        let mapped = stmt.query_map([], |row| {
            Ok(LegacyRow {
                id: row.get(0)?,
                text: row.get(1)?,
                vector: row.get(2)?,
                source: row.get(3)?,
                chunk_path: row.get(4)?,
                collection_id: row.get(5)?,
            })
        })?;
        for row in mapped {
            legacy_rows.push(row?);
        }
    }
    let legacy_count = legacy_rows.len();

    let tx = conn.unchecked_transaction()?;
    tx.execute_batch("DROP TABLE IF EXISTS chunks;")?;
    tx.execute_batch(KB_SCHEMA)?;

    let now = now_iso();
    let mut document_ids: HashMap<(String, String), String> = HashMap::new();
    let mut vector_count = 0usize;

    for row in &legacy_rows {
        let key = (row.source.clone(), row.collection_id.clone());
        let document_id = match document_ids.get(&key) {
            Some(id) => id.clone(),
            None => {
                let id = new_id();
                tx.execute(
                    "INSERT INTO documents (id, source, collection_id, embedding_dim, indexed_at) VALUES (?1, ?2, ?3, ?4, ?5)",
                    params![id, row.source, row.collection_id, EMBEDDING_DIM as i64, now],
                )?;
                document_ids.insert(key, id.clone());
                id
            }
        };

        tx.execute(
            "INSERT INTO chunks (id, document_id, text, chunk_path) VALUES (?1, ?2, ?3, ?4)",
            params![row.id, document_id, row.text, row.chunk_path],
        )?;

        if row.vector.len() == EMBEDDING_DIM * 4 {
            tx.execute(
                "INSERT INTO chunk_vectors (chunk_id, collection_id, embedding) VALUES (?1, ?2, ?3)",
                params![row.id, row.collection_id, row.vector],
            )?;
            vector_count += 1;
        } else {
            tracing::warn!(chunk_id = %row.id, bytes = row.vector.len(), "legacy chunk vector has unexpected size; skipped");
        }
    }

    tx.commit()?;
    tracing::info!(
        chunks = legacy_count,
        documents = document_ids.len(),
        vectors = vector_count,
        "legacy chunks migrated to documents / chunks / chunk_vectors"
    );
    Ok(())
}

fn open_read_pool(path: &Path) -> anyhow::Result<Vec<Mutex<Connection>>> {
    let mut pool = Vec::with_capacity(READ_POOL_SIZE);
    for _ in 0..READ_POOL_SIZE {
        let conn = Connection::open(path)?;
        apply_pragmas(&conn, false);
        pool.push(Mutex::new(conn));
    }
    Ok(pool)
}

fn backup_dir_for(db_path: &Path) -> PathBuf {
    db_path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
        .join(BACKUP_DIR)
}

fn sql_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// 用 `VACUUM INTO` 生成一致性快照（WAL 模式下直接拷文件可能拿到半截事务，不能这么做）。
fn vacuum_into(conn: &Connection, dest: &Path) -> anyhow::Result<()> {
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if dest.exists() {
        let _ = std::fs::remove_file(dest);
    }
    // SQLite 在 Windows 上同样接受正斜杠路径。
    let dest_str = dest.to_string_lossy().replace('\\', "/");
    conn.execute(&format!("VACUUM INTO {}", sql_literal(&dest_str)), [])
        .map_err(|error| anyhow::anyhow!("VACUUM INTO `{dest_str}` failed: {error}"))?;
    Ok(())
}

fn backup_to(db_path: &Path, conn: &Connection, prefix: &str) -> anyhow::Result<PathBuf> {
    // 带毫秒：同一秒内多次恢复 / 迁移（如连续重试）不会互相覆盖回滚点。
    let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S%.3f");
    let dest = backup_dir_for(db_path).join(format!("{prefix}-{stamp}.db"));
    vacuum_into(conn, &dest)?;
    Ok(dest)
}

/// 每日一次 `studia-YYYYMMDD.db`、每周一次 `studia-week-YYYY-Www.db`；各保留最近 7 / 4 份。
fn daily_backup(db_path: &Path, conn: &Connection) -> anyhow::Result<()> {
    let dir = backup_dir_for(db_path);
    let now = chrono::Local::now();

    let daily = dir.join(format!("studia-{}.db", now.format("%Y%m%d")));
    if !daily.exists() {
        vacuum_into(conn, &daily)?;
        tracing::info!(path = %daily.display(), "daily sqlite snapshot written");
    }

    let weekly = dir.join(format!("studia-week-{}.db", now.format("%G-W%V")));
    if !weekly.exists() {
        vacuum_into(conn, &weekly)?;
    }

    prune_backups(&dir, "studia-", DAILY_BACKUP_KEEP)?;
    prune_backups(&dir, "studia-week-", WEEKLY_BACKUP_KEEP)?;
    prune_backups(&dir, "manual-", MANUAL_BACKUP_KEEP)?;
    Ok(())
}

/// 删除已过期的会话令牌；`now_iso` 与本模块写入的 `expires_at` 格式一致，可直接字符串比较。
fn cleanup_expired_sessions(conn: &Connection) -> rusqlite::Result<usize> {
    conn.execute("DELETE FROM sessions WHERE expires_at <= ?1", params![now_iso()])
}

fn prune_backups(dir: &Path, prefix: &str, keep: usize) -> anyhow::Result<()> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Ok(());
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.path())
        .filter(|path| {
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
                return false;
            };
            if prefix == "studia-" && name.starts_with("studia-week-") {
                return false;
            }
            name.starts_with(prefix) && name.ends_with(".db")
        })
        .collect();
    files.sort();
    if files.len() > keep {
        for old in &files[..files.len() - keep] {
            let _ = std::fs::remove_file(old);
        }
    }
    Ok(())
}

/// 当前本地时间的 ISO 字符串（带时区偏移）。
pub fn now_iso() -> String {
    chrono::Local::now()
        .format("%Y-%m-%dT%H:%M:%S%.3f%:z")
        .to_string()
}

/// 今天的日期键 `YYYY-MM-DD`（本地时区）。
pub fn today_str() -> String {
    chrono::Local::now().format("%Y-%m-%d").to_string()
}

/// 生成 32 位十六进制 ID。
pub fn new_id() -> String {
    format!(
        "{:016x}{:016x}",
        rand::random::<u64>(),
        rand::random::<u64>()
    )
}

/// 生成 48 位十六进制会话令牌。
pub fn new_token() -> String {
    format!(
        "{:016x}{:016x}{:016x}",
        rand::random::<u64>(),
        rand::random::<u64>(),
        rand::random::<u64>()
    )
}

/// 从「2026-12-21」「2026-12-21T10:00:00+08:00」这类输入里取出 `YYYY-MM-DD` 并校验合法性。
pub fn normalize_date(input: &str) -> Result<String, AppError> {
    let trimmed = input.trim();
    let head: String = trimmed.chars().take(10).collect();
    chrono::NaiveDate::parse_from_str(&head, "%Y-%m-%d")
        .map(|date| date.format("%Y-%m-%d").to_string())
        .map_err(|_| AppError::bad_request(format!("日期格式无效：`{input}`（应为 YYYY-MM-DD）")))
}

/// 两个日期之间的天数差（`end - start`，不含首尾补偿）。
pub fn diff_days(start: &str, end: &str) -> i64 {
    match (
        chrono::NaiveDate::parse_from_str(start, "%Y-%m-%d"),
        chrono::NaiveDate::parse_from_str(end, "%Y-%m-%d"),
    ) {
        (Ok(start), Ok(end)) => (end - start).num_days(),
        _ => 0,
    }
}

/// 含首尾的天数：同一天为 1。
pub fn diff_days_inclusive(start: &str, end: &str) -> i64 {
    diff_days(start, end) + 1
}

/// 逐日列出 `[start, end]` 的日期键（上限 3660 天防止异常输入撑爆内存）。
pub fn each_date(start: &str, end: &str) -> Vec<String> {
    let (Ok(start), Ok(end)) = (
        chrono::NaiveDate::parse_from_str(start, "%Y-%m-%d"),
        chrono::NaiveDate::parse_from_str(end, "%Y-%m-%d"),
    ) else {
        return Vec::new();
    };
    if end < start {
        return Vec::new();
    }

    let mut dates = Vec::new();
    let mut cursor = start;
    while cursor <= end && dates.len() < 3660 {
        dates.push(cursor.format("%Y-%m-%d").to_string());
        match cursor.succ_opt() {
            Some(next) => cursor = next,
            None => break,
        }
    }
    dates
}

/// 按逗号 / 中文逗号 / 顿号 / 分号 / 换行切分薄弱点并去重。
/// 不按空白与「·」切分：「长难句 · 定语从句」应保持为一个完整知识点，
/// 而不是被拆成「长难句」「·」「定语从句」三个半截词。
pub fn parse_weak_points(raw: &str) -> Vec<String> {
    let mut points = Vec::new();
    for part in raw.split(|c: char| {
        c == ','
            || c == '\u{FF0C}'
            || c == '\u{3001}'
            || c == ';'
            || c == '\u{FF1B}'
            || c == '\n'
            || c == '\r'
    }) {
        let point = part.trim().trim_matches('·').trim();
        // 忽略纯符号项（例如只有「·」或「-」）
        let has_content = point.chars().any(|c| c.is_alphanumeric());
        if has_content && !points.iter().any(|existing| existing == point) {
            points.push(point.to_string());
        }
    }
    points
}

#[cfg(test)]
mod weak_point_tests {
    use super::parse_weak_points;

    #[test]
    fn keeps_dot_separated_names_whole() {
        assert_eq!(
            parse_weak_points("长难句 · 定语从句, 泰勒展开、极限计算；二重积分"),
            vec!["长难句 · 定语从句", "泰勒展开", "极限计算", "二重积分"]
        );
    }

    #[test]
    fn drops_pure_symbols() {
        assert!(parse_weak_points("·，、 ;").is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn opens_in_memory_and_creates_tables() {
        let db = Db::open_in_memory().expect("open");
        let count: i64 = db
            .with(|conn| {
                conn.query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type = 'table' AND name IN ('users','study_plans','checkin_records','ai_chats')",
                    [],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert_eq!(count, 4);
    }

    #[test]
    fn normalizes_dates_and_rejects_garbage() {
        assert_eq!(normalize_date("2026-12-21T10:00:00+08:00").unwrap(), "2026-12-21");
        assert!(normalize_date("2026/12/21").is_err());
    }

    #[test]
    fn date_math_matches_inclusive_semantics() {
        assert_eq!(diff_days_inclusive("2026-12-01", "2026-12-01"), 1);
        assert_eq!(diff_days_inclusive("2026-12-01", "2026-12-31"), 31);
        assert_eq!(
            each_date("2026-12-30", "2027-01-02"),
            vec!["2026-12-30", "2026-12-31", "2027-01-01", "2027-01-02"]
        );
    }

    #[test]
    fn opening_file_db_writes_valid_daily_and_weekly_snapshots() {
        let dir = crate::test_util::TestDir::new("backup_daily");
        let db_path = dir.join("studia.db");

        let db = Db::open(db_path.to_str().unwrap()).expect("open file db");
        db.with(|conn| {
            conn.execute_batch(
                "CREATE TABLE IF NOT EXISTS backup_probe (x INTEGER); INSERT INTO backup_probe VALUES (42);",
            )
        })
        .unwrap();

        let backup_dir = dir.join("backups");
        let files: Vec<String> = std::fs::read_dir(&backup_dir)
            .expect("backups dir")
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            files.iter().any(|name| name.starts_with("studia-") && !name.starts_with("studia-week-") && name.ends_with(".db")),
            "应写每日快照：{files:?}"
        );
        assert!(
            files.iter().any(|name| name.starts_with("studia-week-") && name.ends_with(".db")),
            "应写每周快照：{files:?}"
        );

        let daily = files
            .iter()
            .find(|name| name.starts_with("studia-") && !name.starts_with("studia-week-"))
            .unwrap();
        let snapshot = Connection::open(backup_dir.join(daily)).expect("open snapshot");
        let check: String = snapshot
            .query_row("PRAGMA quick_check", [], |row| row.get(0))
            .unwrap();
        assert_eq!(check, "ok", "快照文件必须是完整可读的 SQLite 库");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn manual_backup_uses_millisecond_stamp_and_does_not_overwrite() {
        let dir = crate::test_util::TestDir::new("backup_manual_ms");
        let db_path = dir.join("studia.db");
        let db = Db::open(db_path.to_str().unwrap()).expect("open file db");
        let first = db.backup_now().expect("first backup");
        let second = db.backup_now().expect("second backup");
        assert_ne!(first.name, second.name, "同一秒连续备份不得互相覆盖");
        for entry in [&first, &second] {
            let stamp = entry.name.trim_end_matches(".db").trim_start_matches("manual-");
            assert_eq!(stamp.len(), 19, "时间戳应含毫秒：{stamp}");
            let (sec, ms) = stamp.rsplit_once('.').expect("millisecond part");
            assert_eq!(sec.len(), 15);
            assert_eq!(ms.len(), 3);
            assert!(ms.chars().all(|c| c.is_ascii_digit()));
            assert!(db.backups_dir().unwrap().join(&entry.name).is_file());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn splits_weak_points_on_mixed_separators() {
        // 逗号 / 顿号 / 中文逗号 / 分号都是分隔符；名称内部的空格保留（如「泰勒 展开」不拆开）。
        assert_eq!(
            parse_weak_points("导数, 积分、极限  导数，概率"),
            vec!["导数", "积分", "极限  导数", "概率"]
        );
    }
}

#[cfg(test)]
mod restore_tests {
    use super::*;

    #[test]
    fn restore_from_snapshot_brings_back_old_data_and_export_validates_name() {
        let dir = crate::test_util::TestDir::new("restore_roundtrip");
        let db_path = dir.join("studia.db");
        let db = Db::open(db_path.to_str().unwrap()).expect("open");
        db.with(|conn| {
            conn.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES ('probe', 'v1', '2026-01-01')",
                [],
            )
        })
        .unwrap();
        let entry = db.backup_now().expect("backup");
        db.with(|conn| conn.execute("UPDATE app_settings SET value = 'v2' WHERE key = 'probe'", []))
            .unwrap();

        let snapshot = db.backups_dir().unwrap().join(&entry.name);
        db.restore_from(&snapshot).expect("restore");
        let value: String = db
            .with(|conn| {
                conn.query_row(
                    "SELECT value FROM app_settings WHERE key = 'probe'",
                    [],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert_eq!(value, "v1", "恢复后应回到快照时的数据");

        let target = dir.join("exported.db");
        db.export_backup(&entry.name, &target).expect("export");
        assert!(target.is_file());
        assert!(db.export_backup("../evil.db", &target).is_err());
        assert!(db.export_backup("not-exist.db", &target).is_err());
    }

    #[test]
    fn v1_database_is_migrated_to_v2_with_chat_sessions() {
        let dir = crate::test_util::TestDir::new("migrate_v2");
        let db_path = dir.join("studia.db");
        {
            let db = Db::open(db_path.to_str().unwrap()).expect("open");
            db.with(|conn| conn.execute("DROP TABLE chat_sessions", [])).unwrap();
            db.with(|conn| conn.pragma_update(None, "user_version", 1_i64)).unwrap();
        }
        let db = Db::open(db_path.to_str().unwrap()).expect("reopen");
        let (version, table): (i64, i64) = db
            .with(|conn| {
                let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
                let table: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name='chat_sessions'",
                    [],
                    |row| row.get(0),
                )?;
                Ok((version, table))
            })
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION);
        assert_eq!(table, 1);
    }

    #[test]
    fn restore_rejects_non_studia_sqlite_and_keeps_live_data() {
        let dir = crate::test_util::TestDir::new("restore_reject_foreign");
        let db_path = dir.join("studia.db");
        let db = Db::open(db_path.to_str().unwrap()).expect("open");
        db.with(|conn| {
            conn.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES ('probe', 'live', '2026-01-01')",
                [],
            )
        })
        .unwrap();

        let foreign = dir.join("foreign.db");
        {
            let conn = Connection::open(&foreign).expect("open foreign");
            conn.execute_batch("CREATE TABLE foo (x INTEGER); INSERT INTO foo VALUES (1);")
                .expect("create foreign schema");
        }
        let error = db
            .restore_from(&foreign)
            .expect_err("random sqlite db with table foo must be rejected");
        assert!(
            format!("{error:#}").contains("不是 Studia"),
            "unexpected error: {error:#}"
        );

        let value: String = db
            .with(|conn| {
                conn.query_row(
                    "SELECT value FROM app_settings WHERE key = 'probe'",
                    [],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert_eq!(value, "live", "被拒绝的恢复不得改动线上库数据");
    }

    #[test]
    fn restore_writes_pre_restore_snapshot_on_success() {
        let dir = crate::test_util::TestDir::new("restore_pre_snapshot");
        let db_path = dir.join("studia.db");
        let db = Db::open(db_path.to_str().unwrap()).expect("open");
        db.with(|conn| {
            conn.execute(
                "INSERT INTO app_settings (key, value, updated_at) VALUES ('probe', 'v1', '2026-01-01')",
                [],
            )
        })
        .unwrap();
        let entry = db.backup_now().expect("backup");
        db.with(|conn| conn.execute("UPDATE app_settings SET value = 'v2' WHERE key = 'probe'", []))
            .unwrap();

        let snapshot = db.backups_dir().unwrap().join(&entry.name);
        db.restore_from(&snapshot).expect("restore");

        let backups_dir = db.backups_dir().expect("backups dir");
        let names: Vec<String> = std::fs::read_dir(&backups_dir)
            .expect("read backups")
            .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(
            names
                .iter()
                .any(|name| name.starts_with("pre-restore-") && name.ends_with(".db")),
            "恢复前必须写入 pre-restore 快照：{names:?}"
        );
        let value: String = db
            .with(|conn| {
                conn.query_row(
                    "SELECT value FROM app_settings WHERE key = 'probe'",
                    [],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert_eq!(value, "v1");
    }

    #[test]
    fn restore_migrates_older_schema_backup_to_current_version() {
        let dir = crate::test_util::TestDir::new("restore_old_schema");
        let old_path = dir.join("old-v4.db");
        register_vec_extension();
        {
            let conn = Connection::open(&old_path).expect("open old backup");
            conn.execute_batch(SCHEMA).expect("base schema");
            conn.execute_batch(
                "CREATE TABLE documents (
                    id TEXT PRIMARY KEY,
                    source TEXT NOT NULL,
                    collection_id TEXT NOT NULL DEFAULT 'default',
                    sha256 TEXT,
                    size_bytes INTEGER,
                    mime TEXT,
                    embedding_dim INTEGER,
                    indexed_at TEXT NOT NULL DEFAULT '',
                    UNIQUE (source, collection_id)
                );
                CREATE TABLE chunks (
                    id TEXT PRIMARY KEY,
                    document_id TEXT NOT NULL REFERENCES documents(id) ON DELETE CASCADE,
                    text TEXT NOT NULL,
                    chunk_path TEXT NOT NULL DEFAULT ''
                );
                INSERT INTO app_settings (key, value, updated_at)
                    VALUES ('kb_embed_fingerprint', 'http://127.0.0.1:9932/v1|bge-m3', '2026-01-01');
                INSERT INTO documents (id, source, collection_id, embedding_dim, indexed_at)
                    VALUES ('doc-1', 'old.md', 'default', 1024, '2026-01-01');
                INSERT INTO chunks (id, document_id, text, chunk_path)
                    VALUES ('chunk-1', 'doc-1', '旧正文', '');
                PRAGMA user_version = 4;",
            )
            .expect("old v4 schema");
        }

        let db_path = dir.join("studia.db");
        let db = Db::open(db_path.to_str().unwrap()).expect("open live");
        db.restore_from(&old_path).expect("restore old backup");

        let (version, has_column, embed_model, chunk_text): (i64, i64, Option<String>, String) = db
            .with(|conn| {
                let version: i64 = conn.query_row("PRAGMA user_version", [], |row| row.get(0))?;
                let has_column: i64 = conn.query_row(
                    "SELECT COUNT(*) FROM pragma_table_info('documents') WHERE name = 'embed_model'",
                    [],
                    |row| row.get(0),
                )?;
                let embed_model: Option<String> = conn.query_row(
                    "SELECT embed_model FROM documents WHERE id = 'doc-1'",
                    [],
                    |row| row.get(0),
                )?;
                let chunk_text: String = conn.query_row(
                    "SELECT text FROM chunks WHERE id = 'chunk-1'",
                    [],
                    |row| row.get(0),
                )?;
                Ok((version, has_column, embed_model, chunk_text))
            })
            .unwrap();
        assert_eq!(version, SCHEMA_VERSION, "旧备份恢复后应迁移到当前 schema 版本");
        assert_eq!(has_column, 1, "v5 迁移应补上 documents.embed_model 列");
        assert_eq!(
            embed_model.as_deref(),
            Some("http://127.0.0.1:9932/v1|bge-m3"),
            "已有文档应按全局指纹回填 embed_model"
        );
        assert_eq!(chunk_text, "旧正文", "迁移不应丢失数据");
    }
}
