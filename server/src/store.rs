//! 知识库存储：documents / chunks / chunk_vectors(vec0) 三层，向量 KNN 走 sqlite-vec；
//! 每次写入 / 删除递增 version，让 BM25 与语料缓存失效。

use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, RwLock};

use anyhow::{ensure, Context, Result};
use rusqlite::{params, OptionalExtension};

use crate::{
    db::Db,
    embedder::EMBEDDING_DIM,
};

pub const TABLE_NAME: &str = "chunks";

/// 未指定集合时使用的集合 ID；也是历史数据的迁移落点。
pub const DEFAULT_COLLECTION_ID: &str = "default";

#[derive(Debug, Clone)]
pub struct RetrievedChunk {
    pub id: String,
    pub text: String,
    pub source: String,
    pub chunk_path: String,
    #[allow(dead_code)]
    pub collection_id: String,
}

impl RetrievedChunk {
    pub fn indexed_text(&self) -> String {
        indexed_text(&self.chunk_path, &self.text)
    }
}

/// 检索与重排统一拼接 `chunk_path + "\n" + text`，确保标题词对 BM25 与 cross-encoder 可见。
pub fn indexed_text(chunk_path: &str, text: &str) -> String {
    if chunk_path.is_empty() {
        text.to_string()
    } else {
        format!("{chunk_path}\n{text}")
    }
}

#[derive(Debug, Clone)]
pub struct ChunkRecord {
    pub id: String,
    pub text: String,
    pub vector: Vec<f32>,
    pub source: String,
    pub chunk_path: String,
    pub collection_id: String,
}

/// 按 `source` 聚合的文档摘要；无索引时间列，故不提供该字段。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceSummary {
    pub source: String,
    pub chunk_count: usize,
}

/// 每份文档的嵌入指纹分布：用于按文档判断「是否需要重建向量索引」。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EmbedFingerprintSummary {
    /// documents 表内文档总数。
    pub total_documents: usize,
    /// embed_model 非空且与当前指纹不一致的文档数。
    pub mismatched_documents: usize,
    /// embed_model 为空的文档数（老数据未记录单文档指纹）。
    pub missing_documents: usize,
}

/// 按 collection_id 聚合的集合摘要。`source_count` 是不同 `source` 的数量（"几个文档"）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CollectionSummary {
    pub id: String,
    pub chunk_count: usize,
    pub source_count: usize,
}

#[derive(Clone)]
pub struct ChunkStore {
    db: Db,
    uri_label: String,
    /// 知识库内容版本号：写入 / 删除后递增，供 BM25 与语料缓存失效。
    version: Arc<AtomicU64>,
    /// `load_all_cached`：按归一化集合键缓存全量 chunk。
    corpus_cache: Arc<RwLock<HashMap<Option<String>, CachedCorpus>>>,
}

