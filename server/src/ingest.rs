//! 文档摄入：解析 → 分块 → 嵌入 → 按 (source, collection_id) 覆盖写入；先删旧再写新。

use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex, OnceLock,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use tokio::sync::{OwnedRwLockReadGuard, OwnedRwLockWriteGuard};

use axum::{
    extract::{Path as AxumPath, State},
    Json,
};
use serde::{Deserialize, Serialize};
use walkdir::WalkDir;

use crate::{
    auth::AuthUser,
    chunker::{self, DocKind},
    error::AppError,
    state::AppState,
    store::{ChunkRecord, ChunkStore},
};

/// 单文件体积上限：整份读入内存再分块，必须有上限兜底。
const MAX_TEXT_BYTES: u64 = 20 * 1024 * 1024;
const MAX_DOCX_BYTES: u64 = 20 * 1024 * 1024;
/// Office 文档（.pptx / .xlsx）体积上限，与 docx 一致。
const MAX_OFFICE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_PDF_BYTES: u64 = 100 * 1024 * 1024;
/// 图片上限：原图整体 base64 后发给多模态模型，10 MB 已足够容纳手机照片。
const MAX_IMAGE_BYTES: u64 = 10 * 1024 * 1024;
/// `.docx` 内部 `word/document.xml` 解压后的读取上限（防解压炸弹）。
const MAX_DOCX_XML_BYTES: u64 = 64 * 1024 * 1024;

/// 图片摄入：让多模态模型只做 OCR/版面抽取，输出 Markdown，便于后续分块与引用。
const IMAGE_OCR_SYSTEM_PROMPT: &str = "你是一个严谨的 OCR 与版面理解助手。\n规则：\n1. 只输出图片里实际存在的文字内容，不解释、不总结、不补充\n2. 保持原有阅读顺序与段落结构，可用 Markdown 标题/列表\n3. 数学公式用 LaTeX 表示（行内 $...$，独立公式 $$...$$）\n4. 图片没有可识别文字时只回复：未识别到文字";

const IMAGE_OCR_USER_PROMPT: &str = "请识别并提取这张图片中的全部文字内容，按 Markdown 输出。";

/// 同步文件解析（PDF / Office / 纯文本读取）并发上限：最多 2 个并行，避免大文件解析占满阻塞线程池与内存。
static PARSE_LIMIT: OnceLock<tokio::sync::Semaphore> = OnceLock::new();

fn parse_limit() -> &'static tokio::sync::Semaphore {
    PARSE_LIMIT.get_or_init(|| tokio::sync::Semaphore::new(2))
}

/// 把同步解析放进阻塞线程池执行（不卡住 tokio worker），并用信号量限制并发数。
async fn run_blocking_parse<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce() -> Result<T, String> + Send + 'static,
{
    let _permit = parse_limit()
        .acquire()
        .await
        .map_err(|_| "解析任务调度失败".to_string())?;
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|error| format!("解析任务异常终止：{error}"))?
}

fn kind_label(kind: DocKind) -> &'static str {
    match kind {
        DocKind::Markdown | DocKind::PlainText => "纯文本 / Markdown",
        DocKind::Docx => "Word 文档",
        DocKind::Pptx => "演示文稿（PPT）",
        DocKind::Xlsx => "表格（Excel）",
        DocKind::Pdf => "PDF",
        DocKind::Image => "图片",
    }
}

fn max_bytes_for(kind: DocKind) -> u64 {
    match kind {
        DocKind::Markdown | DocKind::PlainText => MAX_TEXT_BYTES,
        DocKind::Docx => MAX_DOCX_BYTES,
        DocKind::Pptx | DocKind::Xlsx => MAX_OFFICE_BYTES,
        DocKind::Pdf => MAX_PDF_BYTES,
        DocKind::Image => MAX_IMAGE_BYTES,
    }
}

fn image_mime(path: &Path) -> Result<&'static str, String> {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("png") => Ok("image/png"),
        Some("jpg") | Some("jpeg") => Ok("image/jpeg"),
        Some("webp") => Ok("image/webp"),
        _ => Err("仅支持 .png / .jpg / .jpeg / .webp 图片".to_string()),
    }
}

fn image_data_url(path: &Path) -> Result<String, String> {
    use base64::{engine::general_purpose::STANDARD, Engine as _};
    let mime = image_mime(path)?;
    let bytes = std::fs::read(path).map_err(|error| format!("无法读取图片：{error}"))?;
    if bytes.is_empty() {
        return Err("图片文件为空".to_string());
    }
    Ok(format!("data:{mime};base64,{}", STANDARD.encode(bytes)))
}

/// 文件体积校验：超限返回中文可读错误（进 failed_files，不中断批次）。
fn ensure_file_size(kind: DocKind, bytes: u64) -> Result<(), String> {
    let cap = max_bytes_for(kind);
    if bytes > cap {
        return Err(format!(
            "文件过大（{:.1} MB），超过 {} 上限 {} MB",
            bytes as f64 / 1_048_576.0,
            kind_label(kind),
            cap / 1_048_576
        ));
    }
    Ok(())
}

/// 流式计算文件 SHA-256（64 KB 缓冲，不把大文件整份读进内存）。
fn file_sha256(path: &Path) -> Result<String, String> {
    use sha2::{Digest, Sha256};
    use std::io::Read;

    let mut file = std::fs::File::open(path).map_err(|error| format!("无法读取文件：{error}"))?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("读取文件失败：{error}"))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// 文档 MIME 类型（写入 documents.mime）。
fn mime_for(kind: DocKind, path: &Path) -> &'static str {
    match kind {
        DocKind::Markdown => "text/markdown",
        DocKind::PlainText => "text/plain",
        DocKind::Pdf => "application/pdf",
        DocKind::Docx => {
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
        }
        DocKind::Pptx => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        DocKind::Xlsx => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        DocKind::Image => match path
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|ext| ext.to_ascii_lowercase())
            .as_deref()
        {
            Some("png") => "image/png",
            Some("webp") => "image/webp",
            _ => "image/jpeg",
        },
    }
}

#[derive(Debug, Deserialize)]
pub struct IngestRequest {
    pub file_path: String,
    /// 轻集合 ID；缺省 / 空串 = `"default"`。集合由 ingest 隐式创建，不单独提供创建接口。
    #[serde(default)]
    pub collection_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct IngestResponse {
    pub chunks: usize,
    pub source: String,
    /// 本次写入的集合 ID（新增字段，旧字段语义不变）。
    pub collection_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub files: Option<Vec<FileSummary>>,
    /// 摄入前确实删掉了同 `source` 的旧片段。
    pub replaced: bool,
    /// 解析失败被跳过的文件（不中断批次）。
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub failed_files: Vec<FailedFile>,
    /// 成功入库的 source 列表（目录摄入时有意义）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub completed: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct FailedFile {
    pub source: String,
    pub error: String,
}

#[derive(Debug, Serialize)]
pub struct FileSummary {
    pub source: String,
    pub chunks: usize,
}

struct FileOutcome {
    summary: FileSummary,
    replaced: bool,
}

enum FileResult {
    Success(FileOutcome),
    Failed { source: String, error: String },
}

/// 错误分类：FileError（文件内容相关，进 failed_files）vs EnvError（环境/基础设施，立即 500）。
#[derive(Debug)]
enum IngestError {
    /// 文件内容相关错误：读取失败、PDF 解析失败、非 UTF-8、非法扩展名、分块失败。
    FileError { source: String, error: String },
    /// 环境/基础设施错误：嵌入模型不可用、表结构异常、写入失败。
    EnvError(AppError),
    /// 用户请求取消（批处理任务级）。
    Cancelled,
}

/// 单文件处理钩子：分块嵌入阶段的进度回调与取消标志（普通同步接口传空实现）。
struct IngestHooks<'a> {
    cancel: Option<&'a AtomicBool>,
    on_chunk: Option<&'a (dyn Fn(usize, usize) + Send + Sync)>,
}

const NO_HOOKS: IngestHooks<'static> = IngestHooks {
    cancel: None,
    on_chunk: None,
};

impl From<AppError> for IngestError {
    fn from(err: AppError) -> Self {
        IngestError::EnvError(err)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReplaceOutcome {
    replaced: bool,
}

/// 所有摄入与重建入口的全局写协调读锁：彼此可并发，恢复备份时独占写锁。
pub(crate) static WRITE_COORDINATION: OnceLock<Arc<tokio::sync::RwLock<()>>> = OnceLock::new();
/// 恢复备份进行中：阻止新的导入 / 重建请求进入。
static RESTORE_IN_PROGRESS: AtomicBool = AtomicBool::new(false);

pub(crate) fn write_coordination() -> &'static Arc<tokio::sync::RwLock<()>> {
    WRITE_COORDINATION.get_or_init(|| Arc::new(tokio::sync::RwLock::new(())))
}

/// 摄入 / 重建入口获取读锁；恢复已开始或正在等待写锁时立即拒绝新请求。
pub(crate) fn acquire_ingest_read_guard() -> Result<OwnedRwLockReadGuard<()>, AppError> {
    if RESTORE_IN_PROGRESS.load(Ordering::SeqCst) {
        return Err(AppError::bad_request("数据库恢复中，请稍后再试"));
    }
    write_coordination()
        .clone()
        .try_read_owned()
        .map_err(|_| AppError::bad_request("数据库恢复中，请稍后再试"))
}

/// 恢复中标记的 RAII 守卫：即使等待写锁的 future 被取消 / 丢弃，标记也会被清除。
struct RestoreInProgressGuard;

impl RestoreInProgressGuard {
    fn new() -> Self {
        RESTORE_IN_PROGRESS.store(true, Ordering::SeqCst);
        Self
    }
}

impl Drop for RestoreInProgressGuard {
    fn drop(&mut self) {
        RESTORE_IN_PROGRESS.store(false, Ordering::SeqCst);
    }
}

/// 恢复备份独占写守卫：标记恢复中 → 取消所有在途后台导入 → 等待在途写入 / 重建收尾。
/// 不持有其他锁等待同一锁，避免死锁；守卫 drop 时先释放写锁再清除恢复中标记。
pub(crate) async fn acquire_restore_write_guard() -> Result<RestoreWriteGuard, AppError> {
    let in_progress = RestoreInProgressGuard::new();
    cancel_all_ingest_jobs();
    let guard = write_coordination().clone().write_owned().await;
    Ok(RestoreWriteGuard {
        guard: Some(guard),
        _in_progress: in_progress,
    })
}

pub(crate) struct RestoreWriteGuard {
    guard: Option<OwnedRwLockWriteGuard<()>>,
    // 字段声明顺序决定 drop 顺序：先释放写锁，再清除 RESTORE_IN_PROGRESS。
    _in_progress: RestoreInProgressGuard,
}

impl Drop for RestoreWriteGuard {
    fn drop(&mut self) {
        drop(self.guard.take());
    }
}

pub async fn ingest(
    _auth: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<IngestRequest>,
) -> Result<Json<IngestResponse>, AppError> {
    let _write_guard = acquire_ingest_read_guard()?;
    if request.file_path.trim().is_empty() {
        return Err(AppError::bad_request("`file_path` must not be empty"));
    }

    let collection_id = crate::store::normalize_collection_id(request.collection_id.as_deref())
        .unwrap_or_else(|| crate::store::DEFAULT_COLLECTION_ID.to_string());

    // 知识库匿名可检索：禁止把数据库本体 / 备份 / 系统敏感文件摄入后泄露。
    let path = state.path_guard.check_ingest_source(&request.file_path)?;
    let metadata = std::fs::metadata(&path).map_err(|error| {
        AppError::bad_request(format!(
            "file not found or not accessible: {} ({error})",
            path.display()
        ))
    })?;

    let is_directory = metadata.is_dir();

    let targets = if is_directory {
        collect_supported_files(&path)?
    } else {
        vec![(path.clone(), default_source(&path))]
    };

    if targets.is_empty() {
        return Err(AppError::bad_request(format!(
            "no supported files (.md/.txt/.pdf/.docx) found under {}",
            path.display()
        )));
    }

    let mut total = 0usize;
    let mut summaries = Vec::with_capacity(targets.len());
    let mut replaced = false;
    let mut failed_files: Vec<FailedFile> = Vec::new();
    let mut completed: Vec<String> = Vec::new();

    for (target, target_source) in &targets {
        match ingest_file(&state, target, target_source, &collection_id, &NO_HOOKS).await {
            Ok(FileResult::Success(outcome)) => {
                total += outcome.summary.chunks;
                replaced |= outcome.replaced;
                completed.push(outcome.summary.source.clone());
                summaries.push(outcome.summary);
            }
            Ok(FileResult::Failed { source, error }) => {
                tracing::warn!(source = %source, "{error}");
                failed_files.push(FailedFile { source, error });
            }
            Err(IngestError::FileError { source, error }) => {
                tracing::warn!(source = %source, "{error}");
                failed_files.push(FailedFile { source, error });
            }
            Err(IngestError::EnvError(app_error)) => {
                // 环境错误：立即返回 500，但响应体包含已完成和已失败的文件列表。
                return Err(ingest_env_error(app_error, completed, failed_files));
            }
            Err(IngestError::Cancelled) => unreachable!("同步接口不提供取消能力"),
        }
    }

    if summaries.is_empty() && !failed_files.is_empty() {
        let detail = failed_files
            .iter()
            .map(|f| format!("{}: {}", f.source, f.error))
            .collect::<Vec<_>>()
            .join("; ");
        return Err(AppError::bad_request(format!(
            "all files failed to parse: {detail}"
        )));
    }

    let source = if is_directory {
        format!(
            "{}/",
            path.file_name()
                .and_then(|name| name.to_str())
                .unwrap_or(".")
        )
    } else {
        summaries
            .first()
            .map(|summary| summary.source.clone())
            .unwrap_or_default()
    };

    Ok(Json(IngestResponse {
        chunks: total,
        source,
        collection_id,
        files: is_directory.then_some(summaries),
        replaced,
        failed_files,
        completed,
    }))
}

/// 构造环境错误的 500 响应，包含已完成和已失败的文件列表。
fn ingest_env_error(
    error: AppError,
    completed: Vec<String>,
    failed_files: Vec<FailedFile>,
) -> AppError {
    let (status, message) = match &error {
        AppError::BadRequest(msg) => (axum::http::StatusCode::BAD_REQUEST, msg.clone()),
        AppError::Unauthorized(msg) => (axum::http::StatusCode::UNAUTHORIZED, msg.clone()),
        AppError::NotFound(msg) => (axum::http::StatusCode::NOT_FOUND, msg.clone()),
        AppError::Upstream(msg) => (axum::http::StatusCode::BAD_GATEWAY, msg.clone()),
        AppError::Timeout(msg) => (axum::http::StatusCode::GATEWAY_TIMEOUT, msg.clone()),
        AppError::Internal(err) => {
            tracing::error!(error = %format!("{err:#}"), "ingest environment error");
            (
                axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                crate::error::INTERNAL_ERROR_MESSAGE.to_string(),
            )
        }
        AppError::InternalWithBody { .. } => unreachable!(),
    };

    let body = serde_json::json!({
        "error": message,
        "completed": completed,
        "failed_files": failed_files,
    });

    AppError::InternalWithBody {
        status,
        body,
        original: Box::new(error),
    }
}

/// 摄入单个文件；文件内容相关错误返回 `IngestError::FileError`，环境错误返回 `IngestError::EnvError`。
async fn ingest_file(
    state: &AppState,
    path: &Path,
    source: &str,
    collection_id: &str,
    hooks: &IngestHooks<'_>,
) -> Result<FileResult, IngestError> {
    let kind = DocKind::from_path(path).ok_or_else(|| {
        let extension = path
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or("<none>");
        IngestError::FileError {
            source: source.to_string(),
            error: format!(
                "unsupported file extension `.{extension}`: only .md, .txt, .pdf, .docx, .pptx, .xlsx, and images (.png/.jpg/.jpeg/.webp) are supported"
            ),
        }
    })?;

    let source = source.to_string();

    // 固定本次文档的嵌入配置快照：整份文档所有批次共用同一个文档专用 embedder，
    // 避免共享 Embedder 在摄入期间被热更新，导致前后批次向量来自不同模型、指纹错配。
    let embed_cfg = state.configs.snapshot().embed.clone();
    let embed_fingerprint = crate::settings::embed_fingerprint(&embed_cfg);
    let embedder = crate::embedder::Embedder::with_api_key(
        &embed_cfg.base_url,
        &embed_cfg.model,
        &embed_cfg.api_key,
    )
    .map_err(|error| {
        IngestError::EnvError(AppError::internal(anyhow::anyhow!(
            "failed to build pinned embedder for {source}: {error:#}"
        )))
    })?;

    let source_stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&source)
        .to_string();

