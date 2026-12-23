//! POST /api/query 与 /api/query/stream：检索 → 重排 → 生成（SSE：trace → citations → token* → done）。

use std::convert::Infallible;
use std::time::{Duration, Instant};

use axum::{
    extract::State,
    response::sse::{Event, KeepAlive, Sse},
    Json,
};
use futures::{Stream, StreamExt};
use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::{
    error::AppError,
    generator::{ChatStreamEvent, GenerationStats, GENERATION_TIMEOUT_SECS},
    retrieve,
    state::AppState,
};

const RERANK_CANDIDATES: usize = 10;

const DEFAULT_TOP_K: usize = 3;

const MAX_TOP_K: usize = 10;

/// System prompt，规格写死，不改。
const SYSTEM_PROMPT: &str = "你是一个基于给定资料回答问题的助手。\n\
规则：\n\
1. 只能使用【资料】中的内容回答问题，不得使用资料外的知识\n\
2. 每个事实性陈述末尾必须标注来源编号，格式为 [1] [2]，可多个\n\
3. 如果资料不足以回答问题，明确回复\"根据已有资料无法回答该问题\"，不要编造\n\
4. 不要重复资料原文，用你自己的话组织答案";

/// 带图片提问时的 system prompt：允许基于图片作答，检索到资料时仍标注引用。
const IMAGE_SYSTEM_PROMPT: &str = "你是一个看图讲题的助手。\n\
规则：\n\
1. 先准确识别图片中的题目/文字，再给出清晰、分步的解答\n\
2. 数学公式使用 LaTeX（行内 $...$，独立公式 $$...$$）\n\
3. 如果【资料】提供了相关内容，事实性陈述末尾标注来源编号 [1] [2]；资料不足时可根据图片内容推理，但不得编造图片中不存在的信息\n\
4. 不要整段复述图片文字，直接回答问题";

/// 仅发图不打字时的默认检索/提问文本。
const DEFAULT_IMAGE_QUERY: &str = "请识别并解答图片中的问题。";

/// 知识库没有任何可引用内容时的固定答复：避免返回空 answer 让前端渲染空白气泡。
const NO_CONTEXT_ANSWER: &str = "根据已有资料无法回答该问题";

/// 聊天图片 Data URL 上限（base64 字符数，约 9 MB 二进制）。
const MAX_IMAGE_DATA_URL_BYTES: usize = 12 * 1024 * 1024;

#[derive(Debug, Clone, Deserialize)]
pub struct ChatHistoryTurn {
    pub role: String,
    pub content: String,
}

/// 带入提示词的历史轮数上限 / 单轮字符上限（对话页多轮追问用）。
const HISTORY_MAX_TURNS: usize = 6;
const HISTORY_MAX_CHARS_PER_TURN: usize = 600;

#[derive(Debug, Deserialize)]
pub struct QueryRequest {
    pub query: String,
    #[serde(default = "default_top_k")]
    pub top_k: usize,
    /// 轻集合过滤；缺省 / 空串 = 全库，与未引入集合时行为一致。
    #[serde(default)]
    pub collection_id: Option<String>,
    /// 可选：随问题一起发送的图片（PNG / JPEG / WebP 的 base64 Data URL）。
    #[serde(default)]
    pub image: Option<String>,
    /// 可选：本会话此前的对话轮次（user / assistant），用于多轮追问。
    #[serde(default)]
    pub history: Option<Vec<ChatHistoryTurn>>,
}

/// 把历史轮次格式化为提示词片段；无有效历史时返回空串。
fn format_history(history: Option<&[ChatHistoryTurn]>) -> String {
    let Some(turns) = history else {
        return String::new();
    };
    let mut lines: Vec<String> = Vec::new();
    for turn in turns.iter().rev().take(HISTORY_MAX_TURNS).rev() {
        let content: String = turn
            .content
            .trim()
            .chars()
            .take(HISTORY_MAX_CHARS_PER_TURN)
            .collect();
        if content.is_empty() {
            continue;
        }
        let label = if turn.role == "assistant" { "助手" } else { "用户" };
        lines.push(format!("{label}：{content}"));
    }
    if lines.is_empty() {
        return String::new();
    }
    format!(
        "【对话历史】（仅用于理解追问与指代，事实仍以本次【资料】为准）\n{}\n\n",
        lines.join("\n")
    )
}