#[derive(Clone)]
struct CachedCorpus {
    version: u64,
    chunks: Arc<Vec<RetrievedChunk>>,
}
impl ChunkStore {
    /// 复用已打开的 `Db`（与账号 / 学习数据同一个 SQLite 文件）。
    pub fn new(db: Db) -> Self {
        Self {
            db,
            uri_label: "sqlite://studia.db#chunks".to_string(),
            version: Arc::new(AtomicU64::new(1)),
            corpus_cache: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// 独立打开一个 SQLite 文件（测试 / 工具用）。
    #[allow(dead_code)]
    pub async fn connect(path: &str) -> Result<Self> {
        let db = Db::open(path)
            .with_context(|| format!("failed to open chunk database at `{path}`"))?;
        Ok(Self::new(db).with_uri(format!("sqlite://{path}#chunks")))
    }

    fn with_uri(mut self, uri: String) -> Self {
        self.uri_label = uri;
        self
    }

    pub fn uri(&self) -> &str {
        &self.uri_label
    }

    pub fn table_name(&self) -> &str {
        TABLE_NAME
    }

    /// 知识库内容版本号：每次写入 / 删除后递增，BM25 与语料缓存据此失效。
    pub fn version(&self) -> u64 {
        self.version.load(Ordering::SeqCst)
    }

    /// 外部直接改写了数据库（如从快照恢复）后调用：让缓存的 BM25 索引与版本号失效，下次检索重建。
    pub fn invalidate_cache(&self) {
        self.bump_version();
    }

    fn bump_version(&self) {
        self.version.fetch_add(1, Ordering::SeqCst);
        if let Ok(mut cache) = self.corpus_cache.write() {
            cache.clear();
        }
    }

    pub async fn table_exists(&self) -> Result<bool> {
        let count: i64 = self.db.with_read_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = ?1",
                params![TABLE_NAME],
                |row| row.get(0),
            )
        })?;
        Ok(count > 0)
    }

    /// 追加切片（仅测试使用）：按 `(source, collection_id)` 找或建文档，再写 chunks 正文与 vec0 向量。
    #[cfg(test)]
    pub async fn append(&self, records: &[ChunkRecord]) -> Result<usize> {
        if records.is_empty() {
            return Ok(0);
        }
        for record in records {
            ensure!(
                record.vector.len() == EMBEDDING_DIM,
                "record `{}` has embedding dimension {} instead of {}",
                record.id,
                record.vector.len(),
                EMBEDDING_DIM
            );
        }

        let vectors: Vec<&[u8]> = records
            .iter()
            .map(|record| bytemuck::cast_slice(record.vector.as_slice()))
            .collect();
        let now = crate::db::now_iso();

        self.db.with_conn(|conn| {
            let tx = conn.transaction()?;
            insert_records_in_tx(&tx, records, &vectors, &now, None)?;
            tx.commit()?;
            Ok(())
        })?;

        self.bump_version();
        Ok(records.len())
    }

    /// 单事务原子覆盖：删旧、写新与写入文档嵌入指纹（`embed_model`）在同一 SQLite 事务内完成。
    /// `embed_model` 为 `None` 时不触碰指纹；空切片覆盖仅删除旧文档，无文档可标，不会写入指纹。
    /// 任一步失败整体回滚；返回删除的旧片段数（供上层判定是否为覆盖写入）。
    pub async fn replace_in_collection(
        &self,
        source: &str,
        collection_id: &str,
        records: &[ChunkRecord],
        embed_model: Option<&str>,
    ) -> Result<usize> {
        if !self.table_exists().await? {
            return Ok(0);
        }
        for record in records {
            ensure!(
                record.vector.len() == EMBEDDING_DIM,
                "record `{}` has embedding dimension {} instead of {}",
                record.id,
                record.vector.len(),
                EMBEDDING_DIM
            );
        }

        let vectors: Vec<&[u8]> = records
            .iter()
            .map(|record| bytemuck::cast_slice(record.vector.as_slice()))
            .collect();
        let now = crate::db::now_iso();

        let deleted = self.db.with_conn(|conn| {
            let tx = conn.transaction()?;
            let deleted = delete_documents_matching_in_tx(
                &tx,
                "d.source = ?1 AND d.collection_id = ?2",
                &[&source, &collection_id],
            )?;
            insert_records_in_tx(&tx, records, &vectors, &now, embed_model)?;
            tx.commit()?;
            Ok(deleted)
        })?;

        self.bump_version();
        Ok(deleted)
    }

    /// 写入文档级元数据（摄入完成后由 ingest 层调用）：内容 sha256 / 原始字节数 / MIME / 嵌入维度。
    pub async fn set_document_metadata(
        &self,
        source: &str,
        collection_id: &str,
        sha256: &str,
        size_bytes: u64,
        mime: &str,
    ) -> Result<usize> {
        let now = crate::db::now_iso();
        let updated = self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE documents SET sha256 = ?1, size_bytes = ?2, mime = ?3, embedding_dim = ?4, indexed_at = ?5
                 WHERE source = ?6 AND collection_id = ?7",
                params![
                    sha256,
                    size_bytes as i64,
                    mime,
                    EMBEDDING_DIM as i64,
                    now,
                    source,
                    collection_id
                ],
            )
        })?;
        Ok(updated)
    }

    /// 记录某份文档写入向量时使用的嵌入模型指纹。
    /// 摄入路径已在覆盖事务内随向量写入一并提交指纹，不再在事务外单独调用；
    /// 本方法保留给测试、迁移与直接维护使用。
    #[allow(dead_code)]
    pub async fn set_document_embed_model(
        &self,
        source: &str,
        collection_id: &str,
        fingerprint: &str,
    ) -> Result<usize> {
        let updated = self.db.with_conn(|conn| {
            conn.execute(
                "UPDATE documents SET embed_model = ?1 WHERE source = ?2 AND collection_id = ?3",
                params![fingerprint, source, collection_id],
            )
        })?;
        Ok(updated)
    }

    /// 读取某份文档记录的嵌入模型指纹（测试 / 维护排查用）。
    #[allow(dead_code)]
    pub fn document_embed_model(
        &self,
        source: &str,
        collection_id: &str,
    ) -> Result<Option<String>> {
        self.db.with_read_conn(|conn| {
            conn.query_row(
                "SELECT embed_model FROM documents WHERE source = ?1 AND collection_id = ?2",
                [source, collection_id],
                |row| row.get(0),
            )
            .optional()
        })
    }

    /// 统计文档级嵌入指纹：总数 / 与当前指纹不一致数 / 未记录数。
    pub fn embed_fingerprint_summary(
        &self,
        current_fingerprint: &str,
    ) -> Result<EmbedFingerprintSummary> {
        let (total, mismatched, missing) = self.db.with_read_conn(|conn| {
            conn.query_row(
                "SELECT COUNT(*),
                        COALESCE(SUM(CASE WHEN embed_model IS NOT NULL AND embed_model <> ?1 THEN 1 ELSE 0 END), 0),
                        COALESCE(SUM(CASE WHEN embed_model IS NULL THEN 1 ELSE 0 END), 0)
                 FROM documents",
                params![current_fingerprint],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, i64>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )
        })?;
        Ok(EmbedFingerprintSummary {
            total_documents: total.max(0) as usize,
            mismatched_documents: mismatched.max(0) as usize,
            missing_documents: missing.max(0) as usize,
        })
    }

    /// 分页读取切片正文（重建向量索引用，避免一次把全库正文读进内存）：
    /// 返回 `(rowid, chunk_id, collection_id, 正文)`，按 chunks.rowid 升序，`after_rowid` 为上一页最后一行。
    pub fn chunk_texts_page(
        &self,
        after_rowid: i64,
        limit: usize,
    ) -> Result<Vec<(i64, String, String, String)>> {
        let rows = self.db.with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT c.rowid, c.id, d.collection_id, c.text FROM chunks c \
                 JOIN documents d ON d.id = c.document_id \
                 WHERE c.rowid > ?1 ORDER BY c.rowid ASC LIMIT ?2",
            )?;
            let mapped = stmt.query_map(params![after_rowid, limit as i64], |row| {
                Ok((
                    row.get::<_, i64>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        Ok(rows)
    }

    /// 重建索引专用（仅测试使用；生产重建走分批暂存）：在单个事务内按 chunk 逐个替换向量（不全局清空 `chunk_vectors`），
    /// 仅写入当前仍存在于 `chunks` 表的 chunk；重建期间新摄入文档的向量因此得以保留。
    /// 仅把本次**全部切片均完成重建**的文档标记为 `fingerprint`，避免把重建期间新增 /
    /// 替换文档误标成旧模型指纹。返回实际写入的向量条数。
    #[cfg(test)]
    pub async fn replace_vectors_for_chunks(
        &self,
        vectors: &[(String, String, Vec<f32>)],
        fingerprint: &str,
    ) -> Result<usize> {
        for (chunk_id, _, vector) in vectors {
            ensure!(
                vector.len() == EMBEDDING_DIM,
                "chunk `{chunk_id}` has embedding dimension {} instead of {}",
                vector.len(),
                EMBEDDING_DIM
            );
        }
        let bytes: Vec<&[u8]> = vectors
            .iter()
            .map(|(_, _, vector)| bytemuck::cast_slice(vector.as_slice()))
            .collect();
        let now = crate::db::now_iso();

        let written = self.db.with_conn(|conn| {
            let tx = conn.transaction()?;
            let mut written = 0usize;
            let mut staged_per_doc: HashMap<String, usize> = HashMap::new();
            {
                let mut lookup = tx.prepare("SELECT document_id FROM chunks WHERE id = ?1 LIMIT 1")?;
                let mut delete = tx.prepare("DELETE FROM chunk_vectors WHERE chunk_id = ?1")?;
                let mut insert = tx.prepare(
                    "INSERT INTO chunk_vectors (chunk_id, collection_id, embedding) VALUES (?1, ?2, ?3)",
                )?;
                for ((chunk_id, collection_id, _), vector_bytes) in
                    vectors.iter().zip(bytes.iter())
                {
                    let document_id: Option<String> = lookup
                        .query_row(params![chunk_id], |row| row.get(0))
                        .optional()?;
                    let Some(document_id) = document_id else {
                        // 重建计算期间该文档已被删除 / 覆盖：跳过，不写孤儿向量。
                        continue;
                    };
                    delete.execute(params![chunk_id])?;
                    insert.execute(params![chunk_id, collection_id, *vector_bytes])?;
                    *staged_per_doc.entry(document_id).or_insert(0) += 1;
                    written += 1;
                }
            }
            update_rebuilt_documents(&tx, &staged_per_doc, fingerprint, &now)?;
            tx.commit()?;
            Ok(written)
        })?;

        self.bump_version();
        Ok(written)
    }

    /// 重建索引分批临时落盘：在写连接上创建 TEMP 表，避免全库向量常驻内存。
    pub fn begin_reindex_staging(&self) -> Result<()> {
        self.db.with_conn(|conn| {
            // 临时表落盘而非常驻内存，避免大规模重建时向量占用成百 MiB 内存。
            let _ = conn.pragma_update(None, "temp_store", "FILE");
            conn.execute_batch(
                "DROP TABLE IF EXISTS temp.reindex_vectors_staging;
                 CREATE TEMP TABLE reindex_vectors_staging (
                     chunk_id     TEXT PRIMARY KEY,
                     collection_id TEXT NOT NULL,
                     embedding    BLOB NOT NULL
                 );",
            )?;
            Ok(())
        })
    }

    /// 把一批向量写入临时表（每批独立小事务，内存占用与批大小成正比）。
    pub fn append_reindex_staging(&self, vectors: &[(String, String, Vec<f32>)]) -> Result<()> {
        for (chunk_id, _, vector) in vectors {
            ensure!(
                vector.len() == EMBEDDING_DIM,
                "chunk `{chunk_id}` has embedding dimension {} instead of {}",
                vector.len(),
                EMBEDDING_DIM
            );
        }
        let bytes: Vec<&[u8]> = vectors
            .iter()
            .map(|(_, _, vector)| bytemuck::cast_slice(vector.as_slice()))
            .collect();
        self.db.with_conn(|conn| {
            let tx = conn.transaction()?;
            {
                let mut insert = tx.prepare(
                    "INSERT OR REPLACE INTO temp.reindex_vectors_staging \
                     (chunk_id, collection_id, embedding) VALUES (?1, ?2, ?3)",
                )?;
                for ((chunk_id, collection_id, _), vector_bytes) in vectors.iter().zip(bytes.iter())
                {
                    insert.execute(params![chunk_id, collection_id, *vector_bytes])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    /// 全部批次完成后，在单事务内把临时表向量切换到 `chunk_vectors` 并更新文档指纹；
    /// 任一步失败整体回滚，旧向量保持不变。返回实际写入的向量条数。
    pub async fn commit_reindex_staging(&self, fingerprint: &str) -> Result<usize> {
        let now = crate::db::now_iso();
        let written = self.db.with_conn(|conn| {
            let tx = conn.transaction()?;
            let mut written = 0usize;
            let mut staged_per_doc: HashMap<String, usize> = HashMap::new();
            {
                let mut staged_rows = tx.prepare(
                    "SELECT chunk_id, collection_id, embedding FROM temp.reindex_vectors_staging",
                )?;
                let mut staged = staged_rows.query([])?;
                let mut lookup = tx.prepare("SELECT document_id FROM chunks WHERE id = ?1 LIMIT 1")?;
                let mut delete = tx.prepare("DELETE FROM chunk_vectors WHERE chunk_id = ?1")?;
                let mut insert = tx.prepare(
                    "INSERT INTO chunk_vectors (chunk_id, collection_id, embedding) VALUES (?1, ?2, ?3)",
                )?;
                while let Some(row) = staged.next()? {
                    let chunk_id: String = row.get(0)?;
                    let collection_id: String = row.get(1)?;
                    let embedding: Vec<u8> = row.get(2)?;
                    let document_id: Option<String> = lookup
                        .query_row(params![chunk_id], |row| row.get(0))
                        .optional()?;
                    let Some(document_id) = document_id else {
                        continue;
                    };
                    delete.execute(params![chunk_id])?;
                    insert.execute(params![chunk_id, collection_id, embedding])?;
                    *staged_per_doc.entry(document_id).or_insert(0) += 1;
                    written += 1;
                }
            }
            update_rebuilt_documents(&tx, &staged_per_doc, fingerprint, &now)?;
            tx.commit()?;
            conn.execute("DROP TABLE IF EXISTS temp.reindex_vectors_staging", [])?;
            let _ = conn.pragma_update(None, "temp_store", "MEMORY");
            Ok(written)
        })?;

        self.bump_version();
        Ok(written)
    }

    /// 重建失败 / 取消时清理写连接上的临时表。
    pub fn abort_reindex_staging(&self) {
        let _ = self.db.with_conn(|conn| {
            conn.execute("DROP TABLE IF EXISTS temp.reindex_vectors_staging", [])?;
            let _ = conn.pragma_update(None, "temp_store", "MEMORY");
            Ok(())
        });
    }

    /// 向量检索：sqlite-vec `vec0` KNN（L2），返回按距离升序的 chunk 与对应距离。
    /// `collection_id` 为 `Some` 时走分区键过滤，只在指定集合内召回。
    pub async fn vector_search_with_distance(
        &self,
        vector: &[f32],
        limit: usize,
        collection_id: Option<&str>,
    ) -> Result<(Vec<RetrievedChunk>, Vec<f32>)> {
        ensure!(
            vector.len() == EMBEDDING_DIM,
            "query vector has dimension {} instead of {}",
            vector.len(),
            EMBEDDING_DIM
        );
        if limit == 0 || !self.table_exists().await? {
            return Ok((Vec::new(), Vec::new()));
        }

        let collection = collection_predicate(collection_id);
        let query_bytes: &[u8] = bytemuck::cast_slice(vector);
        let k = limit as i64;

        let mut hits: Vec<(String, f64)> = self.db.with_read_conn(|conn| match &collection {
            Some(cid) => {
                let mut stmt = conn.prepare(
                    "SELECT chunk_id, distance FROM chunk_vectors WHERE embedding MATCH ?1 AND k = ?2 AND collection_id = ?3",
                )?;
                let mapped = stmt.query_map(params![query_bytes, k, cid], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
                })?;
                mapped.collect::<rusqlite::Result<Vec<_>>>()
            }
            None => {
                let mut stmt = conn.prepare(
                    "SELECT chunk_id, distance FROM chunk_vectors WHERE embedding MATCH ?1 AND k = ?2",
                )?;
                let mapped = stmt.query_map(params![query_bytes, k], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, f64>(1)?))
                })?;
                mapped.collect::<rusqlite::Result<Vec<_>>>()
            }
        })?;

        hits.sort_by(|a, b| {
            a.1.partial_cmp(&b.1)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.0.cmp(&b.0))
        });

        let mut chunks = Vec::with_capacity(hits.len());
        let mut distances = Vec::with_capacity(hits.len());
        for (chunk_id, distance) in hits {
            if let Some(chunk) = self.get_by_id(&chunk_id).await? {
                chunks.push(chunk);
                distances.push(distance as f32);
            }
        }
        Ok((chunks, distances))
    }

    /// 载入某集合（或全库）的全部 chunk，`ORDER BY rowid` 保持写入顺序（BM25 下标还原用）。
    pub async fn load_all(&self, collection_id: Option<&str>) -> Result<Vec<RetrievedChunk>> {
        if !self.table_exists().await? {
            return Ok(Vec::new());
        }
        let collection = collection_predicate(collection_id);

        let rows = self.db.with_read_conn(|conn| match &collection {
            Some(cid) => {
                let mut stmt = conn.prepare(
                    "SELECT c.id, c.text, d.source, c.chunk_path, d.collection_id \
                     FROM chunks c JOIN documents d ON d.id = c.document_id \
                     WHERE d.collection_id = ?1 ORDER BY c.rowid ASC",
                )?;
                let mapped = stmt.query_map(params![cid], chunk_from_row)?;
                mapped.collect::<rusqlite::Result<Vec<_>>>()
            }
            None => {
                let mut stmt = conn.prepare(
                    "SELECT c.id, c.text, d.source, c.chunk_path, d.collection_id \
                     FROM chunks c JOIN documents d ON d.id = c.document_id ORDER BY c.rowid ASC",
                )?;
                let mapped = stmt.query_map([], chunk_from_row)?;
                mapped.collect::<rusqlite::Result<Vec<_>>>()
            }
        })?;

        Ok(rows)
    }

    /// 带版本缓存的 `load_all`：同一版本下重复调用不重复扫表（键为归一化后的集合）。
    pub async fn load_all_cached(&self, collection_id: Option<&str>) -> Result<Arc<Vec<RetrievedChunk>>> {
        let key = normalize_collection_id(collection_id);
        let version = self.version();
        if let Ok(cache) = self.corpus_cache.read() {
            if let Some(entry) = cache.get(&key) {
                if entry.version == version {
                    return Ok(entry.chunks.clone());
                }
            }
        }
        let chunks = Arc::new(self.load_all(collection_id).await?);
        if let Ok(mut cache) = self.corpus_cache.write() {
            cache.insert(
                key,
                CachedCorpus {
                    version,
                    chunks: chunks.clone(),
                },
            );
        }
        Ok(chunks)
    }

    /// 按主键取单条 chunk；不存在返回 `Ok(None)`。
    pub async fn get_by_id(&self, id: &str) -> Result<Option<RetrievedChunk>> {
        if !self.table_exists().await? {
            return Ok(None);
        }
        let row = self.db.with_read_conn(|conn| {
            conn.query_row(
                "SELECT c.id, c.text, d.source, c.chunk_path, d.collection_id \
                 FROM chunks c JOIN documents d ON d.id = c.document_id WHERE c.id = ?1 LIMIT 1",
                params![id],
                chunk_from_row,
            )
            .optional()
        })?;
        Ok(row)
    }

    /// 片段总数；表不存在返回 0（空库是正常状态）。
    pub async fn count_all(&self) -> Result<usize> {
        if !self.table_exists().await? {
            return Ok(0);
        }
        let count: i64 = self
            .db
            .with_read_conn(|conn| conn.query_row("SELECT COUNT(*) FROM chunks", [], |row| row.get(0)))?;
        Ok(count as usize)
    }

    /// 按 `source` 聚合文档列表；表不存在返回空列表。
    pub async fn list_sources(&self) -> Result<Vec<SourceSummary>> {
        if !self.table_exists().await? {
            return Ok(Vec::new());
        }
        let rows = self.db.with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.source, COUNT(*) FROM chunks c JOIN documents d ON d.id = c.document_id \
                 GROUP BY d.source ORDER BY d.source ASC",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok(SourceSummary {
                    source: row.get::<_, String>(0)?,
                    chunk_count: row.get::<_, i64>(1)? as usize,
                })
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        Ok(rows)
    }

    /// 首页最近知识库文档，按最后索引时间排序。
    pub async fn list_recent_sources(&self) -> Result<Vec<SourceSummary>> {
        if !self.table_exists().await? {
            return Ok(Vec::new());
        }
        let rows = self.db.with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.source, COUNT(*) FROM chunks c JOIN documents d ON d.id = c.document_id \
                 GROUP BY d.source ORDER BY julianday(MAX(d.indexed_at)) DESC, d.source ASC",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok(SourceSummary {
                    source: row.get::<_, String>(0)?,
                    chunk_count: row.get::<_, i64>(1)? as usize,
                })
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        Ok(rows)
    }

    /// 按 `collection_id` 聚合集合列表。
    pub async fn list_collections(&self) -> Result<Vec<CollectionSummary>> {
        if !self.table_exists().await? {
            return Ok(Vec::new());
        }
        let rows = self.db.with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.collection_id, COUNT(*), COUNT(DISTINCT d.source) \
                 FROM chunks c JOIN documents d ON d.id = c.document_id \
                 GROUP BY d.collection_id ORDER BY d.collection_id ASC",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok(CollectionSummary {
                    id: row.get::<_, String>(0)?,
                    chunk_count: row.get::<_, i64>(1)? as usize,
                    source_count: row.get::<_, i64>(2)? as usize,
                })
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        Ok(rows)
    }

    /// 删除某 `source` 下全部片段（跨所有集合），返回实际删除的片段数；不存在返回 0。
    pub async fn delete_by_source(&self, source: &str) -> Result<usize> {
        if !self.table_exists().await? {
            return Ok(0);
        }
        let deleted = self
            .db
            .with_conn(|conn| delete_documents_matching(conn, "d.source = ?1", &[&source]))?;
        if deleted > 0 {
            self.bump_version();
        }
        Ok(deleted)
    }

    /// 只删除**指定集合内**的某 `source`；同名文件可以同时存在于不同集合，覆盖语义按集合隔离。
    pub async fn delete_by_source_in_collection(
        &self,
        source: &str,
        collection_id: &str,
    ) -> Result<usize> {
        if !self.table_exists().await? {
            return Ok(0);
        }
        let deleted = self.db.with_conn(|conn| {
            delete_documents_matching(conn, "d.source = ?1 AND d.collection_id = ?2", &[&source, &collection_id])
        })?;
        if deleted > 0 {
            self.bump_version();
        }
        Ok(deleted)
    }

    /// 某 `source` 当前分布在哪些集合（去重、字典序）。
    pub async fn collections_for_source(&self, source: &str) -> Result<Vec<String>> {
        if !self.table_exists().await? {
            return Ok(Vec::new());
        }
        let ids = self.db.with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT d.collection_id FROM documents d JOIN chunks c ON c.document_id = d.id \
                 WHERE d.source = ?1 ORDER BY d.collection_id ASC",
            )?;
            let mapped = stmt.query_map(params![source], |row| row.get::<_, String>(0))?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        Ok(ids)
    }

    /// 每个 `source` 分布在多少个集合里（按集合去重计数）。
    pub async fn collection_counts_by_source(&self) -> Result<BTreeMap<String, usize>> {
        if !self.table_exists().await? {
            return Ok(BTreeMap::new());
        }
        let pairs = self.db.with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.source, COUNT(DISTINCT d.collection_id) FROM documents d \
                 JOIN chunks c ON c.document_id = d.id GROUP BY d.source ORDER BY d.source ASC",
            )?;
            let mapped = stmt.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as usize))
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        Ok(pairs.into_iter().collect())
    }

    /// 删除整个集合的全部片段，返回删除的片段数；集合不存在返回 0。
    pub async fn delete_by_collection(&self, collection_id: &str) -> Result<usize> {
        if !self.table_exists().await? {
            return Ok(0);
        }
        let deleted = self
            .db
            .with_conn(|conn| delete_documents_matching(conn, "d.collection_id = ?1", &[&collection_id]))?;
        if deleted > 0 {
            self.bump_version();
        }
        Ok(deleted)
    }

    /// 按 `source` 聚合**指定集合内**的文档；集合不存在返回空列表。
    pub async fn list_sources_in_collection(
        &self,
        collection_id: &str,
    ) -> Result<Vec<SourceSummary>> {
        if !self.table_exists().await? {
            return Ok(Vec::new());
        }
        let rows = self.db.with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.source, COUNT(*) FROM chunks c JOIN documents d ON d.id = c.document_id \
                 WHERE d.collection_id = ?1 GROUP BY d.source ORDER BY d.source ASC",
            )?;
            let mapped = stmt.query_map(params![collection_id], |row| {
                Ok(SourceSummary {
                    source: row.get::<_, String>(0)?,
                    chunk_count: row.get::<_, i64>(1)? as usize,
                })
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        Ok(rows)
    }

    /// 首页最近知识库文档，限定到一个集合并按最后索引时间排序。
    pub async fn list_recent_sources_in_collection(
        &self,
        collection_id: &str,
    ) -> Result<Vec<SourceSummary>> {
        if !self.table_exists().await? {
            return Ok(Vec::new());
        }
        let rows = self.db.with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT d.source, COUNT(*) FROM chunks c JOIN documents d ON d.id = c.document_id \
                 WHERE d.collection_id = ?1 GROUP BY d.source \
                 ORDER BY julianday(MAX(d.indexed_at)) DESC, d.source ASC",
            )?;
            let mapped = stmt.query_map(params![collection_id], |row| {
                Ok(SourceSummary {
                    source: row.get::<_, String>(0)?,
                    chunk_count: row.get::<_, i64>(1)? as usize,
                })
            })?;
            mapped.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        Ok(rows)
    }
}