    // 体积上限：整份读入内存前先按类型校验。
    if let Ok(metadata) = std::fs::metadata(path) {
        if let Err(error) = ensure_file_size(kind, metadata.len()) {
            return Err(IngestError::FileError {
                source: source.clone(),
                error,
            });
        }
    }

    let (content, chunk_kind) = if kind == DocKind::Pdf {
        let parse_path = path.to_path_buf();
        let parsed = run_blocking_parse(move || {
            pdf_extract::extract_text(&parse_path).map_err(|error| error.to_string())
        })
        .await;
        match parsed {
            Ok(text) => {
                let cleaned = normalize_pdf_text(&text);
                if cleaned.trim().is_empty() {
                    return Ok(FileResult::Failed {
                        source: source.clone(),
                        error: "PDF 提取不到文字（可能是扫描件或图片 PDF；当前不支持扫描件 OCR，可把页面截图后作为图片入库或直接在对话页用图片提问）".to_string(),
                    });
                }
                (cleaned, DocKind::Pdf)
            }
            Err(error) => {
                return Ok(FileResult::Failed {
                    source: source.clone(),
                    error: format!("PDF 解析失败：{error}"),
                });
            }
        }
    } else if kind == DocKind::Docx {
        let parse_path = path.to_path_buf();
        let parsed = run_blocking_parse(move || extract_docx_text(&parse_path)).await;
        match parsed {
            Ok(text) => {
                let cleaned = normalize_pdf_text(&text);
                if cleaned.trim().is_empty() {
                    return Ok(FileResult::Failed {
                        source: source.clone(),
                        error: "Word 文档提取不到文字（可能只有图片或表格外内容）".to_string(),
                    });
                }
                (cleaned, DocKind::Docx)
            }
            Err(error) => {
                return Ok(FileResult::Failed {
                    source: source.clone(),
                    error: format!("Word 文档解析失败：{error}"),
                });
            }
        }
    } else if kind == DocKind::Pptx {
        let parse_path = path.to_path_buf();
        let parsed = run_blocking_parse(move || extract_pptx_text(&parse_path)).await;
        match parsed {
            Ok(text) => {
                let cleaned = normalize_pdf_text(&text);
                if cleaned.trim().is_empty() {
                    return Ok(FileResult::Failed {
                        source: source.clone(),
                        error: "演示文稿提取不到文字（可能只有图片或图表）".to_string(),
                    });
                }
                (cleaned, DocKind::Pptx)
            }
            Err(error) => {
                return Ok(FileResult::Failed {
                    source: source.clone(),
                    error: format!("演示文稿解析失败：{error}"),
                });
            }
        }
    } else if kind == DocKind::Xlsx {
        let parse_path = path.to_path_buf();
        let parsed = run_blocking_parse(move || extract_xlsx_text(&parse_path)).await;
        match parsed {
            Ok(text) => {
                let cleaned = normalize_pdf_text(&text);
                if cleaned.trim().is_empty() {
                    return Ok(FileResult::Failed {
                        source: source.clone(),
                        error: "表格提取不到文字（可能是空工作簿或只有图表）".to_string(),
                    });
                }
                (cleaned, DocKind::Xlsx)
            }
            Err(error) => {
                return Ok(FileResult::Failed {
                    source: source.clone(),
                    error: format!("表格解析失败：{error}"),
                });
            }
        }
    } else if kind == DocKind::Image {
        if hooks
            .cancel
            .map(|flag| flag.load(Ordering::Relaxed))
            .unwrap_or(false)
        {
            return Err(IngestError::Cancelled);
        }
        let data_url = match image_data_url(path) {
            Ok(url) => url,
            Err(error) => {
                return Ok(FileResult::Failed {
                    source: source.clone(),
                    error,
                });
            }
        };
        let images = vec![data_url];
        match state
            .generator
            .generate_with_images(IMAGE_OCR_SYSTEM_PROMPT, IMAGE_OCR_USER_PROMPT, &images)
            .await
        {
            Ok((text, _stats)) => {
                let cleaned = normalize_pdf_text(&text);
                if cleaned.trim().is_empty() || cleaned.trim() == "未识别到文字" {
                    return Ok(FileResult::Failed {
                        source: source.clone(),
                        error: "图片中未识别到文字".to_string(),
                    });
                }
                (cleaned, DocKind::Image)
            }
            Err(error) => {
                return Ok(FileResult::Failed {
                    source: source.clone(),
                    error: format!(
                        "图片识别失败（请确认对话模型支持视觉，例如通过一键启动加载 mmproj）：{error}"
                    ),
                });
            }
        }
    } else {
        let parse_path = path.to_path_buf();
        let parsed = run_blocking_parse(move || {
            let bytes = std::fs::read(&parse_path)
                .map_err(|error| format!("cannot read {}: {error}", parse_path.display()))?;
            String::from_utf8(bytes)
                .map_err(|_| format!("{} is not valid UTF-8", parse_path.display()))
        })
        .await;
        let content = match parsed {
            Ok(text) => text,
            Err(error) => {
                return Err(IngestError::FileError {
                    source: source.clone(),
                    error,
                });
            }
        };
        (content, kind)
    };

    let chunks = chunker::chunk(&content, chunk_kind);
    if chunks.is_empty() {
        // 空文件也走覆盖流程：库里旧片段必须一起清掉，空 append 返回 Ok(0)。
        tracing::warn!(source = %source, "document produced no chunk, only stale chunks will be removed");
    }

    let batch_id = now_nanos();
    let mut records = Vec::with_capacity(chunks.len());

    // 每批最多 8 块一起送 /v1/embeddings：bge-m3 一次请求处理多条比逐条 HTTP 吞吐更高。
    const EMBED_BATCH_SIZE: usize = 8;
    for batch_start in (0..chunks.len()).step_by(EMBED_BATCH_SIZE) {
        if hooks
            .cancel
            .map(|flag| flag.load(Ordering::Relaxed))
            .unwrap_or(false)
        {
            return Err(IngestError::Cancelled);
        }
        let batch_end = (batch_start + EMBED_BATCH_SIZE).min(chunks.len());
        let texts: Vec<String> = chunks[batch_start..batch_end]
            .iter()
            .map(|chunk| chunk.text.clone())
            .collect();
        let vectors = embedder.embed_batch(&texts).await.map_err(|error| {
            IngestError::EnvError(AppError::upstream(format!(
                "embedding failed on chunks #{batch_start}..#{batch_end} of {source}: {error:#}"
            )))
        })?;
        if vectors.len() != texts.len() {
            return Err(IngestError::EnvError(AppError::internal(anyhow::anyhow!(
                "embedding service returned {} vectors for {} chunks of {source}",
                vectors.len(),
                texts.len()
            ))));
        }

        for (offset, (chunk, vector)) in chunks[batch_start..batch_end]
            .iter()
            .zip(vectors.into_iter())
            .enumerate()
        {
            let index = batch_start + offset;
            records.push(ChunkRecord {
                id: format!("{batch_id:x}-{index:04}"),
                text: chunk.text.clone(),
                vector,
                source: source.clone(),
                // chunker 返回 None 表示无标题结构，用文件名 stem 兜底保证 chunk_path 非空
                chunk_path: chunk.path.clone().unwrap_or(source_stem.clone()),
                collection_id: collection_id.to_string(),
            });
        }

        if let Some(on_chunk) = hooks.on_chunk {
            on_chunk(batch_end, chunks.len());
        }
    }

    // 最后一批嵌入完成后再次检查取消：取消发生在写入之前时保持旧片段不变。
    if hooks
        .cancel
        .map(|flag| flag.load(Ordering::Relaxed))
        .unwrap_or(false)
    {
        return Err(IngestError::Cancelled);
    }

    if let Some(on_chunk) = hooks.on_chunk {
        on_chunk(chunks.len(), chunks.len());
    }

    // 覆盖语义：先删旧、再写新（顺序不可颠倒，见模块头前置结论 4）。
    // 删除条件限定在同一集合内：同一文件可以同时存在于不同集合，互不覆盖。
    // 向量写入、旧片段删除与文档指纹记录在同一事务内提交。
    let outcome = replace_source(
        &state.store,
        &source,
        collection_id,
        &records,
        Some(&embed_fingerprint),
    )
    .await?;

    // 记录文档级元数据（sha256 / 字节数 / MIME）：仅用于去重与维护，失败只告警、不影响摄入结果。
    let size_bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
    match file_sha256(path) {
        Ok(sha256) => {
            if let Err(error) = state
                .store
                .set_document_metadata(&source, collection_id, &sha256, size_bytes, mime_for(kind, path))
                .await
            {
                tracing::warn!(source = %source, error = %format!("{error:#}"), "failed to persist document metadata");
            }
        }
        Err(error) => tracing::warn!(source = %source, %error, "failed to hash document; metadata skipped"),
    }