/// 校验并归一化图片 Data URL；缺省/空串返回 `None`。
fn validate_image_data_url(image: Option<&str>) -> Result<Option<String>, AppError> {
    let Some(raw) = image else {
        return Ok(None);
    };
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    let head: String = trimmed.chars().take(32).collect::<String>().to_ascii_lowercase();
    let allowed = [
        "data:image/png;base64,",
        "data:image/jpeg;base64,",
        "data:image/jpg;base64,",
        "data:image/webp;base64,",
    ];
    if !allowed.iter().any(|prefix| head.starts_with(prefix)) {
        return Err(AppError::bad_request(
            "`image` 必须是 PNG / JPEG / WebP 的 base64 Data URL",
        ));
    }
    if trimmed.len() > MAX_IMAGE_DATA_URL_BYTES {
        return Err(AppError::bad_request(format!(
            "图片过大：Data URL 超过 {} MB 上限",
            MAX_IMAGE_DATA_URL_BYTES / 1_048_576
        )));
    }
    Ok(Some(trimmed.to_string()))
}

fn default_top_k() -> usize {
    DEFAULT_TOP_K
}

#[derive(Debug, Serialize)]
pub struct QueryResponse {
    pub answer: String,
    pub citations: Vec<Citation>,
}

#[derive(Debug, Serialize)]
pub struct Citation {
    pub index: usize,
    /// chunks 表主键，前端凭此调 `GET /api/chunk/:id` 拉原文。
    pub id: String,
    pub chunk_path: String,
    pub source: String,
    pub rerank_score: f32,
    /// 引用片段开头（最多 160 字）：前端打开原文抽屉时据此定位并高亮对应位置。
    pub snippet: String,
}

struct ContextChunk {
    id: String,
    chunk_path: String,
    text: String,
    source: String,
    rerank_score: f32,
}

pub async fn query(
    State(state): State<AppState>,
    Json(request): Json<QueryRequest>,
) -> Result<Json<QueryResponse>, AppError> {
    let typed = request.query.trim().to_string();
    let image = validate_image_data_url(request.image.as_deref())?;
    let query = if typed.is_empty() {
        if image.is_some() {
            DEFAULT_IMAGE_QUERY.to_string()
        } else {
            return Err(AppError::bad_request("`query` must not be empty"));
        }
    } else {
        typed
    };
    let top_k = request.top_k.clamp(1, MAX_TOP_K);

    let collection = retrieve::normalize_collection_id(request.collection_id.as_deref());

    let retrieve_started = Instant::now();
    let candidates =
        retrieve::run_retrieval(&state, &query, RERANK_CANDIDATES, collection.as_deref()).await?;
    let retrieve_ms = elapsed_ms(retrieve_started);

    let (context, rerank_ms): (Vec<ContextChunk>, f64) = if candidates.is_empty() {
        (Vec::new(), 0.0)
    } else {
        // 与 /api/rank 一致：输入来自 `indexed_text`（含标题路径）。
        let documents: Vec<String> = candidates
            .iter()
            .map(|candidate| candidate.indexed_text())
            .collect();

        let rerank_started = Instant::now();
        let ranked = state
            .reranker
            .rerank(&query, &documents)
            .await
            .map_err(AppError::internal)?;
        let rerank_ms = elapsed_ms(rerank_started);

        let context: Vec<ContextChunk> = ranked
            .into_iter()
            .take(top_k)
            .filter_map(|(index, score)| {
                candidates.get(index).map(|candidate| ContextChunk {
                    id: candidate.id.clone(),
                    chunk_path: candidate.chunk_path.clone(),
                    text: candidate.text.clone(),
                    source: candidate.source.clone(),
                    rerank_score: score,
                })
            })
            .collect();
        (context, rerank_ms)
    };

    let images: Vec<String> = image.into_iter().collect();
    let has_image = !images.is_empty();

    if context.is_empty() && !has_image {
        tracing::warn!(query_chars = query.chars().count(), "no candidate retrieved, nothing to generate from");
        return Ok(Json(QueryResponse {
            answer: NO_CONTEXT_ANSWER.to_string(),
            citations: Vec::new(),
        }));
    }

    let system_prompt = if has_image {
        IMAGE_SYSTEM_PROMPT
    } else {
        SYSTEM_PROMPT
    };
    let history_text = format_history(request.history.as_deref());
    let user_prompt = build_prompt(&context, &query, has_image, &history_text);

    let generate_started = Instant::now();
    let (answer, stats) = state
        .generator
        .generate_with_images(system_prompt, &user_prompt, &images)
        .await
        .map_err(|error| match error {
            crate::generator::GenerateError::Timeout { seconds } => AppError::timeout(format!(
                "generation exceeded the {seconds}s budget; \
                 try a smaller `top_k` or use POST /api/rank (retrieval only)"
            )),
            crate::generator::GenerateError::Upstream(error) => {
                AppError::upstream(format!("{error:#}"))
            }
        })?;
    let generate_ms = elapsed_ms(generate_started);

    let citations: Vec<Citation> = context
        .iter()
        .enumerate()
        .map(|(index, chunk)| Citation {
            index: index + 1,
            id: chunk.id.clone(),
            chunk_path: chunk.chunk_path.clone(),
            source: chunk.source.clone(),
            rerank_score: chunk.rerank_score,
            snippet: citation_snippet(&chunk.text),
        })
        .collect();

    let total_ms = retrieve_ms + rerank_ms + generate_ms;

    tracing::info!(
        query_chars = query.chars().count(),
        retrieve_ms,
        rerank_ms,
        generate_ms,
        total_ms,
        context_chunks = context.len(),
        has_image,
        eval_count = stats.eval_count,
        eval_ms = stats.eval_ms,
        thinking_chars = stats.thinking_chars,
        answer_chars = answer.chars().count(),
        "query completed"
    );

    Ok(Json(QueryResponse { answer, citations }))
}