/// 在给定事务内写入切片：按 `(source, collection_id)` 找或建文档，再写 chunks 正文与 vec0 向量。
/// `embed_model` 为 `Some` 时，同一事务内把文档嵌入指纹写入 `documents.embed_model`；
/// `None` 表示不触碰既有文档的指纹（如纯追加路径）。
fn insert_records_in_tx(
    tx: &rusqlite::Transaction<'_>,
    records: &[ChunkRecord],
    vectors: &[&[u8]],
    now: &str,
    embed_model: Option<&str>,
) -> rusqlite::Result<()> {
    let mut find_doc = tx.prepare(
        "SELECT id FROM documents WHERE source = ?1 AND collection_id = ?2",
    )?;
    let mut insert_doc = tx.prepare(
        "INSERT INTO documents (id, source, collection_id, embedding_dim, indexed_at, embed_model) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
    )?;
    let mut update_doc = embed_model
        .map(|_| tx.prepare("UPDATE documents SET embed_model = ?1 WHERE id = ?2"))
        .transpose()?;
    let mut insert_chunk = tx.prepare(
        "INSERT INTO chunks (id, document_id, text, chunk_path) VALUES (?1, ?2, ?3, ?4)",
    )?;
    let mut insert_vector = tx.prepare(
        "INSERT INTO chunk_vectors (chunk_id, collection_id, embedding) VALUES (?1, ?2, ?3)",
    )?;

    for (record, vector_bytes) in records.iter().zip(vectors.iter()) {
        let existing: Option<String> = find_doc
            .query_row(params![record.source, record.collection_id], |row| row.get(0))
            .optional()?;
        let document_id = match existing {
            Some(id) => id,
            None => {
                let id = crate::db::new_id();
                insert_doc.execute(params![
                    id,
                    record.source,
                    record.collection_id,
                    EMBEDDING_DIM as i64,
                    now,
                    embed_model
                ])?;
                id
            }
        };
        if let Some(update_stmt) = update_doc.as_mut() {
            update_stmt.execute(params![embed_model, document_id])?;
        }

        insert_chunk.execute(params![
            record.id,
            document_id,
            record.text,
            record.chunk_path
        ])?;
        insert_vector.execute(params![
            record.id,
            record.collection_id,
            *vector_bytes
        ])?;
    }
    Ok(())
}