    tracing::info!(
        source = %source,
        collection = %collection_id,
        chunks = records.len(),
        kind = kind.as_str(),
        replaced = outcome.replaced,
        "document ingested"
    );

    Ok(FileResult::Success(FileOutcome {
        summary: FileSummary {
            source,
            chunks: records.len(),
        },
        replaced: outcome.replaced,
    }))
}

/// PDF 文本规整：保留段落边界，只折叠连续空行与行尾空白。空行不能压平，否则标题识别失效。
// ============================================================================
// 后台导入任务：进度轮询 + 取消（POST /api/ingest/jobs · GET /api/ingest/jobs/{id} · POST .../cancel）
// ============================================================================

#[derive(Debug, Clone, Serialize)]
pub struct IngestJobView {
    pub id: String,
    /// running | cancelling | done | failed | cancelled
    pub status: String,
    pub collection_id: String,
    pub total_files: usize,
    pub finished_files: usize,
    pub current_file: Option<String>,
    /// 当前文件已完成的块数 / 当前文件总块数
    pub current_chunk: usize,
    pub current_chunks: usize,
    /// 本次任务已写入的块数合计
    pub indexed_chunks: usize,
    pub completed: Vec<String>,
    pub failed_files: Vec<FailedFile>,
    pub error: Option<String>,
    pub chunks: usize,
    pub source: String,
}

struct IngestJob {
    cancel: AtomicBool,
    view: Mutex<IngestJobView>,
}

impl IngestJob {
    fn new(id: &str, collection_id: &str, total_files: usize) -> Self {
        Self {
            cancel: AtomicBool::new(false),
            view: Mutex::new(IngestJobView {
                id: id.to_string(),
                status: "running".to_string(),
                collection_id: collection_id.to_string(),
                total_files,
                finished_files: 0,
                current_file: None,
                current_chunk: 0,
                current_chunks: 0,
                indexed_chunks: 0,
                completed: Vec::new(),
                failed_files: Vec::new(),
                error: None,
                chunks: 0,
                source: String::new(),
            }),
        }
    }

    fn update(&self, f: impl FnOnce(&mut IngestJobView)) {
        if let Ok(mut guard) = self.view.lock() {
            f(&mut guard);
        }
    }

    fn snapshot(&self) -> IngestJobView {
        self.view
            .lock()
            .map(|guard| guard.clone())
            .unwrap_or_else(|_| IngestJob::new("poisoned", "", 0).snapshot())
    }
}

fn job_registry() -> &'static Mutex<HashMap<String, Arc<IngestJob>>> {
    static JOBS: OnceLock<Mutex<HashMap<String, Arc<IngestJob>>>> = OnceLock::new();
    JOBS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 启动后台导入任务，立即返回 `{ id }`；用 GET /api/ingest/jobs/{id} 轮询进度。
pub async fn start_ingest_job(
    _auth: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<IngestRequest>,
) -> Result<Json<serde_json::Value>, AppError> {
    // 读锁由后台任务全程持有：恢复备份取消 / 等待任务结束后才可取写锁覆盖数据库。
    let write_guard = acquire_ingest_read_guard()?;
    if request.file_path.trim().is_empty() {
        return Err(AppError::bad_request("`file_path` must not be empty"));
    }
    let collection_id = crate::store::normalize_collection_id(request.collection_id.as_deref())
        .unwrap_or_else(|| crate::store::DEFAULT_COLLECTION_ID.to_string());

    // 知识库匿名可检索：禁止把数据库本体 / 备份 / 系统敏感文件摄入后泄露。
    let path = state.path_guard.check_ingest_source(&request.file_path)?;
    let metadata = std::fs::metadata(&path).map_err(|error| {
        AppError::bad_request(format!(
            "file not found or not accessible: {} ({error})",
            path.display()
        ))
    })?;
    let is_directory = metadata.is_dir();
    let targets = if is_directory {
        collect_supported_files(&path)?
    } else {
        vec![(path.clone(), default_source(&path))]
    };
    if targets.is_empty() {
        return Err(AppError::bad_request(format!(
            "no supported files (.md/.txt/.pdf/.docx) found under {}",
            path.display()
        )));
    }

    let id = crate::db::new_id();
    let job = Arc::new(IngestJob::new(&id, &collection_id, targets.len()));
    if is_directory {
        // 目录任务一开始就标记目录来源：即使所有文件解析失败而提前结束，
        // 前端仍能把 failed_files.source 正确拼回原始绝对路径，只重试失败项。
        job.update(|view| {
            view.source = format!("{}/", default_source(&path));
        });
    }
    {
        let mut registry = job_registry()
            .lock()
            .map_err(|_| AppError::internal(anyhow::anyhow!("ingest job registry poisoned")))?;
        // 防止长运行进程里任务表无限增长：最多保留 32 条，超出时清掉最旧的已完成任务。
        if registry.len() >= 32 {
            let finished: Vec<String> = registry
                .iter()
                .filter(|(_, job)| {
                    let status = job.snapshot().status;
                    status != "running" && status != "cancelling"
                })
                .map(|(key, _)| key.clone())
                .take(16)
                .collect();
            for key in finished {
                registry.remove(&key);
            }
        }
        registry.insert(id.clone(), job.clone());
    }

    let spawned_job = job.clone();
    tokio::spawn(async move {
        let _write_guard = write_guard;
        run_ingest_job(state, spawned_job, targets, collection_id, is_directory, path).await;
    });

    Ok(Json(serde_json::json!({ "id": id })))
}

/// 取消所有在途后台导入任务（恢复备份前调用，避免长时间等待大文件解析/嵌入）。
pub(crate) fn cancel_all_ingest_jobs() {
    let Ok(registry) = job_registry().lock() else {
        return;
    };
    for job in registry.values() {
        job.cancel.store(true, Ordering::Relaxed);
        job.update(|view| {
            if view.status == "running" || view.status == "cancelling" {
                view.status = "cancelling".to_string();
            }
        });
    }
}