/// `POST /api/query/stream` —— 同流程，以 SSE 逐 token 推送。
/// 事件序列：`trace` → `citations` → `token`* → `done`；失败改为 `error`。
pub async fn query_stream(
    State(state): State<AppState>,
    Json(request): Json<QueryRequest>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>> + Send + 'static>, AppError> {
    let typed = request.query.trim().to_string();
    let image = validate_image_data_url(request.image.as_deref())?;
    let query = if typed.is_empty() {
        if image.is_some() {
            DEFAULT_IMAGE_QUERY.to_string()
        } else {
            return Err(AppError::bad_request("`query` must not be empty"));
        }
    } else {
        typed
    };
    let top_k = request.top_k.clamp(1, MAX_TOP_K);

    let collection = retrieve::normalize_collection_id(request.collection_id.as_deref());

    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(32);
    // tx 随任务结束而 drop，rx 随之结束；无需额外登记任务句柄。
    let history_text = format_history(request.history.as_deref());
    tokio::spawn(async move {
        run_query_stream(state, query, top_k, collection, image, history_text, tx).await;
    });

    // tokio mpsc Receiver 不直接实现 futures Stream；用 unfold 桥接给 Sse。
    let sse_stream = futures::stream::unfold(rx, |mut rx| async move {
        rx.recv().await.map(|event| (event, rx))
    });
    Ok(Sse::new(sse_stream).keep_alive(KeepAlive::new()))
}

/// SSE 事件发送端（tokio mpsc；接收端断开可通过 `tx.closed()` 直接感知）。
type EventSender = tokio::sync::mpsc::Sender<Result<Event, Infallible>>;

/// 与上游 future 竞争 SSE 接收端关闭：接收端被丢弃（点击停止 / 关闭页面）后
/// `tx.closed()` 立即就绪，返回 `None`；被竞争的 future 随 select 退出被 drop，
/// 其持有的上游请求 / 生成流随之取消，避免模型继续空转占资源。
/// 业务 future 只被借用，后续仍可继续使用 `tx` 发送事件。
async fn select_closed<T>(tx: &EventSender, fut: impl std::future::Future<Output = T>) -> Option<T> {
    tokio::select! {
        result = fut => Some(result),
        _ = tx.closed() => None,
    }
}