/// 仅当某文档的全部切片都被本次重建写入时，才更新其模型指纹与索引时间；
/// 重建期间新增 / 替换的切片不属于本次重建，保持摄入时写入的指纹，避免指纹与实际向量不一致。
fn update_rebuilt_documents(
    tx: &rusqlite::Transaction<'_>,
    staged_per_doc: &HashMap<String, usize>,
    fingerprint: &str,
    now: &str,
) -> rusqlite::Result<()> {
    let mut update_doc = tx.prepare(
        "UPDATE documents SET indexed_at = ?1, embedding_dim = ?2, embed_model = ?3 \
         WHERE id = ?4 AND (SELECT COUNT(*) FROM chunks WHERE document_id = ?4) = ?5",
    )?;
    for (document_id, staged_count) in staged_per_doc {
        update_doc.execute(params![
            now,
            EMBEDDING_DIM as i64,
            fingerprint,
            document_id,
            *staged_count as i64
        ])?;
    }
    Ok(())
}

/// 在给定事务内删除满足条件的文档（含其 chunks 与 vec0 向量），返回删除的片段数。
/// 顺序：先删向量（虚表不参与外键），再删 documents（chunks 由外键级联删除）。
/// 不在此处 commit —— 由调用方决定事务边界，便于「删旧 + 写新」合并为单事务。
fn delete_documents_matching_in_tx(
    tx: &rusqlite::Transaction<'_>,
    filter_sql: &str,
    filter_params: &[&dyn rusqlite::ToSql],
) -> rusqlite::Result<usize> {
    let select_sql = format!(
        "SELECT c.id FROM chunks c JOIN documents d ON d.id = c.document_id WHERE {filter_sql}"
    );
    let chunk_ids: Vec<String> = {
        let mut stmt = tx.prepare(&select_sql)?;
        let mapped = stmt.query_map(filter_params, |row| row.get::<_, String>(0))?;
        mapped.collect::<rusqlite::Result<Vec<_>>>()?
    };

    let mut delete_vector = tx.prepare("DELETE FROM chunk_vectors WHERE chunk_id = ?1")?;
    for chunk_id in &chunk_ids {
        delete_vector.execute(params![chunk_id])?;
    }
    tx.execute(
        &format!("DELETE FROM documents AS d WHERE {filter_sql}"),
        filter_params,
    )?;
    Ok(chunk_ids.len())
}