pub async fn get_ingest_job(
    _auth: AuthUser,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<IngestJobView>, AppError> {
    let registry = job_registry()
        .lock()
        .map_err(|_| AppError::internal(anyhow::anyhow!("ingest job registry poisoned")))?;
    let job = registry
        .get(&id)
        .ok_or_else(|| AppError::not_found("导入任务不存在或已过期"))?;
    Ok(Json(job.snapshot()))
}

pub async fn cancel_ingest_job(
    _auth: AuthUser,
    AxumPath(id): AxumPath<String>,
) -> Result<Json<IngestJobView>, AppError> {
    let registry = job_registry()
        .lock()
        .map_err(|_| AppError::internal(anyhow::anyhow!("ingest job registry poisoned")))?;
    let job = registry
        .get(&id)
        .ok_or_else(|| AppError::not_found("导入任务不存在或已过期"))?;
    job.cancel.store(true, Ordering::Relaxed);
    job.update(|view| {
        if view.status == "running" || view.status == "cancelling" {
            view.status = "cancelling".to_string();
        }
    });
    Ok(Json(job.snapshot()))
}

fn app_error_text(error: &AppError) -> String {
    match error {
        AppError::BadRequest(message)
        | AppError::Unauthorized(message)
        | AppError::NotFound(message)
        | AppError::Upstream(message)
        | AppError::Timeout(message) => message.clone(),
        AppError::Internal(error) => format!("{error:#}"),
        AppError::InternalWithBody { body, .. } => body
            .get("error")
            .and_then(|value| value.as_str())
            .unwrap_or("服务内部错误")
            .to_string(),
    }
}

async fn run_ingest_job(
    state: AppState,
    job: Arc<IngestJob>,
    targets: Vec<(PathBuf, String)>,
    collection_id: String,
    is_directory: bool,
    root: PathBuf,
) {
    let total_files = targets.len();
    let mut total = 0usize;
    let mut summaries: Vec<FileSummary> = Vec::new();
    let mut failed_files: Vec<FailedFile> = Vec::new();
    let mut completed: Vec<String> = Vec::new();

    for (index, (target, target_source)) in targets.iter().enumerate() {
        if job.cancel.load(Ordering::Relaxed) {
            finish_job_cancelled(&job);
            return;
        }

        let display_name = target_source.clone();
        job.update(|view| {
            view.current_file = Some(display_name.clone());
            view.current_chunk = 0;
            view.current_chunks = 0;
        });

        let on_chunk = |done: usize, total_chunks: usize| {
            job.update(|view| {
                view.current_chunk = done;
                view.current_chunks = total_chunks;
            });
        };
        let hooks = IngestHooks {
            cancel: Some(&job.cancel),
            on_chunk: Some(&on_chunk),
        };

        match ingest_file(&state, target, target_source, &collection_id, &hooks).await {
            Ok(FileResult::Success(outcome)) => {
                total += outcome.summary.chunks;
                completed.push(outcome.summary.source.clone());
                let summary_source = outcome.summary.source.clone();
                let summary_chunks = outcome.summary.chunks;
                summaries.push(outcome.summary);
                job.update(|view| {
                    view.finished_files = index + 1;
                    view.indexed_chunks += summary_chunks;
                    view.completed.push(summary_source);
                });
            }
            Ok(FileResult::Failed { source, error }) | Err(IngestError::FileError { source, error }) => {
                tracing::warn!(source = %source, "{error}");
                failed_files.push(FailedFile {
                    source: source.clone(),
                    error: error.clone(),
                });
                job.update(|view| {
                    view.finished_files = index + 1;
                    view.failed_files.push(FailedFile { source, error });
                });
            }
            Err(IngestError::EnvError(error)) => {
                let message = app_error_text(&error);
                tracing::warn!(%message, "ingest job failed on environment error");
                job.update(|view| {
                    view.status = "failed".to_string();
                    view.error = Some(message);
                    view.finished_files = index;
                    view.current_file = None;
                });
                return;
            }
            Err(IngestError::Cancelled) => {
                // 当前文件尚未写入（嵌入阶段被取消），旧片段保持不变。
                finish_job_cancelled(&job);
                return;
            }
        }
    }

    if summaries.is_empty() && !failed_files.is_empty() {
        let detail = failed_files
            .iter()
            .map(|file| format!("{}: {}", file.source, file.error))
            .collect::<Vec<_>>()
            .join("; ");
        job.update(|view| {
            view.status = "failed".to_string();
            view.error = Some(format!("all files failed to parse: {detail}"));
            view.current_file = None;
        });
        return;
    }

    let source = if is_directory {
        format!(
            "{}/",
            root.file_name().and_then(|name| name.to_str()).unwrap_or(".")
        )
    } else {
        summaries
            .first()
            .map(|summary| summary.source.clone())
            .unwrap_or_default()
    };
    job.update(|view| {
        view.status = "done".to_string();
        view.current_file = None;
        view.current_chunk = 0;
        view.current_chunks = 0;
        view.finished_files = total_files;
        view.chunks = total;
        view.source = source;
    });
    tracing::info!(
        chunks = total,
        completed = completed.len(),
        failed = failed_files.len(),
        "ingest job finished"
    );
}

fn finish_job_cancelled(job: &IngestJob) {
    job.update(|view| {
        view.status = "cancelled".to_string();
        view.current_file = None;
        view.current_chunk = 0;
        view.current_chunks = 0;
    });
}

/// 解析 .docx（OOXML 压缩包）：读取 `word/document.xml`，按 `<w:t>` 文本节点抽取正文。
fn extract_docx_text(path: &Path) -> Result<String, String> {
    use std::io::Read;

    let file = std::fs::File::open(path).map_err(|error| format!("无法打开文件：{error}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| format!("不是有效的 .docx 文件（{error}）"))?;
    let mut xml = String::new();
    {
        let entry = archive
            .by_name("word/document.xml")
            .map_err(|_| "压缩包内缺少 word/document.xml".to_string())?;
        let mut limited = entry.take(MAX_DOCX_XML_BYTES + 1);
        limited
            .read_to_string(&mut xml)
            .map_err(|error| format!("读取 document.xml 失败：{error}"))?;
    }
    if xml.len() as u64 > MAX_DOCX_XML_BYTES {
        return Err(format!(
            "文档内部 XML 解压后超过 {} MB 上限",
            MAX_DOCX_XML_BYTES / 1_048_576
        ));
    }
    Ok(docx_xml_to_text(&xml))
}

/// WordprocessingML → 纯文本：`<w:t>` 保留文字，`</w:p>` 段落换行，`<w:tab/>` 制表符，`<w:br/>` 换行，
/// 并还原常见 XML 实体（`&amp;` `&lt;` `&gt;` `&quot;` `&apos;` `&#x..;` `&#..;`）。
fn docx_xml_to_text(xml: &str) -> String {
    let mut out = String::new();
    let mut in_text = false;
    let mut text_start = 0usize;
    let mut cursor = 0usize;
    // 表格嵌套深度：表格内段落用空格分隔，避免每格文字被空行拆散。
    let mut table_depth = 0usize;

    while cursor < xml.len() {
        let Some(rel) = xml[cursor..].find('<') else {
            break;
        };
        let tag_start = cursor + rel;
        if in_text {
            out.push_str(&unescape_xml(&xml[text_start..tag_start]));
            in_text = false;
        }
        let Some(rel_end) = xml[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + rel_end;
        let raw_tag = &xml[tag_start + 1..tag_end];
        let trimmed = raw_tag.trim();
        let closing = trimmed.starts_with('/');
        let name = trimmed
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");

        if !closing && name == "w:t" {
            in_text = true;
            text_start = tag_end + 1;
        } else if closing && name == "w:t" {
            // 已在进入标签时写出文本
        } else if name == "w:tab" {
            out.push('\t');
        } else if name == "w:br" || name == "w:cr" {
            out.push('\n');
        } else if !closing && name == "w:tbl" && !trimmed.ends_with('/') {
            table_depth += 1;
        } else if closing && name == "w:tbl" {
            table_depth = table_depth.saturating_sub(1);
            out.push('\n');
        } else if closing && name == "w:tc" {
            // 表格单元格之间用制表符分隔，保持行内列关系。
            out.push('\t');
        } else if closing && name == "w:tr" {
            out.push('\n');
        } else if closing && name == "w:p" {
            if table_depth > 0 {
                out.push(' ');
            } else {
                out.push_str("\n\n");
            }
        }
        cursor = tag_end + 1;
    }

    out
}

fn unescape_xml(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(amp) = rest.find('&') {
        out.push_str(&rest[..amp]);
        let tail = &rest[amp..];
        let Some(end) = tail.find(';').filter(|end| *end <= 12) else {
            out.push('&');
            rest = &tail[1..];
            continue;
        };
        let entity = &tail[1..end];
        let decoded = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => entity[1..].parse::<u32>().ok().and_then(char::from_u32),
            _ => None,
        };
        match decoded {
            Some(ch) => {
                out.push(ch);
                rest = &tail[end + 1..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// 从 OOXML 压缩包中读取一个内部 XML（带解压后字节上限，防解压炸弹）。
fn read_zip_entry<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    name: &str,
    limit: u64,
    label: &str,
) -> Result<String, String> {
    use std::io::Read;

    let entry = archive
        .by_name(name)
        .map_err(|_| format!("压缩包内缺少 {name}"))?;
    let mut xml = String::new();
    entry
        .take(limit + 1)
        .read_to_string(&mut xml)
        .map_err(|error| format!("读取 {name} 失败：{error}"))?;
    if xml.len() as u64 > limit {
        return Err(format!(
            "{label}内部 XML 解压后超过 {} MB 上限",
            limit / 1_048_576
        ));
    }
    Ok(xml)
}

/// 列出压缩包内符合 `{prefix}{数字}.xml` 的条目，按数字升序返回（如 slide1、slide2…slide10）。
fn numbered_xml_entries<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
    prefix: &str,
) -> Vec<String> {
    let mut found: Vec<(u32, String)> = Vec::new();
    for index in 0..archive.len() {
        let Ok(entry) = archive.by_index(index) else {
            continue;
        };
        let name = entry.name().to_string();
        let Some(rest) = name.strip_prefix(prefix) else {
            continue;
        };
        let Some(number) = rest.strip_suffix(".xml") else {
            continue;
        };
        if let Ok(page) = number.parse::<u32>() {
            found.push((page, name));
        }
    }
    found.sort_by_key(|(page, _)| *page);
    found.into_iter().map(|(_, name)| name).collect()
}

/// PresentationML 页面 → 纯文本：`<a:t>` 文字，`<a:br/>` 与段落结束 `</a:p>` 换行，还原 XML 实体。
fn slide_xml_to_text(xml: &str) -> String {
    let mut out = String::new();
    let mut in_text = false;
    let mut text_start = 0usize;
    let mut cursor = 0usize;

    while cursor < xml.len() {
        let Some(rel) = xml[cursor..].find('<') else {
            break;
        };
        let tag_start = cursor + rel;
        if in_text {
            out.push_str(&unescape_xml(&xml[text_start..tag_start]));
            in_text = false;
        }
        let Some(rel_end) = xml[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + rel_end;
        let trimmed = xml[tag_start + 1..tag_end].trim();
        let closing = trimmed.starts_with('/');
        let self_closing = trimmed.ends_with('/');
        let name = trimmed
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");

        if !closing && name == "a:t" && !self_closing {
            in_text = true;
            text_start = tag_end + 1;
        } else if name == "a:br" && !closing {
            out.push('\n');
        } else if closing && name == "a:p" {
            out.push('\n');
        }
        cursor = tag_end + 1;
    }
    out
}

/// 解析 .pptx：按演示文稿可见顺序读取幻灯片抽取正文；每页之间空一行。
/// 可见顺序取自 `ppt/presentation.xml` 的 `<p:sldIdLst>`，经
/// `ppt/_rels/presentation.xml.rels` 的 `r:id → Target` 映射到具体 slide 条目；
/// 缺少 presentation.xml / rels 或解析不到可用列表时，回退到文件名数字序。
fn extract_pptx_text(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|error| format!("无法打开文件：{error}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| format!("不是有效的 .pptx 文件（{error}）"))?;
    let fallback = numbered_xml_entries(&mut archive, "ppt/slides/slide");
    if fallback.is_empty() {
        return Err("压缩包内缺少 ppt/slides/slide*.xml".to_string());
    }
    let slides = pptx_visible_slide_order(&mut archive).unwrap_or(fallback);

    let mut out = String::new();
    for (index, name) in slides.iter().enumerate() {
        let xml = read_zip_entry(&mut archive, name, MAX_DOCX_XML_BYTES, "演示文稿")?;
        let text = slide_xml_to_text(&xml);
        let text = text.trim();
        if !text.is_empty() {
            out.push_str(&format!("第 {} 页\n{}\n\n", index + 1, text));
        }
    }
    Ok(out)
}

/// 规范化 OOXML Relationship Target 到 zip 内条目名（`/` 分隔、无前导 `/`）。
/// `base_dir` 是关系所在包部件的目录（如 presentation.xml 位于 `ppt/`）。
fn normalize_rels_target(base_dir: &str, target: &str) -> String {
    fn push_norm(parts: &mut Vec<String>, seg: &str) {
        match seg {
            "." => {}
            ".." => {
                parts.pop();
            }
            _ => parts.push(seg.to_string()),
        }
    }

    let target = target.trim();
    let mut parts: Vec<String> = Vec::new();
    if let Some(relative) = target.strip_prefix('/') {
        // 包内绝对路径：以 zip 根目录为基准。
        for seg in relative.split('/').filter(|s| !s.is_empty()) {
            push_norm(&mut parts, seg);
        }
    } else {
        for seg in base_dir.split('/').filter(|s| !s.is_empty()) {
            parts.push(seg.to_string());
        }
        for seg in target.split('/').filter(|s| !s.is_empty()) {
            push_norm(&mut parts, seg);
        }
    }
    parts.join("/")
}

/// 从 `.rels` XML 解析 `Id → Target` 映射（未规范化 Target，保留原文）。
fn parse_relationship_targets(xml: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    let mut cursor = 0usize;
    while let Some(rel) = xml[cursor..].find('<') {
        let tag_start = cursor + rel;
        let Some(rel_end) = xml[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + rel_end;
        let trimmed = xml[tag_start + 1..tag_end].trim();
        if !trimmed.starts_with('/') {
            let name = trimmed
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            if name.rsplit(':').next() == Some("Relationship") {
                if let (Some(id), Some(target)) =
                    (xml_attr(trimmed, "Id"), xml_attr(trimmed, "Target"))
                {
                    map.insert(id.to_string(), target.to_string());
                }
            }
        }
        cursor = tag_end + 1;
    }
    map
}

/// 读取标签（无前缀局部名）所在区间：返回（开标签结束位置, 闭标签起始位置）。
fn tag_region(xml: &str, local: &str) -> Option<(usize, usize)> {
    let mut cursor = 0usize;
    while let Some(rel) = xml[cursor..].find('<') {
        let tag_start = cursor + rel;
        let Some(rel_end) = xml[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + rel_end;
        let trimmed = xml[tag_start + 1..tag_end].trim();
        if trimmed.starts_with('/') {
            cursor = tag_end + 1;
            continue;
        }
        let name = trimmed
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        if name.rsplit(':').next() == Some(local) {
            let self_closing = trimmed.ends_with('/');
            let close_start = if self_closing {
                tag_end
            } else {
                let close_tag = format!("</{name}");
                xml[tag_end..].find(&close_tag)? + tag_end
            };
            return Some((tag_end, close_start));
        }
        cursor = tag_end + 1;
    }
    None
}

/// 从 presentation.xml 的 `<p:sldIdLst>` 按文档顺序取出幻灯片关系 ID（`r:id`）。
fn parse_sld_id_list(xml: &str) -> Option<Vec<String>> {
    let (open_end, close_start) = tag_region(xml, "sldIdLst")?;
    let region = &xml[open_end..close_start];
    let mut rids = Vec::new();
    let mut cursor = 0usize;
    while let Some(rel) = region[cursor..].find('<') {
        let tag_start = cursor + rel;
        let Some(rel_end) = region[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + rel_end;
        let trimmed = region[tag_start + 1..tag_end].trim();
        if !trimmed.starts_with('/') {
            let name = trimmed
                .split(|c: char| c.is_whitespace() || c == '/')
                .next()
                .unwrap_or("");
            if name.rsplit(':').next() == Some("sldId") {
                let rid = xml_attr(trimmed, "r:id").or_else(|| xml_attr(trimmed, "id"));
                let Some(rid) = rid else { return None };
                rids.push(rid.to_string());
            }
        }
        cursor = tag_end + 1;
    }
    if rids.is_empty() {
        None
    } else {
        Some(rids)
    }
}

/// 按 presentation.xml 的可见顺序解析幻灯片 zip 条目；解析失败返回 `None`（回退数字序）。
fn pptx_visible_slide_order<R: std::io::Read + std::io::Seek>(
    archive: &mut zip::ZipArchive<R>,
) -> Option<Vec<String>> {
    let presentation_xml =
        read_zip_entry(archive, "ppt/presentation.xml", MAX_DOCX_XML_BYTES, "演示文稿").ok()?;
    let rels_xml = read_zip_entry(
        archive,
        "ppt/_rels/presentation.xml.rels",
        MAX_DOCX_XML_BYTES,
        "演示文稿",
    )
    .ok()?;

    let rels = parse_relationship_targets(&rels_xml);
    if rels.is_empty() {
        return None;
    }
    let rids = parse_sld_id_list(&presentation_xml)?;
    if rids.is_empty() {
        return None;
    }

    let mut order = Vec::with_capacity(rids.len());
    for rid in rids {
        let target = rels.get(&rid)?;
        let entry = normalize_rels_target("ppt", target);
        archive.by_name(&entry).ok()?;
        order.push(entry);
    }
    if order.is_empty() {
        None
    } else {
        Some(order)
    }
}

/// 读取 SpreadsheetML 的 `<c ...>` 标签属性值（如 `t="s"`），要求 key 前是空白，避免误匹配 `r` 之类子串。
fn xml_attr<'a>(tag: &'a str, key: &str) -> Option<&'a str> {
    let needle = format!("{key}=\"");
    let mut offset = 0usize;
    while let Some(pos) = tag[offset..].find(&needle) {
        let abs = offset + pos;
        let boundary_ok = tag[..abs]
            .chars()
            .last()
            .map(char::is_whitespace)
            .unwrap_or(false);
        let value_start = abs + needle.len();
        if boundary_ok {
            if let Some(end) = tag[value_start..].find('"') {
                return Some(&tag[value_start..value_start + end]);
            }
        }
        offset = value_start;
    }
    None
}

/// `xl/sharedStrings.xml` → 共享字符串表：每个 `<si>` 内所有 `<t>` 文本拼接为一项（忽略富文本格式）。
fn xlsx_shared_strings(xml: &str) -> Vec<String> {
    let mut result: Vec<String> = Vec::new();
    let mut current: Option<String> = None;
    let mut in_text = false;
    let mut text_start = 0usize;
    let mut cursor = 0usize;

    while cursor < xml.len() {
        let Some(rel) = xml[cursor..].find('<') else {
            break;
        };
        let tag_start = cursor + rel;
        if in_text {
            if let Some(buffer) = current.as_mut() {
                buffer.push_str(&unescape_xml(&xml[text_start..tag_start]));
            }
            in_text = false;
        }
        let Some(rel_end) = xml[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + rel_end;
        let trimmed = xml[tag_start + 1..tag_end].trim();
        let closing = trimmed.starts_with('/');
        let self_closing = trimmed.ends_with('/');
        let name = trimmed
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");

        if !closing && name == "si" {
            if self_closing {
                result.push(String::new());
            } else {
                current = Some(String::new());
            }
        } else if closing && name == "si" {
            if let Some(buffer) = current.take() {
                result.push(buffer);
            }
        } else if !closing && name == "t" && !self_closing && current.is_some() {
            in_text = true;
            text_start = tag_end + 1;
        }
        cursor = tag_end + 1;
    }
    result
}

/// 工作表 XML → 纯文本：每行一行，单元格之间制表符分隔；`t="s"` 查共享字符串，其余直接取 `<v>` / 内联 `<t>`。
fn xlsx_sheet_text(xml: &str, shared: &[String]) -> String {
    let mut out = String::new();
    let mut cell_type: Option<String> = None;
    let mut cell_value: Option<String> = None;
    let mut row_has_cells = false;
    let mut in_tag: Option<&'static str> = None;
    let mut text_start = 0usize;
    let mut cursor = 0usize;

    while cursor < xml.len() {
        let Some(rel) = xml[cursor..].find('<') else {
            break;
        };
        let tag_start = cursor + rel;
        if let Some(kind) = in_tag {
            let chunk = &xml[text_start..tag_start];
            let buffer = cell_value.get_or_insert_with(String::new);
            if kind == "v" {
                buffer.push_str(chunk);
            } else {
                buffer.push_str(&unescape_xml(chunk));
            }
        }
        let Some(rel_end) = xml[tag_start..].find('>') else {
            break;
        };
        let tag_end = tag_start + rel_end;
        let raw = xml[tag_start + 1..tag_end].trim();
        let closing = raw.starts_with('/');
        let self_closing = raw.ends_with('/');
        let name = raw
            .trim_start_matches('/')
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");

        match (closing, name) {
            (false, "c") => {
                cell_type = xml_attr(raw, "t").map(str::to_string);
                cell_value = None;
            }
            (true, "c") => {
                let raw_value = cell_value.take().unwrap_or_default();
                let value = match cell_type.take().as_deref() {
                    Some("s") => raw_value
                        .trim()
                        .parse::<usize>()
                        .ok()
                        .and_then(|index| shared.get(index))
                        .cloned()
                        .unwrap_or_default(),
                    _ => raw_value,
                };
                let value = value.trim();
                if !value.is_empty() {
                    if row_has_cells {
                        out.push('\t');
                    }
                    out.push_str(value);
                    row_has_cells = true;
                }
            }
            (true, "row") => {
                if row_has_cells {
                    out.push('\n');
                    row_has_cells = false;
                }
            }
            (false, "v") if !self_closing => {
                in_tag = Some("v");
                text_start = tag_end + 1;
            }
            (true, "v") => in_tag = None,
            (false, "t") if !self_closing => {
                in_tag = Some("t");
                text_start = tag_end + 1;
            }
            (true, "t") => in_tag = None,
            _ => {}
        }
        cursor = tag_end + 1;
    }
    out
}

/// 解析 .xlsx：读取共享字符串表后按工作表序号抽取全部单元格，每行一条、单元格以制表符分隔。
fn extract_xlsx_text(path: &Path) -> Result<String, String> {
    let file = std::fs::File::open(path).map_err(|error| format!("无法打开文件：{error}"))?;
    let mut archive =
        zip::ZipArchive::new(file).map_err(|error| format!("不是有效的 .xlsx 文件（{error}）"))?;
    let shared = if archive.by_name("xl/sharedStrings.xml").is_ok() {
        let xml = read_zip_entry(
            &mut archive,
            "xl/sharedStrings.xml",
            MAX_DOCX_XML_BYTES,
            "表格",
        )?;
        xlsx_shared_strings(&xml)
    } else {
        Vec::new()
    };
    let sheets = numbered_xml_entries(&mut archive, "xl/worksheets/sheet");
    if sheets.is_empty() {
        return Err("压缩包内缺少 xl/worksheets/sheet*.xml".to_string());
    }
    let mut out = String::new();
    for (index, name) in sheets.iter().enumerate() {
        let xml = read_zip_entry(&mut archive, name, MAX_DOCX_XML_BYTES, "表格")?;
        let text = xlsx_sheet_text(&xml, &shared);
        let text = text.trim();
        if !text.is_empty() {
            out.push_str(&format!("工作表 {}\n{}\n\n", index + 1, text));
        }
    }
    Ok(out)
}

fn normalize_pdf_text(text: &str) -> String {
    let mut result = String::with_capacity(text.len());
    let mut pending_blank_lines = 0usize;

    for line in text.lines() {
        let line = line.trim_end();
        if line.trim().is_empty() {
            pending_blank_lines += 1;
            continue;
        }

        if !result.is_empty() {
            result.push('\n');
            if pending_blank_lines > 0 {
                result.push('\n');
            }
        }
        pending_blank_lines = 0;
        result.push_str(line);
    }

    result
}

/// 按「集合 + source」覆盖写入：删旧与写新在同一个事务内完成。
/// 任一步失败整体回滚，避免「删旧成功、写新失败」导致旧数据永久丢失；错误向上传播，
/// 绝不把写入失败伪装成成功告警。
async fn replace_source(
    store: &ChunkStore,
    source: &str,
    collection_id: &str,
    records: &[ChunkRecord],
    embed_model: Option<&str>,
) -> Result<ReplaceOutcome, AppError> {
    let deleted = store
        .replace_in_collection(source, collection_id, records, embed_model)
        .await
        .map_err(AppError::internal)?;
    Ok(ReplaceOutcome {
        replaced: deleted > 0,
    })
}

/// 并发重建保护：同一时刻只允许一个全量重建任务在跑。
static REINDEX_LOCK: OnceLock<tokio::sync::Mutex<()>> = OnceLock::new();

/// 重建临时向量表的失败清理守卫：未提交成功时删除 TEMP 表，避免残留占用连接资源。
struct ReindexStagingGuard {
    store: ChunkStore,
    committed: bool,
}

impl Drop for ReindexStagingGuard {
    fn drop(&mut self) {
        if !self.committed {
            self.store.abort_reindex_staging();
        }
    }
}

/// `POST /api/kb/reindex`：用本次固定的嵌入配置重新向量化全部切片并替换向量表。
/// 换过嵌入模型（同维度）后调用；不同维度会被 `embed_batch` 的维度校验直接拒绝。
pub async fn reindex_vectors(
    _auth: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<serde_json::Value>, AppError> {
    let _write_guard = acquire_ingest_read_guard()?;
    let lock = REINDEX_LOCK.get_or_init(|| tokio::sync::Mutex::new(()));
    let _reindex_guard = match lock.try_lock() {
        Ok(guard) => guard,
        Err(_) => return Err(AppError::bad_request("向量索引重建正在进行中，请稍后再试")),
    };

    // 固定本次重建的嵌入配置与指纹，避免共享 Embedder 热更新导致向量与指纹不一致。
    let embed_cfg = state.configs.snapshot().embed.clone();
    let fingerprint = crate::settings::embed_fingerprint(&embed_cfg);
    let embedder = crate::embedder::Embedder::with_api_key(
        &embed_cfg.base_url,
        &embed_cfg.model,
        &embed_cfg.api_key,
    )
    .map_err(AppError::internal)?;
    state
        .store
        .begin_reindex_staging()
        .map_err(AppError::internal)?;
    let mut staging = ReindexStagingGuard {
        store: (*state.store).clone(),
        committed: false,
    };

    const EMBED_BATCH_SIZE: usize = 8;
    const TEXT_PAGE_SIZE: usize = 256;
    let mut after_rowid = 0_i64;
    loop {
        let page = state
            .store
            .chunk_texts_page(after_rowid, TEXT_PAGE_SIZE)
            .map_err(AppError::internal)?;
        let Some(last) = page.last() else {
            break;
        };
        after_rowid = last.0;
        for batch in page.chunks(EMBED_BATCH_SIZE) {
            let texts: Vec<String> = batch.iter().map(|(_, _, _, text)| text.clone()).collect();
            let embedded = embedder.embed_batch(&texts).await.map_err(|error| {
                AppError::upstream(format!("重建向量索引失败（嵌入服务）：{error:#}"))
            })?;
            if embedded.len() != texts.len() {
                return Err(AppError::internal(anyhow::anyhow!(
                    "embedding service returned {} vectors for {} chunks",
                    embedded.len(),
                    texts.len()
                )));
            }
            // 仅当前批次的向量驻留内存，分批落盘到写连接的 TEMP 表。
            let staged: Vec<(String, String, Vec<f32>)> = batch
                .iter()
                .zip(embedded)
                .map(|((_, chunk_id, collection_id, _), vector)| {
                    (chunk_id.clone(), collection_id.clone(), vector)
                })
                .collect();
            state
                .store
                .append_reindex_staging(&staged)
                .map_err(AppError::internal)?;
        }
    }

    // 全部批次完成后在单事务中切换向量、更新实际重建文档的模型指纹；失败整体回滚。
    let count = state
        .store
        .commit_reindex_staging(&fingerprint)
        .await
        .map_err(AppError::internal)?;
    staging.committed = true;
    crate::settings::mark_embed_fingerprint_with(&state, &fingerprint);
    tracing::info!(chunks = count, "knowledge base vectors re-indexed");

    Ok(Json(serde_json::json!({
        "message": "向量索引已重建",
        "chunks": count,
    })))
}

/// 单个文件的默认 `source`：文件名。
fn default_source(path: &Path) -> String {
    path.file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("unknown")
        .to_string()
}

/// 目录摄入时返回 `(绝对路径, 相对目录的 source)`；相对路径保证不同子目录下的同名文件不会互相覆盖。
fn collect_supported_files(directory: &Path) -> Result<Vec<(PathBuf, String)>, AppError> {
    let mut files = Vec::new();

    for entry in WalkDir::new(directory)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = entry.map_err(|error| {
            AppError::bad_request(format!("failed to walk {}: {error}", directory.display()))
        })?;

        if !entry.file_type().is_file() {
            continue;
        }

        if DocKind::from_path(entry.path()).is_some() {
            let relative = entry
                .path()
                .strip_prefix(directory)
                .unwrap_or_else(|_| entry.path());
            let source = relative.to_string_lossy().replace('\\', "/");
            files.push((entry.into_path(), source));
        }
    }

    Ok(files)
}

fn now_nanos() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::TestDir;

    use crate::embedder::EMBEDDING_DIM;
    use crate::store::SourceSummary;

    /// 建独立临时库；`TestDir` 离开作用域自动删除（`dir` 声明在前，`store` 先析构再删目录）。
    async fn temp_store(tag: &str) -> (TestDir, ChunkStore) {
        let dir = TestDir::new(tag);
        let store = ChunkStore::connect(dir.join("chunks.db").to_str().unwrap())
            .await
            .expect("failed to connect to temp sqlite store");
        (dir, store)
    }

    fn test_auth() -> AuthUser {
        AuthUser {
            id: "test-user".to_string(),
            username: "tester".to_string(),
            nickname: "tester".to_string(),
        }
    }

    /// 纯构造测试用 `AppState`，不发起任何网络请求。
    fn test_state(store: ChunkStore) -> AppState {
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
        AppState::new(
            store,
            crate::embedder::Embedder::with_api_key(
                &config.embed.base_url,
                &config.embed.model,
                &config.embed.api_key,
            )
            .unwrap(),
            crate::tokenizer::Tokenizer::new(),
            crate::reranker::Reranker::with_api_key(
                &config.rerank.base_url,
                &config.rerank.model,
                &config.rerank.api_key,
            )
            .unwrap(),
            crate::generator::Generator::with_api_key(
                &config.chat.base_url,
                &config.chat.model,
                120,
                &config.chat.api_key,
            )
            .unwrap(),
            crate::services::ServiceProbe::new(&config).unwrap(),
            crate::db::Db::open_in_memory().unwrap(),
            crate::config::SharedConfigs::new(config),
        )
    }

    fn record(id: &str, source: &str) -> ChunkRecord {
        record_in(id, source, crate::store::DEFAULT_COLLECTION_ID)
    }

    fn record_in(id: &str, source: &str, collection_id: &str) -> ChunkRecord {
        ChunkRecord {
            id: id.to_string(),
            text: format!("{source} 的正文 {id}"),
            vector: vec![0.0; EMBEDDING_DIM],
            source: source.to_string(),
            chunk_path: String::new(),
            collection_id: collection_id.to_string(),
        }
    }

    /// 测试默认集合的覆盖语义；集合隔离的用例直接调 `replace_source`。
    async fn replace_default(
        store: &ChunkStore,
        source: &str,
        records: &[ChunkRecord],
    ) -> Result<ReplaceOutcome, AppError> {
        replace_source(store, source, crate::store::DEFAULT_COLLECTION_ID, records, None).await
    }

    async fn assert_single_source(store: &ChunkStore, source: &str, count: usize) {
        assert_eq!(
            store.list_sources().await.expect("list_sources failed"),
            vec![SourceSummary {
                source: source.to_string(),
                chunk_count: count,
            }],
        );
    }


    /// 同一 source 摄入两次，片段数保持第二次的值（不翻倍）。
    #[tokio::test]
    async fn replace_source_overwrites_same_source_without_duplicating() {
        let (dir, store) = temp_store("ingest_replace_same").await;

        let first = replace_default(
            &store,
            "sample.md",
            &[record("b1-0", "sample.md"), record("b1-1", "sample.md")],
        )
        .await
        .expect("first replace failed");
        assert!(!first.replaced, "空库首次摄入不应算覆盖");

        let second = replace_default(
            &store,
            "sample.md",
            &[
                record("b2-0", "sample.md"),
                record("b2-1", "sample.md"),
                record("b2-2", "sample.md"),
            ],
        )
        .await
        .expect("second replace failed");
        assert!(second.replaced, "二次摄入同一 source 应为覆盖");

        assert_eq!(store.count_all().await.unwrap(), 3, "总行数不应累加");
        assert_single_source(&store, "sample.md", 3).await;

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn replace_source_on_empty_store_is_not_a_replacement() {
        let (dir, store) = temp_store("ingest_replace_empty").await;

        let outcome = replace_default(&store, "fresh.md", &[record("f-0", "fresh.md")])
            .await
            .expect("replace failed");

        assert!(!outcome.replaced, "空库没有旧片段可删");
        assert_eq!(store.count_all().await.unwrap(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn replace_source_after_delete_is_not_a_replacement() {
        let (dir, store) = temp_store("ingest_replace_after_delete").await;

        replace_default(&store, "sample.md", &[record("a-0", "sample.md")])
            .await
            .expect("replace failed");

        let deleted = store
            .delete_by_source("sample.md")
            .await
            .expect("delete_by_source failed");
        assert_eq!(deleted, 1, "先把旧片段删干净");

        let outcome = replace_default(&store, "sample.md", &[record("b-0", "sample.md")])
            .await
            .expect("replace failed");

        assert!(!outcome.replaced, "删干净之后再摄入，没有旧片段可删 → 不是覆盖");
        assert_eq!(store.count_all().await.unwrap(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 目录摄入 = 逐文件独立覆盖，互不影响。
    #[tokio::test]
    async fn directory_batch_overwrites_each_file_independently() {
        let (dir, store) = temp_store("ingest_replace_dir_batch").await;

        let first = [
            replace_default(
                &store,
                "a.md",
                &[record("a1-0", "a.md"), record("a1-1", "a.md")],
            )
            .await
            .expect("replace failed"),
            replace_default(&store, "b.md", &[record("b1-0", "b.md")])
                .await
                .expect("replace failed"),
        ];
        assert!(
            first.iter().all(|outcome| !outcome.replaced),
            "首批两个文件都是新摄入"
        );

        let second = [
            replace_default(
                &store,
                "a.md",
                &[record("a2-0", "a.md"), record("a2-1", "a.md")],
            )
            .await
            .expect("replace failed"),
            replace_default(
                &store,
                "b.md",
                &[
                    record("b2-0", "b.md"),
                    record("b2-1", "b.md"),
                    record("b2-2", "b.md"),
                ],
            )
            .await
            .expect("replace failed"),
        ];
        assert!(
            second.iter().all(|outcome| outcome.replaced),
            "两个文件都已存在 → 都被覆盖"
        );

        assert_eq!(
            store.list_sources().await.expect("list_sources failed"),
            vec![
                SourceSummary {
                    source: "a.md".to_string(),
                    chunk_count: 2,
                },
                SourceSummary {
                    source: "b.md".to_string(),
                    chunk_count: 3,
                },
            ],
            "两个 source 各自独立，互不累加"
        );
        assert_eq!(
            store.count_all().await.unwrap(),
            5,
            "两批之后总数应为 2+3=5，而不是 3+4=7"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// source 含单引号时删除谓词的转义必须生效，否则静默留下重复片段。
    #[tokio::test]
    async fn replace_source_handles_quoted_source() {
        let (dir, store) = temp_store("ingest_replace_quoted").await;

        replace_default(&store, "it's.md", &[record("q1-0", "it's.md")])
            .await
            .expect("replace failed");
        let outcome = replace_default(&store, "it's.md", &[record("q2-0", "it's.md")])
            .await
            .expect("replace failed");

        assert!(outcome.replaced);
        assert_single_source(&store, "it's.md", 1).await;

        let _ = std::fs::remove_dir_all(&dir);
    }


    /// 写入事务失败必须直接向上返回错误，不能转成 warning 后宣称成功，且旧片段不能丢。
    #[tokio::test]
    async fn replace_source_propagates_transaction_failure_and_keeps_old_chunks() {
        let (dir, store) = temp_store("ingest_replace_failure").await;
        replace_default(&store, "sample.md", &[record("old-1", "sample.md")])
            .await
            .expect("initial replace failed");

        // 两条新切片共用同一 id：事务内第二条 INSERT 违反主键，旧片段随事务回滚保留。
        let dup = [record("new-1", "sample.md"), record("new-1", "sample.md")];
        let error = replace_default(&store, "sample.md", &dup)
            .await
            .expect_err("写入失败必须返回 Err，而不是 warning + Ok");
        assert!(matches!(error, AppError::Internal(_)), "应传播内部写入错误：{error:?}");

        assert_single_source(&store, "sample.md", 1).await;
        assert_eq!(
            store.load_all(None).await.unwrap()[0].id,
            "old-1",
            "失败后旧切片必须保留"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `files` / `completed` 无值时必须省略（不是 `null`），前端可选字段才成立。
    #[test]
    fn ingest_response_serializes_replaced_and_omits_absent_fields() {
        let response = IngestResponse {
            chunks: 3,
            source: "sample.md".to_string(),
            collection_id: "default".to_string(),
            files: None,
            replaced: true,
            failed_files: vec![],
            completed: vec![],
        };

        let json = serde_json::to_value(&response).expect("serialize failed");

        assert_eq!(json["chunks"], 3);
        assert_eq!(json["source"], "sample.md");
        assert_eq!(json["replaced"], true);
        assert!(json.get("warning").is_none(), "warning 应被省略：{json}");
        assert!(json.get("files").is_none(), "files 应被省略：{json}");
        assert!(
            json.get("failed_files").is_none(),
            "failed_files 为空时应被省略：{json}"
        );
        assert!(
            json.get("completed").is_none(),
            "completed 为空时应被省略：{json}"
        );
    }

    #[test]
    fn ingest_response_serializes_failed_files_when_present() {
        let response = IngestResponse {
            chunks: 1,
            source: "good.md".to_string(),
            collection_id: "default".to_string(),
            files: None,
            replaced: false,
            failed_files: vec![FailedFile {
                source: "broken.pdf".to_string(),
                error: "PDF 解析失败：invalid PDF".to_string(),
            }],
            completed: vec!["good.md".to_string()],
        };

        let json = serde_json::to_value(&response).expect("serialize failed");

        assert_eq!(json["failed_files"][0]["source"], "broken.pdf");
        assert!(json["failed_files"][0]["error"]
            .as_str()
            .unwrap()
            .contains("PDF 解析失败"));
        assert_eq!(json["completed"][0], "good.md");
    }

    #[test]
    fn file_size_limits_are_enforced_per_kind() {
        assert!(ensure_file_size(DocKind::Markdown, MAX_TEXT_BYTES).is_ok());
        let text_error = ensure_file_size(DocKind::PlainText, MAX_TEXT_BYTES + 1).unwrap_err();
        assert!(text_error.contains("文件过大"), "错误文案应可读：{text_error}");
        assert!(text_error.contains("20 MB"));
        assert!(ensure_file_size(DocKind::Docx, MAX_DOCX_BYTES).is_ok());
        assert!(ensure_file_size(DocKind::Docx, MAX_DOCX_BYTES + 1).is_err());
        assert!(ensure_file_size(DocKind::Pdf, MAX_PDF_BYTES).is_ok());
        let pdf_error = ensure_file_size(DocKind::Pdf, MAX_PDF_BYTES + 1).unwrap_err();
        assert!(pdf_error.contains("100 MB"), "PDF 上限应为 100 MB：{pdf_error}");
        assert!(ensure_file_size(DocKind::Image, MAX_IMAGE_BYTES).is_ok());
        let image_error = ensure_file_size(DocKind::Image, MAX_IMAGE_BYTES + 1).unwrap_err();
        assert!(image_error.contains("图片") && image_error.contains("10 MB"), "图片上限错误：{image_error}");
    }

    #[test]
    fn image_data_url_encodes_supported_formats() {
        let dir = std::env::temp_dir().join(format!("ls-img-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let png = dir.join("sample.png");
        std::fs::write(&png, [0x89u8, 0x50, 0x4e, 0x47]).unwrap();
        let url = image_data_url(&png).expect("png data url");
        assert!(url.starts_with("data:image/png;base64,"));
        let jpg = dir.join("sample.jpg");
        std::fs::write(&jpg, [0xffu8, 0xd8]).unwrap();
        assert!(image_data_url(&jpg).unwrap().starts_with("data:image/jpeg;base64,"));
        let unknown = dir.join("sample.bmp");
        std::fs::write(&unknown, [0u8]).unwrap();
        assert!(image_data_url(&unknown).unwrap_err().contains("仅支持"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn docx_xml_to_text_extracts_runs_paragraphs_and_entities() {
        let xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body>
<w:p><w:pPr><w:pStyle w:val="Heading1"/></w:pPr><w:r><w:t>第一章 极限</w:t></w:r></w:p>
<w:p><w:r><w:t xml:space="preserve">设 </w:t></w:r><w:r><w:t>f(x) = x &lt; 1 &amp;&amp; x &gt; 0</w:t></w:r><w:r><w:tab/><w:t>注：&#x2202;f</w:t></w:r></w:p>
<w:p><w:r><w:t></w:t></w:r></w:p>
</w:body></w:document>"#;
        let text = docx_xml_to_text(xml);
        assert!(text.contains("第一章 极限"));
        assert!(text.contains("f(x) = x < 1 && x > 0"), "实体应还原：{text}");
        assert!(text.contains('\t'), "w:tab 应变成制表符");
        assert!(text.contains("注：∂f"), "数字实体应还原：{text}");
        assert!(!text.contains("<w:"), "不应残留标签：{text}");
        assert!(text.contains("\n\n"), "段落之间应留空行");

        let cleaned = normalize_pdf_text(&text);
        assert!(!cleaned.contains("\n\n\n"), "多余空行应被折叠");
    }

    #[test]
    fn extract_docx_text_reads_minimal_docx_archive() {
        use std::io::Write;

        let dir = TestDir::new("docx_extract");
        let path = dir.join("sample.docx");

        {
            let file = std::fs::File::create(&path).unwrap();
            let mut writer = zip::ZipWriter::new(file);
            let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
            writer.start_file("[Content_Types].xml", options).unwrap();
            writer.write_all(b"<Types/>").unwrap();
            writer.start_file("word/document.xml", options).unwrap();
            writer
                .write_all("<w:document><w:body><w:p><w:r><w:t>泰勒展开：f(x) = f(0) + f'(0)x + o(x)</w:t></w:r></w:p></w:body></w:document>".as_bytes())
                .unwrap();
            writer.finish().unwrap();
        }

        let text = extract_docx_text(&path).expect("extract docx");
        assert!(text.contains("泰勒展开：f(x) = f(0) + f'(0)x + o(x)"));

        // 不是 zip 的文件应报错而不是 panic。
        let fake = dir.join("fake.docx");
        std::fs::write(&fake, b"not a zip").unwrap();
        assert!(extract_docx_text(&fake).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn normalize_pdf_text_keeps_paragraph_breaks() {
        // 连续空行折叠为一个段落边界，不能压平成单个换行
        assert_eq!(normalize_pdf_text("a\n\n\n\nb"), "a\n\nb");
        assert_eq!(normalize_pdf_text("a\n\nb\n\n\nc"), "a\n\nb\n\nc");
        // 首尾空行丢弃
        assert_eq!(normalize_pdf_text("\n\n\nhello\n\n"), "hello");
        assert_eq!(normalize_pdf_text("no newlines"), "no newlines");
        // 行内软换行保留（段落内部换行）
        assert_eq!(normalize_pdf_text("a\nb"), "a\nb");
        // 只有空白的行视作空行
        assert_eq!(normalize_pdf_text("a\n   \nb"), "a\n\nb");
        // 行尾空白清理
        assert_eq!(normalize_pdf_text("a   \n\nb\t"), "a\n\nb");
    }

    #[test]
    fn corrupted_pdf_is_rejected_by_pdf_extract() {
        let dir = TestDir::new("corrupted_pdf");

        let fake_pdf = dir.join("fake.pdf");
        std::fs::write(&fake_pdf, b"This is not a real PDF").expect("write");

        let result = pdf_extract::extract_text(&fake_pdf);
        assert!(
            result.is_err(),
            "损坏的 PDF 应被 pdf_extract 拒绝"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 目录含 1 好 + 1 非 UTF-8 → 200，completed 含好文件，failed_files 含坏文件。
    /// 好文件需要真实嵌入服务（9932）；服务未启动时跳过，保持测试可离线跑。
    #[tokio::test]
    async fn directory_with_mixed_good_and_bad_files_returns_partial_success() {
        if std::net::TcpStream::connect_timeout(
            &"127.0.0.1:9932".parse().expect("addr"),
            std::time::Duration::from_millis(300),
        )
        .is_err()
        {
            eprintln!("skip: embedding service 127.0.0.1:9932 is not running");
            return;
        }
        let (dir, store) = temp_store("ingest_mixed_files").await;
        let state = test_state(store);

        let test_dir = dir.join("mixed");
        std::fs::create_dir_all(&test_dir).unwrap();

        let good_file = test_dir.join("good.md");
        std::fs::write(&good_file, "# Good\n\nThis is good content.").unwrap();

        let bad_file = test_dir.join("bad.txt");
        std::fs::write(&bad_file, &[0xFF, 0xFE, 0x00, 0x01]).unwrap();

        let request = IngestRequest {
            file_path: test_dir.to_string_lossy().to_string(),
            collection_id: None,
        };

        let response = ingest(test_auth(), axum::extract::State(state.clone()), Json(request))
            .await
            .unwrap();

        assert_eq!(response.0.chunks, 1);
        assert_eq!(response.0.completed, vec!["good.md"]);
        assert_eq!(response.0.failed_files.len(), 1);
        assert_eq!(response.0.failed_files[0].source, "bad.txt");
        assert!(response.0.failed_files[0].error.contains("UTF-8"));

        let sources = state.store.list_sources().await.unwrap();
        assert_eq!(sources.len(), 1);
        assert_eq!(sources[0].source, "good.md");
        assert_eq!(sources[0].chunk_count, 1);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 目录全坏 → 400，failed_files 含所有文件，库无新增。
    #[tokio::test]
    async fn directory_with_all_bad_files_returns_400() {
        let (dir, store) = temp_store("ingest_all_bad").await;
        let state = test_state(store);

        let test_dir = dir.join("all_bad");
        std::fs::create_dir_all(&test_dir).unwrap();

        let bad1 = test_dir.join("bad1.txt");
        std::fs::write(&bad1, &[0xFF, 0xFE, 0x80, 0x81]).unwrap();

        let bad2 = test_dir.join("bad2.txt");
        std::fs::write(&bad2, &[0xC0, 0xC1, 0xF5, 0xF6]).unwrap();

        let request = IngestRequest {
            file_path: test_dir.to_string_lossy().to_string(),
            collection_id: None,
        };

        let result = ingest(test_auth(), axum::extract::State(state.clone()), Json(request)).await;

        if result.is_ok() {
            let response = result.unwrap();
            panic!(
                "Expected error, got Ok: chunks={}, completed={:?}, failed_files={:?}",
                response.0.chunks, response.0.completed, response.0.failed_files
            );
        }

        let error = result.unwrap_err();
        match error {
            AppError::BadRequest(msg) => {
                assert!(msg.contains("all files failed to parse"));
            }
            _ => panic!("Expected BadRequest, got {:?}", error),
        }

        let sources = state.store.list_sources().await.unwrap();
        assert_eq!(sources.len(), 0);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 单文件摄入失败（FileError）→ 400，不进 failed_files（与现有行为一致）。
    #[tokio::test]
    async fn single_file_with_bad_extension_returns_400() {
        let (dir, store) = temp_store("ingest_bad_extension").await;
        let state = test_state(store);

        let bad_file = dir.join("bad.xyz");
        std::fs::write(&bad_file, "content").unwrap();

        let request = IngestRequest {
            file_path: bad_file.to_string_lossy().to_string(),
            collection_id: None,
        };

        let result = ingest(test_auth(), axum::extract::State(state.clone()), Json(request)).await;

        assert!(result.is_err());
        let error = result.unwrap_err();
        match error {
            AppError::BadRequest(msg) => {
                assert!(msg.contains("unsupported file extension"));
            }
            _ => panic!("Expected BadRequest, got {:?}", error),
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 指定 `collection_id` 摄入：写入的 chunk 必须带该值，集合列表随之出现新集合。
    #[tokio::test]
    async fn ingest_with_collection_id_stores_correctly() {
        let (dir, store) = temp_store("ingest_collection_store").await;

        let outcome = replace_source(
            &store,
            "sample.md",
            "test-a",
            &[
                record_in("c-0", "sample.md", "test-a"),
                record_in("c-1", "sample.md", "test-a"),
            ],
            None,
        )
        .await
        .expect("replace failed");
        assert!(!outcome.replaced, "空集合首次摄入不算覆盖");

        let rows = store
            .load_all(Some("test-a"))
            .await
            .expect("load_all failed");
        assert_eq!(rows.len(), 2);
        assert!(
            rows.iter().all(|row| row.collection_id == "test-a"),
            "写入的 chunk 必须带指定集合 ID"
        );

        assert_eq!(
            store.list_collections().await.expect("list_collections failed"),
            vec![crate::store::CollectionSummary {
                id: "test-a".to_string(),
                chunk_count: 2,
                source_count: 1,
            }],
            "集合由 ingest 隐式创建"
        );
        assert!(
            store.load_all(Some("default")).await.unwrap().is_empty(),
            "默认集合不应被隐式写入"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 同一 source 分别摄入两个集合：互不覆盖；同集合内二次摄入仍是覆盖。
    #[tokio::test]
    async fn same_source_different_collection_not_overwritten() {
        let (dir, store) = temp_store("ingest_collection_isolated").await;

        replace_source(
            &store,
            "sample.md",
            "coll-a",
            &[record_in("a-0", "sample.md", "coll-a")],
            None,
        )
        .await
        .expect("replace failed");
        replace_source(
            &store,
            "sample.md",
            "coll-b",
            &[record_in("b-0", "sample.md", "coll-b")],
            None,
        )
        .await
        .expect("replace failed");

        assert_eq!(store.count_all().await.unwrap(), 2, "两个集合各 1 条，不应互相删除");
        assert_eq!(store.load_all(Some("coll-a")).await.unwrap().len(), 1);
        assert_eq!(store.load_all(Some("coll-b")).await.unwrap().len(), 1);

        // 同集合内二次摄入：只覆盖 coll-a，coll-b 不受影响。
        let again = replace_source(
            &store,
            "sample.md",
            "coll-a",
            &[
                record_in("a-1", "sample.md", "coll-a"),
                record_in("a-2", "sample.md", "coll-a"),
            ],
            None,
        )
        .await
        .expect("replace failed");
        assert!(again.replaced, "同集合内已有旧片段 → 应判定为覆盖");

        assert_eq!(store.load_all(Some("coll-a")).await.unwrap().len(), 2);
        assert_eq!(
            store.load_all(Some("coll-b")).await.unwrap().len(),
            1,
            "coll-b 中的同名文件不得被删除"
        );
        assert_eq!(store.count_all().await.unwrap(), 3);

        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 请求缺省 / 空串 → 默认集合；显式值去空白后原样保留。
    #[test]
    fn collection_id_defaults_to_default_when_absent_or_blank() {
        assert_eq!(crate::store::normalize_collection_id(None), None);
        assert_eq!(crate::store::normalize_collection_id(Some("   ")), None);
        assert_eq!(
            crate::store::normalize_collection_id(Some(" test-a ")),
            Some("test-a".to_string())
        );

        let resolved = crate::store::normalize_collection_id(None)
            .unwrap_or_else(|| crate::store::DEFAULT_COLLECTION_ID.to_string());
        assert_eq!(resolved, "default");
    }

    /// 极简 OpenAI 兼容嵌入桩：按请求里的 model 返回不同常向量，供离线测试重建索引。
    async fn spawn_embedding_stub() -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 16384];
                    let mut data = Vec::new();
                    let (body_start, content_len) = loop {
                        let Ok(n) = stream.read(&mut buf).await else { return; };
                        if n == 0 {
                            return;
                        }
                        data.extend_from_slice(&buf[..n]);
                        if let Some(pos) = data.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head = String::from_utf8_lossy(&data[..pos]).to_ascii_lowercase();
                            let len = head
                                .lines()
                                .find_map(|line| {
                                    line.strip_prefix("content-length:")
                                        .and_then(|v| v.trim().parse::<usize>().ok())
                                })
                                .unwrap_or(0);
                            if data.len() >= pos + 4 + len {
                                break (pos + 4, len);
                            }
                        }
                    };
                    let body =
                        String::from_utf8_lossy(&data[body_start..body_start + content_len]);
                    let Ok(request) = serde_json::from_str::<serde_json::Value>(&body) else {
                        return;
                    };
                    let count = request
                        .get("input")
                        .and_then(|input| {
                            input
                                .as_array()
                                .map(Vec::len)
                                .or_else(|| input.as_str().map(|_| 1))
                        })
                        .unwrap_or(0);
                    let model = request
                        .get("model")
                        .and_then(|value| value.as_str())
                        .unwrap_or("");
                    let mut embedding = vec![0.0_f32; EMBEDDING_DIM];
                    embedding[0] = if model == "model-a" { 1.0 } else { 9.0 };
                    let items: Vec<serde_json::Value> = (0..count)
                        .map(|index| serde_json::json!({ "index": index, "embedding": embedding }))
                        .collect();
                    let response = serde_json::json!({ "data": items }).to_string();
                    let header = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        response.len()
                    );
                    let _ = stream.write_all(header.as_bytes()).await;
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        (format!("http://{addr}/v1"), handle)
    }

    /// 重建使用本次固定的嵌入配置与指纹，而非共享 Embedder 的热更新配置。
    #[tokio::test]
    async fn reindex_vectors_pins_embed_config_and_fingerprint() {
        let (base_url, stub) = spawn_embedding_stub().await;
        let (dir, store) = temp_store("ingest_reindex_pinned").await;
        store
            .append(&[record("p-1", "a.md"), record("p-2", "b.md")])
            .await
            .expect("append");
        let state = test_state(store);
        let mut cfg = state.configs.snapshot();
        cfg.embed.base_url = base_url.clone();
        cfg.embed.model = "model-a".to_string();
        state.configs.replace(cfg);
        let fp_a = crate::settings::embed_fingerprint(&state.configs.snapshot().embed);

        let response = reindex_vectors(test_auth(), axum::extract::State(state.clone()))
            .await
            .expect("reindex model-a");
        assert_eq!(response.0["chunks"], 2);

        let global_fp: String = state
            .db
            .with(|conn| {
                conn.query_row(
                    "SELECT value FROM app_settings WHERE key = ?1",
                    [crate::settings::SETTINGS_KEY_KB_FINGERPRINT],
                    |row| row.get(0),
                )
            })
            .expect("global fingerprint");
        assert_eq!(global_fp, fp_a);

        let summary = state
            .store
            .embed_fingerprint_summary(&fp_a)
            .expect("summary");
        assert_eq!(summary.total_documents, 2);
        assert_eq!(summary.mismatched_documents, 0, "两份文档都应标记为 model-a");
        let (hits, distances) = state
            .store
            .vector_search_with_distance(&unit_vector(0, 1.0), 5, None)
            .await
            .expect("search");
        assert_eq!(hits.len(), 2);
        assert!(distances.iter().all(|d| *d <= 1e-6), "向量应来自 model-a");

        // 切换配置后不重建 → 文档指纹仍是 A，判定为过期；重建后统一切到 B。
        let mut cfg_b = state.configs.snapshot();
        cfg_b.embed.model = "model-b".to_string();
        state.configs.replace(cfg_b);
        let fp_b = crate::settings::embed_fingerprint(&state.configs.snapshot().embed);
        assert_eq!(
            state
                .store
                .embed_fingerprint_summary(&fp_b)
                .unwrap()
                .mismatched_documents,
            2
        );
        let response = reindex_vectors(test_auth(), axum::extract::State(state.clone()))
            .await
            .expect("reindex model-b");
        assert_eq!(response.0["chunks"], 2);
        assert_eq!(
            state
                .store
                .embed_fingerprint_summary(&fp_b)
                .unwrap()
                .mismatched_documents,
            0
        );
        let (hits, distances) = state
            .store
            .vector_search_with_distance(&unit_vector(0, 9.0), 5, None)
            .await
            .expect("search model-b");
        assert_eq!(hits.len(), 2);
        assert!(distances.iter().all(|d| *d <= 1e-6), "向量应来自 model-b");

        stub.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// 摄入期间即使全局嵌入设置在批次间被切换，整份文档仍使用摄入开始时固定的模型：
    /// 全部向量来自同一模型，documents.embed_model 记录该模型指纹；事后切到别的模型时
    /// 指纹汇总能检测到 stale。
    #[tokio::test]
    async fn ingest_pins_embed_config_across_batches_and_records_fingerprint() {
        let (base_url, stub) = spawn_embedding_stub().await;
        let (dir, store) = temp_store("ingest_pinned_batches").await;
        let state = test_state(store);
        let mut cfg = state.configs.snapshot();
        cfg.embed.base_url = base_url.clone();
        cfg.embed.model = "model-a".to_string();
        state.configs.replace(cfg);
        let fp_a = crate::settings::embed_fingerprint(&state.configs.snapshot().embed);

        // 12 个小节 → 12 个切片，分两批（8 + 4），覆盖批次间切换场景。
        let mut content = String::new();
        for index in 0..12 {
            content.push_str(&format!(
                "# 小节 {index}\n\n这是第 {index} 节的正文内容，用于产生独立切片。\n\n"
            ));
        }
        let file = dir.join("pinned.md");
        std::fs::write(&file, &content).unwrap();

        // 第一批嵌入完成后把全局嵌入设置切成 model-b；文档专用 embedder 仍固定为 model-a。
        let switched = Arc::new(AtomicBool::new(false));
        let hook_state = state.clone();
        let on_chunk = {
            let switched = switched.clone();
            move |done: usize, _total: usize| {
                if done >= 8 && !switched.swap(true, Ordering::Relaxed) {
                    let mut next = hook_state.configs.snapshot();
                    next.embed.model = "model-b".to_string();
                    hook_state.configs.replace(next);
                }
            }
        };
        let hooks = IngestHooks {
            cancel: None,
            on_chunk: Some(&on_chunk),
        };

        let result = ingest_file(
            &state,
            &file,
            "pinned.md",
            crate::store::DEFAULT_COLLECTION_ID,
            &hooks,
        )
        .await
        .expect("ingest 不应返回环境错误");
        let outcome = match result {
            FileResult::Success(outcome) => outcome,
            FileResult::Failed { source, error } => {
                panic!("摄入失败 {source}: {error}")
            }
        };
        assert_eq!(outcome.summary.chunks, 12);

        // 全部向量都来自 model-a（index 0 = 1.0），没有混入 model-b 的 9.0 向量。
        let (hits_a, distances_a) = state
            .store
            .vector_search_with_distance(&unit_vector(0, 1.0), 20, None)
            .await
            .expect("search model-a");
        assert_eq!(hits_a.len(), 12);
        assert!(
            distances_a.iter().all(|d| *d <= 1e-6),
            "所有向量应来自 model-a"
        );

        let model = state
            .store
            .document_embed_model("pinned.md", crate::store::DEFAULT_COLLECTION_ID)
            .expect("read embed_model");
        assert_eq!(model.as_deref(), Some(fp_a.as_str()));

        // 全局已切到 model-b：按当前指纹汇总应判定该文档 stale；按 model-a 指纹则一致。
        let mut cfg_b = state.configs.snapshot();
        cfg_b.embed.model = "model-b".to_string();
        state.configs.replace(cfg_b);
        let fp_b = crate::settings::embed_fingerprint(&state.configs.snapshot().embed);
        let summary_b = state
            .store
            .embed_fingerprint_summary(&fp_b)
            .expect("summary b");
        assert_eq!(summary_b.mismatched_documents, 1, "文档指纹仍是 model-a，应判定 stale");
        let summary_a = state
            .store
            .embed_fingerprint_summary(&fp_a)
            .expect("summary a");
        assert_eq!(summary_a.mismatched_documents, 0);

        stub.abort();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn unit_vector(index: usize, value: f32) -> Vec<f32> {
        let mut vector = vec![0.0_f32; EMBEDDING_DIM];
        vector[index] = value;
        vector
    }

    #[tokio::test]
    async fn write_coordination_blocks_restore_while_writer_holds_lock() {
        let guard = write_coordination().clone().try_read_owned().unwrap();
        assert!(
            write_coordination().try_write().is_err(),
            "有摄入读锁时恢复写锁不可进入"
        );
        drop(guard);
        let writer = write_coordination().clone().write_owned().await;
        assert!(
            write_coordination().clone().try_read_owned().is_err(),
            "恢复写锁持有期间新摄入应被拒绝"
        );
        drop(writer);
    }

    #[test]
    fn cancel_all_ingest_jobs_marks_running_jobs_cancelling() {
        let job = Arc::new(IngestJob::new("coord-test", "default", 1));
        {
            job_registry()
                .lock()
                .unwrap()
                .insert("coord-test".to_string(), job.clone());
        }
        cancel_all_ingest_jobs();
        assert!(job.cancel.load(Ordering::Relaxed));
        assert_eq!(job.snapshot().status, "cancelling");
        job_registry().lock().unwrap().remove("coord-test");
    }
}

#[cfg(test)]
mod office_tests {
    use super::*;
    use crate::test_util::TestDir;
    use std::io::Write;

    fn write_zip(path: &Path, files: &[(&str, &str)]) {
        let file = std::fs::File::create(path).unwrap();
        let mut writer = zip::ZipWriter::new(file);
        let options: zip::write::SimpleFileOptions = zip::write::SimpleFileOptions::default();
        for (name, content) in files {
            writer.start_file(*name, options).unwrap();
            writer.write_all(content.as_bytes()).unwrap();
        }
        writer.finish().unwrap();
    }

    #[test]
    fn extract_pptx_reads_slides_in_numeric_order_with_entities() {
        let dir = TestDir::new("pptx_extract");
        let path = dir.join("deck.pptx");
        write_zip(
            &path,
            &[
                ("ppt/slides/slide10.xml", r#"<p:sld><a:p><a:r><a:t>第十页</a:t></a:r></a:p></p:sld>"#),
                ("ppt/slides/slide2.xml", r#"<p:sld><a:p><a:r><a:t>极限 &amp; 连续</a:t></a:r></a:p><a:p><a:r><a:t>第二段</a:t></a:r></a:p></p:sld>"#),
                ("ppt/slides/slide1.xml", r#"<p:sld><a:p><a:r><a:t>封面</a:t></a:r></a:p></p:sld>"#),
            ],
        );
        let text = extract_pptx_text(&path).expect("pptx");
        let p1 = text.find("封面").unwrap();
        let p2 = text.find("极限 & 连续").unwrap();
        let p10 = text.find("第十页").unwrap();
        assert!(p1 < p2 && p2 < p10, "应按页码数字顺序：{text}");
        assert!(text.contains("第 2 页"), "{text}");
        assert!(text.find("第二段").unwrap() < p10);

        let fake = dir.join("fake.pptx");
        std::fs::write(&fake, b"not a zip").unwrap();
        assert!(extract_pptx_text(&fake).is_err());
    }

    #[test]
    fn rels_targets_are_normalized_to_zip_entries() {
        assert_eq!(
            normalize_rels_target("ppt", "slides/slide3.xml"),
            "ppt/slides/slide3.xml"
        );
        assert_eq!(
            normalize_rels_target("ppt", "/ppt/slides/slide3.xml"),
            "ppt/slides/slide3.xml"
        );
        assert_eq!(
            normalize_rels_target("ppt", "../slides/slide2.xml"),
            "slides/slide2.xml"
        );
    }

    #[test]
    fn extract_pptx_follows_presentation_order_with_rels_mapping() {
        let dir = TestDir::new("pptx_reorder");
        let path = dir.join("deck.pptx");
        // 可见顺序：slide3 → slide1 → slide2；Target 分别用绝对路径、上级相对路径、相对路径三种写法。
        write_zip(
            &path,
            &[
                ("ppt/presentation.xml", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <p:sldIdLst>
    <p:sldId id="256" r:id="rId3"/>
    <p:sldId id="257" r:id="rId1"/>
    <p:sldId id="258" r:id="rId2"/>
  </p:sldIdLst>
</p:presentation>"#),
                ("ppt/_rels/presentation.xml.rels", r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/>
  <Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="../slides/slide2.xml"/>
  <Relationship Id="rId3" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="/ppt/slides/slide3.xml"/>
</Relationships>"#),
                ("ppt/slides/slide1.xml", r#"<p:sld><a:p><a:r><a:t>封面一</a:t></a:r></a:p></p:sld>"#),
                ("slides/slide2.xml", r#"<p:sld><a:p><a:r><a:t>第二页</a:t></a:r></a:p></p:sld>"#),
                ("ppt/slides/slide3.xml", r#"<p:sld><a:p><a:r><a:t>第三页</a:t></a:r></a:p></p:sld>"#),
            ],
        );
        let text = extract_pptx_text(&path).expect("pptx");
        let ordered = ["第三页", "封面一", "第二页"];
        let mut last = 0usize;
        for expected in ordered {
            let pos = text.find(expected).unwrap_or_else(|| panic!("缺少 {expected}：{text}"));
            assert!(pos >= last, "可见顺序错误：{text}");
            last = pos;
        }
        // 页码标签与可见顺序一一对应，而不是文件名数字顺序。
        assert!(text.contains("第 1 页\n第三页"), "{text}");
        assert!(text.contains("第 2 页\n封面一"), "{text}");
        assert!(text.contains("第 3 页\n第二页"), "{text}");
    }

    #[test]
    fn extract_xlsx_reads_shared_strings_numbers_and_inline_text() {
        let dir = TestDir::new("xlsx_extract");
        let path = dir.join("book.xlsx");
        write_zip(
            &path,
            &[
                ("xl/sharedStrings.xml", r#"<sst><si><t>章节</t></si><si><r><t>极限</t></r><r><t>定义</t></r></si><si><t/></si></sst>"#),
                ("xl/worksheets/sheet2.xml", r#"<worksheet><sheetData><row r="1"><c r="A1" t="inlineStr"><is><t>第二表</t></is></c></row></sheetData></worksheet>"#),
                ("xl/worksheets/sheet1.xml", r#"<worksheet><sheetData><row r="1"><c r="A1" t="s"><v>0</v></c><c r="B1" t="s"><v>1</v></c><c r="C1"><v>42</v></c></row><row r="2"><c r="A2" t="inlineStr"><is><t>备注 &lt;x&gt;</t></is></c></row></sheetData></worksheet>"#),
            ],
        );
        let text = extract_xlsx_text(&path).expect("xlsx");
        assert!(text.contains("章节\t极限定义\t42"), "{text}");
        assert!(text.contains("备注 <x>"), "{text}");
        assert!(text.find("工作表 1").unwrap() < text.find("工作表 2").unwrap(), "{text}");
        assert!(text.contains("第二表"));
    }

    #[test]
    fn docx_table_cells_and_rows_keep_separators() {
        let xml = r#"<w:document><w:body><w:tbl><w:tr><w:tc><w:p><w:r><w:t>姓名</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>成绩</w:t></w:r></w:p></w:tc></w:tr><w:tr><w:tc><w:p><w:r><w:t>张三</w:t></w:r></w:p></w:tc><w:tc><w:p><w:r><w:t>95</w:t></w:r></w:p></w:tc></w:tr></w:tbl></w:body></w:document>"#;
        let text = docx_xml_to_text(xml);
        let header = text.lines().find(|line| line.contains("姓名")).expect("表头行");
        assert!(header.contains("成绩") && header.contains('\t'), "同一行应含两列：{text}");
        let row = text.lines().find(|line| line.contains("张三")).expect("数据行");
        assert!(row.contains("95"), "同一行应包含 95：{text}");
    }

    #[test]
    fn pptx_and_xlsx_are_recognized_and_size_checked() {
        assert_eq!(DocKind::from_path(Path::new("a.pptx")), Some(DocKind::Pptx));
        assert_eq!(DocKind::from_path(Path::new("a.XLSX")), Some(DocKind::Xlsx));
        assert!(ensure_file_size(DocKind::Pptx, MAX_OFFICE_BYTES).is_ok());
        let error = ensure_file_size(DocKind::Xlsx, MAX_OFFICE_BYTES + 1).unwrap_err();
        assert!(error.contains("表格（Excel）"), "{error}");
    }
}