/// SSE 工作体；所有失败都转成 `event: error`，故不返回 `Result`。
async fn run_query_stream(
    state: AppState,
    query: String,
    top_k: usize,
    collection_id: Option<String>,
    image: Option<String>,
    history_text: String,
    mut tx: EventSender,
) {
    let total_started = Instant::now();

    let retrieve_started = Instant::now();
    let retrieve::RetrievalOutcome { hits: candidates, trace } = match select_closed(
        &tx,
        retrieve::run_retrieval_detailed(
            &state,
            &query,
            RERANK_CANDIDATES,
            collection_id.as_deref(),
            None,
        ),
    )
    .await
    {
        Some(Ok(outcome)) => outcome,
        Some(Err(error)) => {
            emit_error(&mut tx, &app_error_message(error)).await;
            return;
        }
        None => {
            tracing::info!("query stream client disconnected during retrieval");
            return;
        }
    };
    let retrieve_ms = elapsed_ms(retrieve_started);

    let documents: Vec<String> = candidates
        .iter()
        .map(|candidate| candidate.indexed_text())
        .collect();

    let rerank_started = Instant::now();
    let ranked: Vec<(usize, f32)> = if documents.is_empty() {
        Vec::new()
    } else {
        match select_closed(&tx, state.reranker.rerank(&query, &documents)).await {
            Some(Ok(ranked)) => ranked,
            Some(Err(error)) => {
                emit_error(&mut tx, &format!("{error:#}")).await;
                return;
            }
            None => {
                tracing::info!("query stream client disconnected during rerank");
                return;
            }
        }
    };
    let rerank_ms = elapsed_ms(rerank_started);

    let context: Vec<ContextChunk> = ranked
        .into_iter()
        .take(top_k)
        .filter_map(|(index, score)| {
            candidates.get(index).map(|candidate| ContextChunk {
                id: candidate.id.clone(),
                chunk_path: candidate.chunk_path.clone(),
                text: candidate.text.clone(),
                source: candidate.source.clone(),
                rerank_score: score,
            })
        })
        .collect();

    let citations: Vec<Citation> = context
        .iter()
        .enumerate()
        .map(|(index, chunk)| Citation {
            index: index + 1,
            id: chunk.id.clone(),
            chunk_path: chunk.chunk_path.clone(),
            source: chunk.source.clone(),
            rerank_score: chunk.rerank_score,
            snippet: citation_snippet(&chunk.text),
        })
        .collect();

    // 先发 trace：前端可先渲染检索脚注；耗时沿用上面两个计时点。
    emit_named(&mut tx, "trace", trace_data(trace, context.len(), retrieve_ms, rerank_ms)).await;

    // ---- 4. 引用先发，前端可立即渲染 ----
    let citations_json = serde_json::to_string(&citations).unwrap_or_else(|_| "[]".to_string());
    emit_named(&mut tx, "citations", citations_json).await;

    let images: Vec<String> = image.into_iter().collect();
    let has_image = !images.is_empty();

    if context.is_empty() && !has_image {
        tracing::warn!(query_chars = query.chars().count(), "no candidate retrieved, nothing to generate from");
        let total_ms = retrieve_ms + rerank_ms;
        // 没有可生成的内容时也给出明确答复，前端不会显示空白气泡。
        emit_named(
            &mut tx,
            "token",
            json!({ "text": NO_CONTEXT_ANSWER }).to_string(),
        )
        .await;
        emit_named(
            &mut tx,
            "done",
            json!({ "total_ms": total_ms, "generate_ms": 0.0 }).to_string(),
        )
        .await;
        return;
    }

    let system_prompt = if has_image {
        IMAGE_SYSTEM_PROMPT
    } else {
        SYSTEM_PROMPT
    };
    let user_prompt = build_prompt(&context, &query, has_image, &history_text);

    let generate_started = Instant::now();
    let mut tokens = match select_closed(
        &tx,
        state.generator.stream_chat_with_images(system_prompt, &user_prompt, &images),
    )
    .await
    {
        Some(Ok(tokens)) => tokens,
        Some(Err(error)) => {
            emit_error(&mut tx, &error.to_string()).await;
            return;
        }
        None => {
            tracing::info!("query stream client disconnected before generation");
            return;
        }
    };

    let deadline = tokio::time::Instant::now() + Duration::from_secs(GENERATION_TIMEOUT_SECS);
    let mut stats = GenerationStats::default();
    let mut answer = String::new();
    let mut first_token_ms = 0.0_f64;

    loop {
        let next = tokio::select! {
            _ = tx.closed() => {
                tracing::info!(
                    answer_chars = answer.chars().count(),
                    "query stream client disconnected, abort generation"
                );
                return;
            }
            next = tokio::time::timeout_at(deadline, tokens.next()) => next,
        };
        match next {
            Err(_) => {
                emit_error(
                    &mut tx,
                    &format!("generation exceeded the {GENERATION_TIMEOUT_SECS}s budget"),
                )
                .await;
                return;
            }
            Ok(None) => break,
            Ok(Some(Err(error))) => {
                emit_error(&mut tx, &error.to_string()).await;
                return;
            }
            Ok(Some(Ok(ChatStreamEvent::Token(text)))) => {
                if answer.is_empty() {
                    first_token_ms = elapsed_ms(generate_started);
                }
                answer.push_str(&text);
                emit_named(&mut tx, "token", json!({ "text": text }).to_string()).await;
            }
            Ok(Some(Ok(ChatStreamEvent::Done(done)))) => {
                stats = done;
                break;
            }
        }
    }
    let generate_ms = elapsed_ms(generate_started);

    if answer.trim().is_empty() {
        emit_error(
            &mut tx,
            &format!(
                "model service returned an empty answer for model `{}`",
                state.generator.model()
            ),
        )
        .await;
        return;
    }

    let total_ms = retrieve_ms + rerank_ms + generate_ms;

    tracing::info!(
        query_chars = query.chars().count(),
        retrieve_ms,
        rerank_ms,
        generate_ms,
        total_ms,
        wall_ms = elapsed_ms(total_started),
        first_token_ms,
        context_chunks = context.len(),
        has_image,
        eval_count = stats.eval_count,
        eval_ms = stats.eval_ms,
        thinking_chars = stats.thinking_chars,
        answer_chars = answer.chars().count(),
        "query stream completed"
    );

    emit_named(
        &mut tx,
        "done",
        json!({ "total_ms": total_ms, "generate_ms": generate_ms }).to_string(),
    )
    .await;
}