/// 删除满足条件的文档（含其 chunks 与 vec0 向量），返回删除的片段数。独立事务版本。
fn delete_documents_matching(
    conn: &mut rusqlite::Connection,
    filter_sql: &str,
    filter_params: &[&dyn rusqlite::ToSql],
) -> rusqlite::Result<usize> {
    let tx = conn.transaction()?;
    let deleted = delete_documents_matching_in_tx(&tx, filter_sql, filter_params)?;
    tx.commit()?;
    Ok(deleted)
}

/// 空串 / 纯空白视作「未指定集合」，返回 `None`；否则返回去空白后的 ID。
///
/// ingest 与检索共用同一套归一化，避免「空串」在两个入口被解释成不同含义。
pub fn normalize_collection_id(raw: Option<&str>) -> Option<String> {
    raw.map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

/// 集合过滤值；`None` / 空串返回 `None`，调用方据此**完全不添加过滤**。
fn collection_predicate(collection_id: Option<&str>) -> Option<String> {
    normalize_collection_id(collection_id)
}

fn chunk_from_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<RetrievedChunk> {
    Ok(RetrievedChunk {
        id: row.get(0)?,
        text: row.get(1)?,
        source: row.get(2)?,
        chunk_path: row.get(3)?,
        collection_id: row.get(4)?,
    })
}

/// f32 小端 BLOB 编码（sqlite-vec 原生向量格式），零拷贝转字节切片后复制一次。仅测试里用到。
#[allow(dead_code)]
fn encode_vector(vector: &[f32]) -> Vec<u8> {
    bytemuck::cast_slice(vector).to_vec()
}

#[allow(dead_code)]
fn decode_vector(bytes: &[u8]) -> Vec<f32> {
    bytes
        .chunks_exact(4)
        .map(|chunk| f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TestDir;
    use rusqlite::OptionalExtension;

    fn embed_model_of(store: &ChunkStore, source: &str) -> Option<String> {
        store
            .db
            .with_read_conn(|conn| {
                conn.query_row(
                    "SELECT embed_model FROM documents WHERE source = ?1 AND collection_id = ?2",
                    [source, DEFAULT_COLLECTION_ID],
                    |row| row.get(0),
                )
                .optional()
            })
            .expect("read embed_model")
            .flatten()
    }

    fn chunk(path: &str, text: &str) -> RetrievedChunk {
        RetrievedChunk {
            id: "test-0000".to_string(),
            text: text.to_string(),
            source: "sample.md".to_string(),
            chunk_path: path.to_string(),
            collection_id: DEFAULT_COLLECTION_ID.to_string(),
        }
    }

    #[test]
    fn prefixes_heading_path_to_indexed_text() {
        let item = chunk("第二章 检索架构 > 2.1 混合检索", "混合检索的执行流程分为三路。");
        assert_eq!(
            item.indexed_text(),
            "第二章 检索架构 > 2.1 混合检索\n混合检索的执行流程分为三路。"
        );
    }

    #[test]
    fn falls_back_to_plain_text_when_path_is_empty() {
        let item = chunk("", "纯文本没有标题路径。");
        assert_eq!(item.indexed_text(), "纯文本没有标题路径。");
    }

    #[test]
    fn vector_codec_round_trips() {
        let vector: Vec<f32> = (0..EMBEDDING_DIM).map(|i| i as f32 * 0.5).collect();
        assert_eq!(decode_vector(&encode_vector(&vector)), vector);
    }

    /// 建独立临时库；`TestDir` 离开作用域自动删除（`dir` 声明在前，`store` 先析构再删目录）。
    pub(super) async fn temp_store(tag: &str) -> (TestDir, ChunkStore) {
        let dir = TestDir::new(tag);
        let store = ChunkStore::connect(dir.join("chunks.db").to_str().unwrap())
            .await
            .expect("failed to connect to temp sqlite store");
        (dir, store)
    }

    pub(super) fn record(id: &str, source: &str) -> ChunkRecord {
        record_in(id, source, DEFAULT_COLLECTION_ID)
    }

    fn record_in(id: &str, source: &str, collection_id: &str) -> ChunkRecord {
        ChunkRecord {
            id: id.to_string(),
            text: format!("{source} 的正文"),
            vector: vec![0.0; EMBEDDING_DIM],
            source: source.to_string(),
            chunk_path: String::new(),
            collection_id: collection_id.to_string(),
        }
    }

    #[tokio::test]
    async fn list_sources_groups_chunks_by_source() {
        let (dir, store) = temp_store("list_sources_grouped").await;

        store
            .append(&[
                record("a-1", "a.md"),
                record("a-2", "a.md"),
                record("b-1", "b.md"),
            ])
            .await
            .expect("failed to append");

        let sources = store.list_sources().await.expect("list_sources failed");

        assert_eq!(
            sources,
            vec![
                SourceSummary {
                    source: "a.md".to_string(),
                    chunk_count: 2,
                },
                SourceSummary {
                    source: "b.md".to_string(),
                    chunk_count: 1,
                },
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn recent_sources_use_index_time_without_changing_default_order() {
        let (_dir, store) = temp_store("list_sources_recent").await;
        store
            .append(&[record("a-1", "a.md"), record("b-1", "b.md")])
            .await
            .expect("failed to append");
        store
            .db
            .with_conn(|conn| {
                conn.execute(
                    "UPDATE documents SET indexed_at = CASE source \
                     WHEN 'a.md' THEN '2026-12-20T10:00:00.000+08:00' \
                     ELSE '2026-12-21T10:00:00.000+08:00' END",
                    [],
                )
            })
            .expect("failed to update test timestamps");

        let regular = store.list_sources().await.expect("list failed");
        let recent = store.list_recent_sources().await.expect("recent list failed");

        assert_eq!(regular[0].source, "a.md");
        assert_eq!(recent[0].source, "b.md");
    }

    #[tokio::test]
    async fn replace_in_collection_rolls_back_on_write_failure() {
        let (dir, store) = temp_store("replace_atomic_rollback").await;
        store.append(&[record("old-1", "sample.md")]).await.expect("initial append");
        store
            .set_document_embed_model("sample.md", DEFAULT_COLLECTION_ID, "model-a")
            .await
            .expect("set old fingerprint");

        // 两条新切片共用同一 id：事务内第二条 INSERT 违反主键 → 整体回滚。
        let dup = [record("new-1", "sample.md"), record("new-1", "sample.md")];
        assert!(
            store
                .replace_in_collection("sample.md", DEFAULT_COLLECTION_ID, &dup, None)
                .await
                .is_err(),
            "重复主键应导致覆盖失败"
        );

        let rows = store.load_all(None).await.expect("load_all failed");
        assert_eq!(rows.len(), 1, "写新失败后旧切片必须保留（事务回滚）");
        assert_eq!(rows[0].id, "old-1");
        assert_eq!(
            embed_model_of(&store, "sample.md").as_deref(),
            Some("model-a"),
            "回滚后旧文档指纹也必须保留"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn replace_in_collection_records_embed_model_in_same_transaction() {
        let (dir, store) = temp_store("replace_embed_model_tx").await;
        store.append(&[record("old-1", "sample.md")]).await.expect("append");
        store
            .set_document_embed_model("sample.md", DEFAULT_COLLECTION_ID, "model-a")
            .await
            .expect("set old fingerprint");

        let deleted = store
            .replace_in_collection(
                "sample.md",
                DEFAULT_COLLECTION_ID,
                &[record("new-1", "sample.md"), record("new-2", "sample.md")],
                Some("fingerprint-x"),
            )
            .await
            .expect("replace");
        assert_eq!(deleted, 1);
        assert_eq!(
            embed_model_of(&store, "sample.md").as_deref(),
            Some("fingerprint-x")
        );

        // 空切片覆盖：旧文档被删除，没有文档可标，旧指纹不应残留。
        let deleted = store
            .replace_in_collection(
                "sample.md",
                DEFAULT_COLLECTION_ID,
                &[],
                Some("fingerprint-y"),
            )
            .await
            .expect("empty replace");
        assert_eq!(deleted, 2);
        assert_eq!(embed_model_of(&store, "sample.md"), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn list_sources_is_empty_when_table_missing() {
        let (dir, store) = temp_store("list_sources_empty").await;

        let sources = store.list_sources().await.expect("list_sources failed");

        assert!(sources.is_empty(), "空库应返回空列表");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delete_by_source_removes_only_that_source() {
        let (dir, store) = temp_store("delete_by_source_hit").await;

        store
            .append(&[
                record("a-1", "a.md"),
                record("a-2", "a.md"),
                record("b-1", "b.md"),
            ])
            .await
            .expect("failed to append");

        let deleted = store
            .delete_by_source("a.md")
            .await
            .expect("delete_by_source failed");
        assert_eq!(deleted, 2, "a.md 有 2 条片段");

        let remaining = store.list_sources().await.expect("list_sources failed");
        assert_eq!(
            remaining,
            vec![SourceSummary {
                source: "b.md".to_string(),
                chunk_count: 1,
            }],
            "b.md 不应被误删"
        );

        let again = store
            .delete_by_source("a.md")
            .await
            .expect("delete_by_source failed");
        assert_eq!(again, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn delete_by_source_returns_zero_when_table_missing() {
        let (dir, store) = temp_store("delete_by_source_miss").await;

        let deleted = store
            .delete_by_source("nope.md")
            .await
            .expect("delete_by_source failed");
        assert_eq!(deleted, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn count_all_is_zero_when_table_missing() {
        let (dir, store) = temp_store("count_all_empty").await;

        let count = store.count_all().await.expect("count_all failed");
        assert_eq!(count, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn count_all_counts_every_row() {
        let (dir, store) = temp_store("count_all_rows").await;

        store
            .append(&[
                record("a-1", "a.md"),
                record("a-2", "a.md"),
                record("b-1", "b.md"),
            ])
            .await
            .expect("failed to append");

        let count = store.count_all().await.expect("count_all failed");
        assert_eq!(count, 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// source 含单引号时也必须正常删除（参数化查询，不存在 SQL 注入/解析失败）。
    #[tokio::test]
    async fn delete_by_source_escapes_single_quote() {
        let (dir, store) = temp_store("delete_by_source_quote").await;

        store
            .append(&[record("q-1", "it's.md")])
            .await
            .expect("failed to append");

        let deleted = store
            .delete_by_source("it's.md")
            .await
            .expect("delete_by_source failed");
        assert_eq!(deleted, 1);

        let remaining = store.list_sources().await.expect("list_sources failed");
        assert!(remaining.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }

/// 旧表（含 vector BLOB、可能缺 collection_id）在打开时自动升级为
    /// documents / chunks / chunk_vectors(vec0)：数据落默认集合、向量仍可 KNN 检索、user_version=1。
    #[tokio::test]
    async fn opening_legacy_chunks_table_migrates_to_vec0_once() {
        let dir = TestDir::new("migrate_legacy_chunks");
        let db_path = dir.join("chunks.db");

        // 用旧 schema 建表：没有 collection_id，向量直接以 BLOB 存表里。
        {
            let conn = rusqlite::Connection::open(&db_path).expect("open legacy db");
            conn.execute_batch(
                "CREATE TABLE chunks (
                    id TEXT PRIMARY KEY,
                    text TEXT NOT NULL,
                    vector BLOB NOT NULL,
                    source TEXT NOT NULL,
                    chunk_path TEXT NOT NULL DEFAULT ''
                );",
            )
            .expect("create legacy table");

            let mut near = vec![0.0_f32; EMBEDDING_DIM];
            near[0] = 1.0;
            let mut far = vec![0.0_f32; EMBEDDING_DIM];
            far[0] = 8.0;
            for (id, text, path, vector) in [
                ("l-1", "旧正文一", "第一章", near),
                ("l-2", "旧正文二", "第二章", far),
            ] {
                conn.execute(
                    "INSERT INTO chunks (id, text, vector, source, chunk_path) VALUES (?1, ?2, ?3, 'legacy.md', ?4)",
                    params![id, text, encode_vector(&vector), path],
                )
                .expect("insert legacy row");
            }
        }

        let store = ChunkStore::connect(db_path.to_str().unwrap())
            .await
            .expect("failed to connect");

        let rows = store.load_all(None).await.expect("load_all failed");
        assert_eq!(rows.len(), 2, "迁移不应丢行");
        let ids: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(ids, vec!["l-1", "l-2"], "应保持原写入顺序");
        assert!(
            rows.iter().all(|row| row.collection_id == DEFAULT_COLLECTION_ID),
            "历史行应全部落到默认集合"
        );

        assert_eq!(
            store.list_collections().await.expect("list_collections failed"),
            vec![CollectionSummary {
                id: DEFAULT_COLLECTION_ID.to_string(),
                chunk_count: 2,
                source_count: 1,
            }]
        );

        // 向量已进入 vec0：按 [1,0,...] 查询应命中 l-1 且距离更近。
        let mut query = vec![0.0_f32; EMBEDDING_DIM];
        query[0] = 1.0;
        let (hits, distances) = store
            .vector_search_with_distance(&query, 2, None)
            .await
            .expect("vector search after migration");
        assert_eq!(hits.len(), 2, "迁移后的向量必须可检索");
        assert_eq!(hits[0].id, "l-1");
        assert!(distances[0] <= distances[1]);

        {
            let conn = rusqlite::Connection::open(&db_path).expect("reopen raw db");
            let version: i64 = conn
                .query_row("PRAGMA user_version", [], |row| row.get(0))
                .unwrap();
            assert_eq!(version, crate::db::SCHEMA_VERSION);
            let doc_count: i64 = conn
                .query_row("SELECT COUNT(*) FROM documents", [], |row| row.get(0))
                .unwrap();
            assert_eq!(doc_count, 1, "同一 (source, collection) 的历史切片应合并为一份文档");
        }

        // 再次打开：幂等，不重复迁移、不丢行。
        drop(store);
        let reopened = ChunkStore::connect(db_path.to_str().unwrap())
            .await
            .expect("reopen migrated store");
        assert_eq!(reopened.count_all().await.unwrap(), 2);

        // 迁移不再自动写 pre-migrate-v0 备份文件。
        let pre_migrate: Vec<String> = std::fs::read_dir(dir.join("backups"))
            .ok()
            .map(|entries| {
                entries
                    .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                    .filter(|name| name.starts_with("pre-migrate-v0-"))
                    .collect()
            })
            .unwrap_or_default();
        assert!(pre_migrate.is_empty(), "旧库迁移不应再自动备份：{pre_migrate:?}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 语料缓存：同一版本复用同一个 Arc；写入 / 删除后版本递增、缓存失效。
    #[tokio::test]
    async fn corpus_cache_reuses_same_version_and_invalidates_on_write() {
        let (dir, store) = temp_store("corpus_cache_version").await;

        let empty = store.load_all_cached(None).await.unwrap();
        assert_eq!(empty.len(), 0);
        let v0 = store.version();

        store.append(&[record("c-1", "a.md")]).await.unwrap();
        assert!(store.version() > v0, "写入应递增知识库版本号");

        let first = store.load_all_cached(None).await.unwrap();
        let second = store.load_all_cached(None).await.unwrap();
        assert!(Arc::ptr_eq(&first, &second), "同一版本应复用缓存的 Arc 而不是重新扫表");
        assert_eq!(first.len(), 1);

        store.delete_by_source("a.md").await.unwrap();
        let after_delete = store.load_all_cached(None).await.unwrap();
        assert!(after_delete.is_empty(), "删除后缓存必须失效");
        assert!(!Arc::ptr_eq(&first, &after_delete));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 删除文档时，向量（vec0 虚表）与文档行必须一起清理，不能留下孤儿数据。
    #[tokio::test]
    async fn delete_removes_vectors_and_documents_together() {
        let (dir, store) = temp_store("delete_cleans_vectors").await;

        let mut a_vec = vec![0.0_f32; EMBEDDING_DIM];
        a_vec[0] = 1.0;
        let mut b_vec = vec![0.0_f32; EMBEDDING_DIM];
        b_vec[0] = 2.0;
        let make = |id: &str, source: &str, vector: Vec<f32>| ChunkRecord {
            id: id.to_string(),
            text: format!("{id} 正文"),
            vector,
            source: source.to_string(),
            chunk_path: String::new(),
            collection_id: DEFAULT_COLLECTION_ID.to_string(),
        };
        store
            .append(&[
                make("a-1", "a.md", a_vec.clone()),
                make("a-2", "a.md", a_vec.clone()),
                make("b-1", "b.md", b_vec),
            ])
            .await
            .unwrap();

        let deleted = store.delete_by_source("a.md").await.unwrap();
        assert_eq!(deleted, 2);

        let vector_rows: i64 = store
            .db
            .with_read_conn(|conn| conn.query_row("SELECT COUNT(*) FROM chunk_vectors", [], |row| row.get(0)))
            .unwrap();
        let document_rows: i64 = store
            .db
            .with_read_conn(|conn| conn.query_row("SELECT COUNT(*) FROM documents", [], |row| row.get(0)))
            .unwrap();
        assert_eq!(vector_rows, 1, "vec0 里只应剩 b.md 的向量");
        assert_eq!(document_rows, 1, "documents 里只应剩 b.md");

        let (hits, _) = store.vector_search_with_distance(&a_vec, 10, None).await.unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "b-1", "已删除的 a.md 不应再被召回");

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 检索延迟基准（默认忽略）：`cargo test --release -p server bench_vector_search -- --ignored --nocapture`
    #[tokio::test]
    #[ignore = "benchmark: run with --release --ignored --nocapture"]
    async fn bench_vector_search_scales_1k_10k_50k() {
        use std::time::Instant;

        let mut seed = 0x9E37_79B9_7F4A_7C15_u64;
        let mut next_vec = move || {
            let mut vector = vec![0.0_f32; EMBEDDING_DIM];
            for slot in vector.iter_mut() {
                seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                let unit = ((seed >> 33) as u32) as f32 / u32::MAX as f32;
                *slot = unit - 0.5;
            }
            vector
        };

        for size in [1_000usize, 10_000, 50_000] {
            let (dir, store) = temp_store(&format!("bench_{size}")).await;

            let insert_started = Instant::now();
            let batch_size = 2_000usize;
            let mut index = 0usize;
            while index < size {
                let end = (index + batch_size).min(size);
                let records: Vec<ChunkRecord> = (index..end)
                    .map(|i| ChunkRecord {
                        id: format!("b-{i:06}"),
                        text: format!("bench chunk {i}"),
                        vector: next_vec(),
                        source: format!("doc-{:04}.md", i / 20),
                        chunk_path: String::new(),
                        collection_id: if i % 2 == 0 { "default".to_string() } else { "bench".to_string() },
                    })
                    .collect();
                store.append(&records).await.unwrap();
                index = end;
            }
            let insert_ms = insert_started.elapsed().as_secs_f64() * 1000.0;

            let queries: Vec<Vec<f32>> = (0..60).map(|_| next_vec()).collect();
            let mut unfiltered = Vec::with_capacity(50);
            let mut filtered = Vec::with_capacity(50);
            for (q, query) in queries.iter().enumerate() {
                let t = Instant::now();
                let (hits, _) = store.vector_search_with_distance(query, 20, None).await.unwrap();
                assert_eq!(hits.len(), 20.min(size));
                if q >= 10 {
                    unfiltered.push(t.elapsed().as_secs_f64() * 1000.0);
                }
                let t = Instant::now();
                let (hits, _) = store.vector_search_with_distance(query, 20, Some("default")).await.unwrap();
                assert!(hits.len() <= 20 && hits.iter().all(|h| h.collection_id == "default"));
                if q >= 10 {
                    filtered.push(t.elapsed().as_secs_f64() * 1000.0);
                }
            }
            let stats = |mut values: Vec<f64>| {
                values.sort_by(|a, b| a.partial_cmp(b).unwrap());
                let n = values.len();
                (values[n / 2], values[(n as f64 * 0.95) as usize], values[n - 1])
            };
            let (u50, u95, umax) = stats(unfiltered);
            let (f50, f95, fmax) = stats(filtered);
            let db_bytes = std::fs::metadata(dir.join("chunks.db")).map(|m| m.len()).unwrap_or(0);
            println!(
                "[bench] chunks={size:>6} db={:.1}MB seed={insert_ms:.0}ms | all p50={u50:.2}ms p95={u95:.2}ms max={umax:.2}ms | collection p50={f50:.2}ms p95={f95:.2}ms max={fmax:.2}ms",
                db_bytes as f64 / 1_048_576.0
            );

            drop(store);
            let _ = std::fs::remove_dir_all(&dir);
        }
    }    #[tokio::test]
    async fn list_collections_aggregates_per_collection() {
        let (dir, store) = temp_store("list_collections_grouped").await;

        store
            .append(&[
                record("d-1", "a.md"),
                record("d-2", "a.md"),
                record_in("x-1", "a.md", "test-a"),
                record_in("x-2", "b.md", "test-a"),
                record_in("y-1", "c.md", "test-b"),
            ])
            .await
            .expect("failed to append");

        assert_eq!(
            store.list_collections().await.expect("list_collections failed"),
            vec![
                CollectionSummary {
                    id: "default".to_string(),
                    chunk_count: 2,
                    source_count: 1,
                },
                CollectionSummary {
                    id: "test-a".to_string(),
                    chunk_count: 2,
                    source_count: 2,
                },
                CollectionSummary {
                    id: "test-b".to_string(),
                    chunk_count: 1,
                    source_count: 1,
                },
            ]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 不传集合 → 向量召回与全表扫描都覆盖所有集合。
    #[tokio::test]
    async fn retrieval_without_collection_id_scans_all() {
        let (dir, store) = temp_store("recall_all_collections").await;
        let vector = seed_three_collections(&store).await;

        let (all, _) = store
            .vector_search_with_distance(&vector, 20, None)
            .await
            .expect("vector search failed");
        assert_eq!(all.len(), 3, "不传集合时应召回全库");
        assert_eq!(store.load_all(None).await.unwrap().len(), 3, "BM25 语料也应全库载入");

        // 空串 / 纯空白等价于不传：仍全库。
        assert_eq!(store.load_all(Some("  ")).await.unwrap().len(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 传集合 → 召回结果 100% 属于该集合（过滤在召回层，不是召回后再筛）。
    #[tokio::test]
    async fn retrieval_with_collection_id_filters_recall() {
        let (dir, store) = temp_store("recall_collection_filter").await;
        let vector = seed_three_collections(&store).await;

        let (filtered, distances) = store
            .vector_search_with_distance(&vector, 20, Some("test-a"))
            .await
            .expect("vector search failed");
        assert_eq!(filtered.len(), 2);
        assert_eq!(filtered.len(), distances.len(), "chunks 与 distances 必须等长");
        assert!(
            filtered.iter().all(|row| row.collection_id == "test-a"),
            "召回结果必须全部属于 test-a：{:?}",
            filtered.iter().map(|row| &row.collection_id).collect::<Vec<_>>()
        );

        let scanned = store.load_all(Some("test-a")).await.unwrap();
        assert_eq!(scanned.len(), 2, "BM25 语料载入同样按集合过滤");
        assert!(scanned.iter().all(|row| row.collection_id == "test-a"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 向量检索按距离升序、limit 生效。
    #[tokio::test]
    async fn vector_search_orders_by_distance_and_respects_limit() {
        let (dir, store) = temp_store("vector_order_limit").await;

        let mut near = vec![0.0_f32; EMBEDDING_DIM];
        near[0] = 1.0;
        let mut mid = vec![0.0_f32; EMBEDDING_DIM];
        mid[0] = 2.0;
        let mut far = vec![0.0_f32; EMBEDDING_DIM];
        far[0] = 5.0;

        let make = |id: &str, vector: Vec<f32>| ChunkRecord {
            id: id.to_string(),
            text: format!("{id} 正文"),
            vector,
            source: format!("{id}.md"),
            chunk_path: String::new(),
            collection_id: DEFAULT_COLLECTION_ID.to_string(),
        };
        store
            .append(&[make("far", far), make("near", near), make("mid", mid)])
            .await
            .expect("append");

        let query = {
            let mut v = vec![0.0_f32; EMBEDDING_DIM];
            v[0] = 1.0;
            v
        };
        let (hits, distances) = store
            .vector_search_with_distance(&query, 2, None)
            .await
            .expect("search");
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert_eq!(ids, vec!["near", "mid"]);
        assert_eq!(distances.len(), 2);
        assert!(distances[0] <= distances[1]);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 三个集合各 1 条、向量完全相同，返回查询向量。
    async fn seed_three_collections(store: &ChunkStore) -> Vec<f32> {
        let mut vector = vec![0.0_f32; EMBEDDING_DIM];
        vector[0] = 1.0;

        let records: Vec<ChunkRecord> = ["default", "test-a", "test-a"]
            .iter()
            .enumerate()
            .map(|(index, collection)| ChunkRecord {
                id: format!("r-{index}"),
                text: format!("集合 {collection} 的正文"),
                vector: vector.clone(),
                source: format!("s{index}.md"),
                chunk_path: String::new(),
                collection_id: collection.to_string(),
            })
            .collect();

        store.append(&records).await.expect("failed to append");
        vector
    }
}
#[cfg(test)]
mod kb_maintenance_tests {
    use super::*;
    use super::tests::{record, temp_store};
    use crate::test_util::TestDir;

    fn unit_vector(index: usize, value: f32) -> Vec<f32> {
        let mut vector = vec![0.0_f32; EMBEDDING_DIM];
        vector[index] = value;
        vector
    }

    #[tokio::test]
    async fn metadata_roundtrip_and_vector_replacement() {
        let dir = TestDir::new("kb_maintenance");
        let store = ChunkStore::connect(dir.join("chunks.db").to_str().unwrap())
            .await
            .expect("connect");

        store
            .append(&[
                ChunkRecord {
                    id: "c-1".to_string(),
                    text: "第一章 正文".to_string(),
                    vector: unit_vector(0, 1.0),
                    source: "notes.md".to_string(),
                    chunk_path: "第一章".to_string(),
                    collection_id: DEFAULT_COLLECTION_ID.to_string(),
                },
                ChunkRecord {
                    id: "c-2".to_string(),
                    text: "第二章 正文".to_string(),
                    vector: unit_vector(0, 3.0),
                    source: "notes.md".to_string(),
                    chunk_path: "第二章".to_string(),
                    collection_id: DEFAULT_COLLECTION_ID.to_string(),
                },
            ])
            .await
            .expect("append");

        // 文档元数据：sha256 / size_bytes / mime 落库
        let updated = store
            .set_document_metadata("notes.md", DEFAULT_COLLECTION_ID, "abc123", 2048, "text/markdown")
            .await
            .expect("set metadata");
        assert_eq!(updated, 1);
        let (sha, size, mime): (String, i64, String) = store
            .db
            .with_read_conn(|conn| {
                conn.query_row(
                    "SELECT sha256, size_bytes, mime FROM documents WHERE source = 'notes.md' AND collection_id = ?1",
                    params![DEFAULT_COLLECTION_ID],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
            })
            .expect("read metadata");
        assert_eq!((sha.as_str(), size, mime.as_str()), ("abc123", 2048, "text/markdown"));

        // 分页读取切片清单（重建索引入口）
        let chunks = store.chunk_texts_page(0, 256).expect("chunk page");
        assert_eq!(chunks.len(), 2);
        assert!(chunks.iter().any(|(_, id, cid, text)| {
            id == "c-1" && cid == DEFAULT_COLLECTION_ID && text == "第一章 正文"
        }));

        // 替换向量前：查询 [1,0,...] 最近的是 c-1（向量相同，距离 0）
        let query = unit_vector(0, 1.0);
        let (before, _) = store
            .vector_search_with_distance(&query, 2, None)
            .await
            .expect("search before");
        assert_eq!(before[0].id, "c-1");

        let replaced = store
            .replace_vectors_for_chunks(
                &[
                    ("c-1".to_string(), DEFAULT_COLLECTION_ID.to_string(), unit_vector(0, 9.0)),
                    ("c-2".to_string(), DEFAULT_COLLECTION_ID.to_string(), unit_vector(0, 0.5)),
                ],
                "model-b",
            )
            .await
            .expect("replace vectors");
        assert_eq!(replaced, 2);

        // 替换后：新向量生效，最近的是 c-2，且向量总数仍为 2（没有残留旧向量）
        let (after, _) = store
            .vector_search_with_distance(&query, 5, None)
            .await
            .expect("search after");
        assert_eq!(after.len(), 2);
        assert_eq!(after[0].id, "c-2");
        assert_eq!(after[1].id, "c-1");

        let model: String = store
            .db
            .with_read_conn(|conn| {
                conn.query_row(
                    "SELECT embed_model FROM documents WHERE source = 'notes.md' AND collection_id = ?1",
                    params![DEFAULT_COLLECTION_ID],
                    |row| row.get(0),
                )
            })
            .expect("read embed_model");
        assert_eq!(model, "model-b");
    }

    fn embed_model_of(store: &ChunkStore, source: &str) -> Option<String> {
        store
            .db
            .with_read_conn(|conn| {
                conn.query_row(
                    "SELECT embed_model FROM documents WHERE source = ?1 AND collection_id = ?2",
                    params![source, DEFAULT_COLLECTION_ID],
                    |row| row.get(0),
                )
                .optional()
            })
            .expect("read embed_model")
            .flatten()
    }

    #[tokio::test]
    async fn replace_vectors_for_chunks_only_marks_fully_rebuilt_documents() {
        let (dir, store) = temp_store("kb_selective_fingerprint").await;
        store
            .append(&[
                record("a-1", "a.md"),
                record("a-2", "a.md"),
                record("b-1", "b.md"),
            ])
            .await
            .expect("append");

        // 模拟重建期间 a.md 新增了一块（由摄入写入 model-b 向量），本轮重建仅覆盖 a-1/a-2 与 b-1。
        store
            .append(&[record("a-3", "a.md")])
            .await
            .expect("append during reindex");
        let written = store
            .replace_vectors_for_chunks(
                &[
                    ("a-1".to_string(), DEFAULT_COLLECTION_ID.to_string(), unit_vector(0, 2.0)),
                    ("a-2".to_string(), DEFAULT_COLLECTION_ID.to_string(), unit_vector(0, 2.0)),
                    ("b-1".to_string(), DEFAULT_COLLECTION_ID.to_string(), unit_vector(0, 2.0)),
                    ("gone-1".to_string(), DEFAULT_COLLECTION_ID.to_string(), unit_vector(0, 2.0)),
                ],
                "model-a",
            )
            .await
            .expect("replace_vectors_for_chunks");
        assert_eq!(written, 3, "已删除的 chunk 不应写入孤儿向量");
        assert_eq!(embed_model_of(&store, "b.md").as_deref(), Some("model-a"));
        assert_eq!(
            embed_model_of(&store, "a.md"),
            None,
            "a.md 有新切片未参与本轮重建，不得被错标为 model-a"
        );

        let missing: i64 = store
            .db
            .with_read_conn(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM chunk_vectors WHERE chunk_id = 'gone-1'",
                    [],
                    |row| row.get(0),
                )
            })
            .expect("count orphan vectors");
        assert_eq!(missing, 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn reindex_staging_commits_in_one_transaction_and_cleans_temp_table() {
        let (dir, store) = temp_store("kb_reindex_staging").await;
        store
            .append(&[record("s-1", "doc.md"), record("s-2", "doc.md")])
            .await
            .expect("append");

        store.begin_reindex_staging().expect("begin staging");
        store
            .append_reindex_staging(&[
                ("s-1".to_string(), DEFAULT_COLLECTION_ID.to_string(), unit_vector(0, 7.0)),
            ])
            .expect("append batch 1");
        store
            .append_reindex_staging(&[
                ("s-2".to_string(), DEFAULT_COLLECTION_ID.to_string(), unit_vector(0, 0.25)),
                ("ghost".to_string(), DEFAULT_COLLECTION_ID.to_string(), unit_vector(0, 1.0)),
            ])
            .expect("append batch 2");

        let written = store
            .commit_reindex_staging("staging-fp")
            .await
            .expect("commit staging");
        assert_eq!(written, 2);
        assert_eq!(embed_model_of(&store, "doc.md").as_deref(), Some("staging-fp"));

        let (hits, _) = store
            .vector_search_with_distance(&unit_vector(0, 1.0), 5, None)
            .await
            .expect("search");
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].id, "s-2");

        let temp_rows: i64 = store
            .db
            .with_conn(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM sqlite_temp_master WHERE name = 'reindex_vectors_staging'",
                    [],
                    |row| row.get(0),
                )
            })
            .expect("check temp table");
        assert_eq!(temp_rows, 0, "提交后临时表应清理");

        // 中止路径同样清理临时表。
        store.begin_reindex_staging().expect("begin staging again");
        store
            .append_reindex_staging(&[(
                "s-1".to_string(),
                DEFAULT_COLLECTION_ID.to_string(),
                unit_vector(0, 99.0),
            )])
            .expect("append staging");
        store.abort_reindex_staging();
        let (after_abort, _) = store
            .vector_search_with_distance(&unit_vector(0, 1.0), 5, None)
            .await
            .expect("search after abort");
        assert_eq!(after_abort[1].id, "s-1", "中止不应改写线上向量");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