async fn emit(tx: &mut EventSender, event: Event) {
    let _ = tx.send(Ok(event)).await;
}

async fn emit_named(tx: &mut EventSender, name: &'static str, data: String) {
    emit(tx, Event::default().event(name).data(data)).await;
}

async fn emit_error(tx: &mut EventSender, message: &str) {
    tracing::warn!(message, "query stream failed");
    emit_named(tx, "error", json!({ "message": message }).to_string()).await;
}

fn app_error_message(error: AppError) -> String {
    match error {
        AppError::BadRequest(message)
        | AppError::Unauthorized(message)
        | AppError::NotFound(message)
        | AppError::Upstream(message)
        | AppError::Timeout(message) => message,
        AppError::Internal(error) => { tracing::warn!(error = %format!("{error:#}"), "internal error"); crate::error::INTERNAL_ERROR_MESSAGE.to_string() }
        AppError::InternalWithBody { original, .. } => app_error_message(*original),
    }
}

/// 构造 `trace` 事件 data；耗时为调用方已算好的值，不重新计时。
fn trace_data(
    trace: retrieve::RetrievalTrace,
    rerank_count: usize,
    retrieve_ms: f64,
    rerank_ms: f64,
) -> String {
    json!({
        "vector_hits": trace.vector_hits,
        "bm25_hits": trace.bm25_hits,
        "rrf_count": trace.rrf_count,
        "rerank_count": rerank_count,
        "retrieve_ms": retrieve_ms,
        "rerank_ms": rerank_ms,
    })
    .to_string()
}

/// 带图片且没有检索到资料时省略空的【资料】段；其余情况与纯文本 prompt 完全一致。
fn build_prompt(context: &[ContextChunk], query: &str, has_image: bool, history: &str) -> String {
    if has_image && context.is_empty() {
        format!("{history}【问题】\n{query}")
    } else {
        build_user_prompt(context, query, history)
    }
}

fn build_user_prompt(context: &[ContextChunk], query: &str, history: &str) -> String {
    let mut prompt = String::from(history);
    prompt.push_str("【资料】\n");

    for (index, chunk) in context.iter().enumerate() {
        prompt.push_str(&format!("[{}] {}\n{}\n", index + 1, chunk.chunk_path, chunk.text));
    }

    prompt.push_str("\n【问题】\n");
    prompt.push_str(query);
    prompt
}

const CITATION_SNIPPET_CHARS: usize = 160;

/// 引用片段开头：足够在前端原文抽屉里唯一定位并高亮，又不会把整段原文塞进 SSE。
fn citation_snippet(text: &str) -> String {
    let trimmed = text.trim();
    let mut snippet: String = trimmed.chars().take(CITATION_SNIPPET_CHARS).collect();
    if trimmed.chars().count() > CITATION_SNIPPET_CHARS {
        snippet.push('…');
    }
    snippet
}

fn elapsed_ms(started: Instant) -> f64 {
    (started.elapsed().as_secs_f64() * 1000.0 * 10.0).round() / 10.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn context(path: &str, text: &str) -> ContextChunk {
        ContextChunk {
            id: "test-0000".to_string(),
            chunk_path: path.to_string(),
            text: text.to_string(),
            source: "sample.md".to_string(),
            rerank_score: 0.0,
        }
    }

    #[test]
    fn numbers_blocks_and_appends_question() {
        let context = vec![
            context("第二章 检索架构 > 2.1 混合检索", "混合检索分三路。"),
            context("第一章 项目概述", "本项目数据隐私优先。"),
        ];

        let prompt = build_user_prompt(&context, "第二章讲了什么", "");
        let expected = "【资料】\n\
[1] 第二章 检索架构 > 2.1 混合检索\n混合检索分三路。\n\
[2] 第一章 项目概述\n本项目数据隐私优先。\n\
\n【问题】\n第二章讲了什么";

        assert_eq!(prompt, expected);
    }

    #[test]
    fn validates_image_data_urls() {
        assert!(validate_image_data_url(None).unwrap().is_none());
        assert!(validate_image_data_url(Some("   ")).unwrap().is_none());
        let png = "data:image/png;base64,AAAA";
        assert_eq!(validate_image_data_url(Some(png)).unwrap().as_deref(), Some(png));
        let jpeg = "data:image/jpeg;base64,BBBB";
        assert!(validate_image_data_url(Some(jpeg)).is_ok());
        let webp = "data:image/webp;base64,CCCC";
        assert!(validate_image_data_url(Some(webp)).is_ok());
        assert!(validate_image_data_url(Some("https://example.com/a.png")).is_err());
        assert!(validate_image_data_url(Some("data:image/gif;base64,DDDD")).is_err());
        let huge = format!("data:image/png;base64,{}", "A".repeat(MAX_IMAGE_DATA_URL_BYTES));
        assert!(validate_image_data_url(Some(&huge)).is_err());
    }

    #[test]
    fn build_prompt_omits_empty_context_only_for_image_queries() {
        let with_image = build_prompt(&[], "这题怎么做", true, "");
        assert_eq!(with_image, "【问题】\n这题怎么做");
        let without_image = build_prompt(&[], "这题怎么做", false, "");
        assert!(without_image.starts_with("【资料】\n"));
        let with_context = build_prompt(&[context("第一章", "资料内容")], "总结", true, "");
        assert!(with_context.contains("【资料】"));
        assert!(with_context.contains("资料内容"));
    }

    #[test]
    fn format_history_keeps_recent_turns_and_truncates_long_content() {
        let turns: Vec<ChatHistoryTurn> = (0..8)
            .map(|i| ChatHistoryTurn {
                role: if i % 2 == 0 { "user".into() } else { "assistant".into() },
                content: format!("第{i}轮内容"),
            })
            .collect();
        let text = format_history(Some(&turns));
        // 只保留最近 HISTORY_MAX_TURNS 轮：第 0、1 轮被丢掉
        assert!(!text.contains("第0轮内容"));
        assert!(!text.contains("第1轮内容"));
        assert!(text.contains("用户：第6轮内容"));
        assert!(text.contains("助手：第7轮内容"));
        assert!(text.starts_with("【对话历史】"));

        // 空白历史返回空串
        assert_eq!(format_history(None), "");
        assert_eq!(format_history(Some(&[])), "");
        assert_eq!(
            format_history(Some(&[ChatHistoryTurn { role: "user".into(), content: "   ".into() }])),
            ""
        );

        // 超长内容被截断
        let long = ChatHistoryTurn { role: "user".into(), content: "字".repeat(HISTORY_MAX_CHARS_PER_TURN + 50) };
        let truncated = format_history(Some(&[long]));
        assert!(truncated.contains(&format!("用户：{}", "字".repeat(HISTORY_MAX_CHARS_PER_TURN))));
        assert!(!truncated.contains(&"字".repeat(HISTORY_MAX_CHARS_PER_TURN + 1)));
    }

    #[test]
    fn build_user_prompt_places_history_before_materials() {
        let history = format_history(Some(&[ChatHistoryTurn { role: "user".into(), content: "上一轮问题".into() }]));
        let prompt = build_user_prompt(&[context("第一章", "资料内容")], "接着上一轮", &history);
        let history_at = prompt.find("【对话历史】").expect("history block");
        let material_at = prompt.find("【资料】").expect("material block");
        let question_at = prompt.find("【问题】").expect("question block");
        assert!(history_at < material_at && material_at < question_at);
        assert!(prompt.ends_with("接着上一轮"));
    }

    #[test]
    fn image_system_prompt_mentions_image_and_latex() {
        assert!(IMAGE_SYSTEM_PROMPT.contains("图片"));
        assert!(IMAGE_SYSTEM_PROMPT.contains("LaTeX"));
        assert!(IMAGE_SYSTEM_PROMPT.contains("不得编造"));
    }

    #[test]
    fn system_prompt_contains_all_four_rules() {
        for rule in ["不得使用资料外的知识", "[1] [2]", "根据已有资料无法回答该问题", "不要重复资料原文"] {
            assert!(SYSTEM_PROMPT.contains(rule), "system prompt 缺少规则片段：{rule}");
        }
    }

    #[test]
    fn trace_event_carries_leg_counts_and_timings() {
        let data = trace_data(
            retrieve::RetrievalTrace {
                vector_hits: 6,
                bm25_hits: 2,
                rrf_count: 6,
            },
            3,
            37.8,
            1620.4,
        );

        let value: serde_json::Value = serde_json::from_str(&data).expect("trace data 必须是合法 JSON");
        assert_eq!(value["vector_hits"].as_u64(), Some(6));
        assert_eq!(value["bm25_hits"].as_u64(), Some(2));
        assert_eq!(value["rrf_count"].as_u64(), Some(6));
        assert_eq!(value["rerank_count"].as_u64(), Some(3));
        assert_eq!(value["retrieve_ms"].as_f64(), Some(37.8));
        assert_eq!(value["rerank_ms"].as_f64(), Some(1620.4));
        assert_eq!(
            value.as_object().expect("trace data 必须是对象").len(),
            6,
            "trace 只应包含约定的 6 个字段"
        );
    }

    #[test]
    fn app_error_message_unwraps_every_variant() {
        assert_eq!(app_error_message(AppError::bad_request("bad input")), "bad input");
        assert_eq!(app_error_message(AppError::upstream("upstream down")), "upstream down");
        assert_eq!(app_error_message(AppError::timeout("too slow")), "too slow");
        assert_eq!(
            app_error_message(AppError::internal(anyhow::anyhow!("boom"))),
            crate::error::INTERNAL_ERROR_MESSAGE
        );
    }

    #[tokio::test]
    async fn select_closed_aborts_when_receiver_dropped() {
        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(8);
        drop(rx);
        let start = Instant::now();
        // 业务 future 本应挂起 5s；接收端已被丢弃，select 应经 `tx.closed()` 立即退出。
        let result = select_closed(&tx, tokio::time::sleep(Duration::from_secs(5))).await;
        assert!(result.is_none());
        assert!(start.elapsed() < Duration::from_millis(200));
    }

    #[tokio::test]
    async fn select_closed_passes_through_when_future_finishes() {
        let (tx, _rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(8);
        let result = select_closed(&tx, async { 42_u32 }).await;
        assert_eq!(result, Some(42));
    }

    /// 桩服务：embeddings / rerank 快速返回，chat/completions 挂起 5s，
    /// 用于验证前端断开后 `run_query_stream` 能在远短于挂起时长内结束并取消上游请求。
    async fn spawn_hanging_chat_stub() -> (String, tokio::task::JoinHandle<()>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind stub listener");
        let addr = listener.local_addr().unwrap();
        let handle = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                tokio::spawn(async move {
                    let mut buf = [0u8; 16384];
                    let mut head = Vec::new();
                    let request_line = loop {
                        let Ok(n) = stream.read(&mut buf).await else { return };
                        if n == 0 { return }
                        head.extend_from_slice(&buf[..n]);
                        if let Some(pos) = head.windows(4).position(|w| w == b"\r\n\r\n") {
                            let head_text = String::from_utf8_lossy(&head[..pos]);
                            break head_text.lines().next().unwrap_or_default().to_string();
                        }
                    };

                    if request_line.contains("/embeddings") {
                        let vector = vec![0.0_f32; crate::embedder::EMBEDDING_DIM];
                        let body = serde_json::json!({ "data": [{ "index": 0, "embedding": vector }] })
                            .to_string();
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(body.as_bytes()).await;
                    } else if request_line.contains("/rerank") {
                        let body = serde_json::json!({ "results": [{ "index": 0, "relevance_score": 0.9 }] })
                            .to_string();
                        let header = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let _ = stream.write_all(header.as_bytes()).await;
                        let _ = stream.write_all(body.as_bytes()).await;
                    } else if request_line.contains("/chat/completions") {
                        // 模拟模型长时间不出首响应；接收端断开时由调用方 drop 上游 future 取消。
                        tokio::time::sleep(Duration::from_secs(5)).await;
                    }
                });
            }
        });
        (format!("http://{addr}/v1"), handle)
    }

    #[tokio::test]
    async fn run_query_stream_aborts_when_client_drops_during_generation() {
        use crate::reranker::Reranker;
        use crate::store::{ChunkRecord, ChunkStore};
        use crate::tokenizer::Tokenizer;

        let (base_url, stub) = spawn_hanging_chat_stub().await;
        let config = crate::config::ModelConfig {
            chat: crate::config::ServiceConfig {
                base_url: base_url.clone(),
                model: "stub-chat".to_string(),
                api_key: "local".to_string(),
            },
            embed: crate::config::ServiceConfig {
                base_url: base_url.clone(),
                model: "stub-embed".to_string(),
                api_key: "local".to_string(),
            },
            rerank: crate::config::ServiceConfig {
                base_url,
                model: "stub-rerank".to_string(),
                api_key: "local".to_string(),
            },
        };

        let db = crate::db::Db::open_in_memory().expect("in-memory db");
        let store = ChunkStore::new(db.clone());
        store
            .append(&[ChunkRecord {
                id: "chunk-stub-1".to_string(),
                text: "桩知识库正文，用于命中检索。".to_string(),
                vector: vec![0.0; crate::embedder::EMBEDDING_DIM],
                source: "stub.md".to_string(),
                chunk_path: "第一章 > 1.1".to_string(),
                collection_id: crate::store::DEFAULT_COLLECTION_ID.to_string(),
            }])
            .await
            .expect("append stub chunk");

        let state = crate::state::AppState::new(
            store,
            crate::embedder::Embedder::with_api_key(
                &config.embed.base_url,
                &config.embed.model,
                &config.embed.api_key,
            )
            .expect("embedder"),
            Tokenizer::new(),
            Reranker::with_api_key(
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
        );

        let (tx, rx) = tokio::sync::mpsc::channel::<Result<Event, Infallible>>(32);
        let handle = tokio::spawn(async move {
            run_query_stream(
                state,
                "桩问题".to_string(),
                3,
                None,
                None,
                String::new(),
                tx,
            )
            .await;
        });

        // 先让任务进入检索 / 重排 / 建流阶段，再模拟前端关闭页面（丢弃接收端）。
        tokio::time::sleep(Duration::from_millis(80)).await;
        drop(rx);

        let start = Instant::now();
        handle.await.expect("run_query_stream task should join");
        assert!(
            start.elapsed() < Duration::from_millis(500),
            "disconnected task should abort within ~500ms, took {:?}",
            start.elapsed()
        );
        stub.abort();
    }
}
