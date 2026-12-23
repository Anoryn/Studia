//! AI 学习助手：答疑（先检索知识库再生成，支持 SSE 流式）与学习诊断。

use std::convert::Infallible;
use std::time::{Duration, Instant};

use axum::{
    extract::{Path, Query, State},
    response::sse::{Event, KeepAlive, Sse},
    routing::{delete, get, post},
    Json, Router,
};
use futures::{channel::mpsc, SinkExt, Stream, StreamExt};
use rusqlite::{params, Connection, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    auth::AuthUser,
    db::{self, diff_days_inclusive, normalize_date, parse_weak_points},
    error::AppError,
    generator::{ChatStreamEvent, GENERATION_TIMEOUT_SECS},
    retrieve,
    state::AppState,
};

/// 知识库答疑：优先依据检索到的资料，资料不足时明说并给出通用建议。
const QA_SYSTEM_PROMPT: &str = "你是一名耐心、严谨的考研学习助手。\n\
规则：\n\
1. 如果【参考知识库】中有与问题相关的内容，优先依据资料作答，并在对应结论后用 [1] [2] 标注来源编号；\n\
2. 如果资料不足以回答，明确说明“知识库中没有找到直接依据”，再基于通用学科知识给出解答，不要伪造引用；\n\
3. 讲解要分步骤、抓住考点和易错点，必要时给出简短的记忆口诀或例题；\n\
4. 不要复述资料原文，用自己的话组织答案。";

const PAPER_SYSTEM_PROMPT: &str = "你是一名严谨的中文学术写作助手。\n\\
请尊重用户已有观点和事实，不虚构数据、实验结果或参考文献。\n\\
按照用户指令直接输出可编辑的论文内容，避免解释工作过程。";

/// 学习诊断：输出结构化 Markdown 报告。
const DIAGNOSIS_SYSTEM_PROMPT: &str = "你是一名考研学习规划教练，擅长根据学习记录做诊断。\n\
请根据用户提供的学习计划、打卡统计、薄弱点、任务完成情况，输出一份中文 Markdown 学习诊断报告，包含以下小节：\n\
## 总体评估\n## 进度分析\n## 薄弱点分析\n## 改进建议\n## 下一阶段计划\n\
要求：数据引用准确；建议具体可执行（例如每天投入多长时间、优先复习哪些知识点、如何安排刷题与复盘）；不要泛泛而谈。";

const QA_CONTEXT_CHUNKS: usize = 4;
const QA_RETRIEVE_CANDIDATES: usize = 10;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/ai/chat/send", post(send_chat))
        .route("/api/ai/chat/stream", post(send_chat_stream))
        .route("/api/ai/chat/history", get(chat_history).delete(clear_chat_history))
        .route("/api/ai/diagnosis/create", post(create_diagnosis))
        .route("/api/ai/diagnosis/history", get(diagnosis_history))
        .route("/api/ai/diagnosis/detail/{id}", get(diagnosis_detail))
        .route("/api/ai/diagnosis/delete/{id}", delete(delete_diagnosis))
}

// ---------------------------------------------------------------------------
// AI 答疑
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SendChatRequest {
    pub content: String,
    pub knowledge_point: Option<String>,
    pub collection_id: Option<String>,
    /// 论文写作等一次性生成请求不读取或写入答疑历史。
    pub persist: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct ChatHistoryQuery {
    pub limit: Option<i64>,
}

struct QaContext {
    index: usize,
    id: String,
    source: String,
    chunk_path: String,
    text: String,
    rerank_score: f32,
}

async fn send_chat(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<SendChatRequest>,
) -> Result<Json<Value>, AppError> {
    let content = request.content.trim().to_string();
    if content.is_empty() {
        return Err(AppError::bad_request("问题内容不能为空"));
    }
    let knowledge_point = request
        .knowledge_point
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let collection = retrieve::normalize_collection_id(request.collection_id.as_deref());

    // 1) 先查本地知识库：混合检索（向量 + BM25 + RRF）→ 重排 → 取前 N 条作为参考资料。
    let hits = retrieve::run_retrieval(
        &state,
        &content,
        QA_RETRIEVE_CANDIDATES,
        collection.as_deref(),
    )
    .await
    .map_err(|error| AppError::upstream(format!("知识库检索失败：{}", app_error_message(error))))?;

    let context: Vec<QaContext> = if hits.is_empty() {
        Vec::new()
    } else {
        let documents: Vec<String> = hits.iter().map(|hit| hit.indexed_text()).collect();
        let ranked = state
            .reranker
            .rerank(&content, &documents)
            .await
            .map_err(|error| AppError::upstream(format!("知识库重排失败：{error:#}")))?;

        ranked
            .into_iter()
            .take(QA_CONTEXT_CHUNKS)
            .filter_map(|(index, score)| {
                hits.get(index).map(|hit| QaContext {
                    index: 0,
                    id: hit.id.clone(),
                    source: hit.source.clone(),
                    chunk_path: hit.chunk_path.clone(),
                    text: hit.text.clone(),
                    rerank_score: score,
                })
            })
            .enumerate()
            .map(|(position, mut item)| {
                item.index = position + 1;
                item
            })
            .collect()
    };

    let grounded = !context.is_empty();
    // 取最近若干条消息作为对话历史，支持追问（「那它和积分的关系呢」）。
    let history = load_recent_history(&state, &user_id, QA_HISTORY_LIMIT);
    let user_prompt = build_qa_prompt(&content, knowledge_point.as_deref(), &context, &history);

    // 2) 调用本地模型生成答案。
    let (answer, _stats) = state
        .generator
        .generate(QA_SYSTEM_PROMPT, &user_prompt)
        .await
        .map_err(|error| AppError::upstream(error.to_string()))?;

    let citations: Vec<Value> = context
        .iter()
        .map(|item| {
            json!({
                "index": item.index,
                "id": item.id,
                "source": item.source,
                "chunkPath": item.chunk_path,
                "rerankScore": item.rerank_score,
                "text": item.text,
            })
        })
        .collect();
    let citations_json = serde_json::to_string(&citations).unwrap_or_else(|_| "[]".to_string());

    // 3) 落库：用户消息 + 助手回答（附引用），同一事务内提交。
    let (user_chat_id, assistant_chat_id, now) = persist_qa_pair(
        &state.db,
        &user_id,
        &content,
        &answer,
        knowledge_point.as_deref(),
        &citations_json,
    )?;

    tracing::info!(
        grounded,
        citations = citations.len(),
        answer_chars = answer.chars().count(),
        "ai chat replied"
    );

    Ok(Json(json!({
        "user": {
            "id": user_chat_id,
            "role": "user",
            "content": content,
            "knowledgePoint": knowledge_point,
            "citations": [],
            "createdAt": now,
        },
        "assistant": {
            "id": assistant_chat_id,
            "role": "assistant",
            "content": answer,
            "knowledgePoint": knowledge_point,
            "citations": citations,
            "createdAt": now,
        },
        "grounded": grounded,
    })))
}

/// `POST /api/ai/chat/stream` —— AI 答疑的 SSE 版：`citations` → `token`* → `done`；失败或超时为 `error`。
/// 与 `send_chat` 走同一套检索 / 重排 / 提示词 / 落库逻辑；前端断开时停止生成且不落库（不会留下半截回答）。
pub async fn send_chat_stream(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<SendChatRequest>,
) -> Result<Sse<impl Stream<Item = Result<Event, Infallible>> + Send + 'static>, AppError> {
    let content = request.content.trim().to_string();
    if content.is_empty() {
        return Err(AppError::bad_request("问题内容不能为空"));
    }
    let knowledge_point = request
        .knowledge_point
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let collection = retrieve::normalize_collection_id(request.collection_id.as_deref());

    let (tx, rx) = mpsc::channel::<Result<Event, Infallible>>(32);
    let persist = request.persist.unwrap_or(true);
    tokio::spawn(async move {
        run_chat_stream(state, user_id, content, knowledge_point, collection, persist, tx).await;
    });
    Ok(Sse::new(rx).keep_alive(KeepAlive::new()))
}

async fn emit_stream_event(
    tx: &mut mpsc::Sender<Result<Event, Infallible>>,
    name: &'static str,
    data: String,
) {
    let _ = tx.send(Ok(Event::default().event(name).data(data))).await;
}

async fn emit_stream_error(tx: &mut mpsc::Sender<Result<Event, Infallible>>, message: &str) {
    tracing::warn!(%message, "ai chat stream failed");
    emit_stream_event(tx, "error", json!({ "message": message }).to_string()).await;
}

async fn run_chat_stream(
    state: AppState,
    user_id: String,
    content: String,
    knowledge_point: Option<String>,
    collection: Option<String>,
    persist: bool,
    mut tx: mpsc::Sender<Result<Event, Infallible>>,
) {
    let started = Instant::now();

    // 1) 检索 + 重排（与 send_chat 相同口径）。
    let hits = match retrieve::run_retrieval(
        &state,
        &content,
        QA_RETRIEVE_CANDIDATES,
        collection.as_deref(),
    )
    .await
    {
        Ok(hits) => hits,
        Err(error) => {
            emit_stream_error(&mut tx, &format!("知识库检索失败：{}", app_error_message(error))).await;
            return;
        }
    };

    let context: Vec<QaContext> = if hits.is_empty() {
        Vec::new()
    } else {
        let documents: Vec<String> = hits.iter().map(|hit| hit.indexed_text()).collect();
        let ranked = match state.reranker.rerank(&content, &documents).await {
            Ok(ranked) => ranked,
            Err(error) => {
                emit_stream_error(&mut tx, &format!("知识库重排失败：{error:#}")).await;
                return;
            }
        };
        ranked
            .into_iter()
            .take(QA_CONTEXT_CHUNKS)
            .filter_map(|(index, score)| {
                hits.get(index).map(|hit| QaContext {
                    index: 0,
                    id: hit.id.clone(),
                    source: hit.source.clone(),
                    chunk_path: hit.chunk_path.clone(),
                    text: hit.text.clone(),
                    rerank_score: score,
                })
            })
            .enumerate()
            .map(|(position, mut item)| {
                item.index = position + 1;
                item
            })
            .collect()
    };

    let grounded = !context.is_empty();
    let citations: Vec<Value> = context
        .iter()
        .map(|item| {
            json!({
                "index": item.index,
                "id": item.id,
                "source": item.source,
                "chunkPath": item.chunk_path,
                "rerankScore": item.rerank_score,
                "text": item.text,
            })
        })
        .collect();
    let citations_json = serde_json::to_string(&citations).unwrap_or_else(|_| "[]".to_string());
    emit_stream_event(&mut tx, "citations", citations_json.clone()).await;

    let history = if persist {
        load_recent_history(&state, &user_id, QA_HISTORY_LIMIT)
    } else {
        Vec::new()
    };
    let user_prompt = build_qa_prompt(&content, knowledge_point.as_deref(), &context, &history);

    if tx.is_closed() {
        tracing::info!("ai chat stream client disconnected before generation");
        return;
    }

    // 2) 流式生成：逐 token 推送；断开 / 超时立即停止。
    let system_prompt = if persist { QA_SYSTEM_PROMPT } else { PAPER_SYSTEM_PROMPT };
    let mut tokens = match state.generator.stream_chat(system_prompt, &user_prompt).await {
        Ok(tokens) => tokens,
        Err(error) => {
            emit_stream_error(&mut tx, &format!("AI 生成失败：{error}")).await;
            return;
        }
    };

    let deadline = tokio::time::Instant::now() + Duration::from_secs(GENERATION_TIMEOUT_SECS);
    let mut answer = String::new();
    // 每 200ms 检查一次前端是否已断开，断开后立即停止生成且不落库。
    let close_watch = tx.clone();
    loop {
        if close_watch.is_closed() {
            tracing::info!(
                answer_chars = answer.chars().count(),
                "ai chat stream client disconnected, abort generation"
            );
            return;
        }
        let next = tokio::select! {
            _ = tokio::time::sleep(Duration::from_millis(200)) => continue,
            next = tokio::time::timeout_at(deadline, tokens.next()) => next,
        };
        match next {
            Err(_) => {
                emit_stream_error(&mut tx, "AI 生成超时，请稍后重试或缩短问题").await;
                return;
            }
            Ok(None) => break,
            Ok(Some(Err(error))) => {
                emit_stream_error(&mut tx, &format!("AI 生成失败：{error}")).await;
                return;
            }
            Ok(Some(Ok(ChatStreamEvent::Token(text)))) => {
                answer.push_str(&text);
                emit_stream_event(&mut tx, "token", json!({ "text": text }).to_string()).await;
            }
            Ok(Some(Ok(ChatStreamEvent::Done(_)))) => break,
        }
    }

    if answer.trim().is_empty() {
        emit_stream_error(&mut tx, "模型返回了空回答，请稍后重试").await;
        return;
    }

    // 3) 落库：用户消息 + 助手回答（附引用），与 send_chat 共用同一事务函数。
    let (user_chat_id, assistant_chat_id, now) = if persist {
        match persist_qa_pair(
            &state.db,
            &user_id,
            &content,
            &answer,
            knowledge_point.as_deref(),
            &citations_json,
        ) {
            Ok(ids) => ids,
            Err(error) => {
                tracing::error!(error = %error, "failed to persist streamed ai chat");
                emit_stream_error(&mut tx, "回答已生成但保存失败").await;
                return;
            }
        }
    } else {
        (db::new_id(), db::new_id(), db::now_iso())
    };

    tracing::info!(
        grounded,
        citations = citations.len(),
        answer_chars = answer.chars().count(),
        ms = started.elapsed().as_millis() as u64,
        "ai chat streamed reply completed"
    );

    emit_stream_event(
        &mut tx,
        "done",
        json!({
            "user": {
                "id": user_chat_id,
                "role": "user",
                "content": content,
                "knowledgePoint": knowledge_point,
                "citations": [],
                "createdAt": now,
            },
            "assistant": {
                "id": assistant_chat_id,
                "role": "assistant",
                "content": answer,
                "knowledgePoint": knowledge_point,
                "citations": citations,
                "createdAt": now,
            },
            "grounded": grounded,
        })
        .to_string(),
    )
    .await;
}

/// 在单个事务内同时写入问题与回答，任一条失败则整体回滚，避免只留下孤立的用户问题。
/// 返回 `(user_chat_id, assistant_chat_id, created_at)`。
fn persist_qa_pair(
    db: &db::Db,
    user_id: &str,
    content: &str,
    answer: &str,
    knowledge_point: Option<&str>,
    citations_json: &str,
) -> Result<(String, String, String), AppError> {
    let now = db::now_iso();
    let user_chat_id = db::new_id();
    let assistant_chat_id = db::new_id();
    db.with(|conn| {
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO ai_chats (id, user_id, role, content, knowledge_point, citations, created_at) VALUES (?1, ?2, 'user', ?3, ?4, NULL, ?5)",
            params![user_chat_id, user_id, content, knowledge_point, now],
        )?;
        tx.execute(
            "INSERT INTO ai_chats (id, user_id, role, content, knowledge_point, citations, created_at) VALUES (?1, ?2, 'assistant', ?3, ?4, ?5, ?6)",
            params![assistant_chat_id, user_id, answer, knowledge_point, citations_json, now],
        )?;
        tx.commit()?;
        Ok((user_chat_id.clone(), assistant_chat_id.clone(), now.clone()))
    })
}

/// 最近对话历史条数（user + assistant 合计）。
const QA_HISTORY_LIMIT: usize = 6;

fn load_recent_history(state: &AppState, user_id: &str, limit: usize) -> Vec<(String, String)> {
    let rows = state.db.with(|conn| {
        let mut stmt = conn.prepare(
            "SELECT role, content FROM ai_chats WHERE user_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![user_id, limit as i64], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    });
    let mut rows = rows.unwrap_or_default();
    rows.reverse();
    rows
}

fn build_qa_prompt(
    question: &str,
    knowledge_point: Option<&str>,
    context: &[QaContext],
    history: &[(String, String)],
) -> String {
    let mut prompt = String::new();
    if !history.is_empty() {
        prompt.push_str("【对话历史】（用于理解追问，仅供参考）\n");
        for (role, text) in history {
            let label = if role == "user" { "用户" } else { "助手" };
            let trimmed: String = text.chars().take(600).collect();
            prompt.push_str(&format!("{label}：{trimmed}\n"));
        }
        prompt.push('\n');
    }
    if let Some(point) = knowledge_point {
        prompt.push_str(&format!("【当前知识点】{point}\n\n"));
    }
    if context.is_empty() {
        prompt.push_str("【参考知识库】\n（本次未检索到相关资料）\n");
    } else {
        prompt.push_str("【参考知识库】\n");
        for item in context {
            prompt.push_str(&format!(
                "[{}] {} · {}\n{}\n\n",
                item.index, item.source, item.chunk_path, item.text
            ));
        }
    }
    prompt.push_str("【问题】\n");
    prompt.push_str(question);
    prompt
}

async fn chat_history(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<ChatHistoryQuery>,
) -> Result<Json<Value>, AppError> {
    let limit = query.limit.unwrap_or(60).clamp(1, 200);

    let mut items = state.db.with(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, role, content, knowledge_point, citations, created_at FROM ai_chats
             WHERE user_id = ?1 ORDER BY created_at DESC, rowid DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![user_id, limit], |row| {
                let citations_raw: Option<String> = row.get(4)?;
                let citations: Value = citations_raw
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or_else(|| json!([]));
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "role": row.get::<_, String>(1)?,
                    "content": row.get::<_, String>(2)?,
                    "knowledgePoint": row.get::<_, Option<String>>(3)?,
                    "citations": citations,
                    "createdAt": row.get::<_, String>(5)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })?;
    items.reverse();

    Ok(Json(json!({ "items": items })))
}

/// `DELETE /api/ai/chat/history` —— 清空当前登录用户的答疑历史（含前端上下文）。
async fn clear_chat_history(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    state.db.with(|conn| {
        conn.execute("DELETE FROM ai_chats WHERE user_id = ?1", params![user_id])
    })?;
    Ok(Json(json!({ "ok": true })))
}

// ---------------------------------------------------------------------------
// 学习诊断
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateDiagnosisRequest {
    pub plan_id: String,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub weak_points: Option<String>,
}

struct CheckinRow {
    date: String,
    status: String,
    study_duration: i64,
    weak_points: Option<String>,
    remark: Option<String>,
}

async fn create_diagnosis(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<CreateDiagnosisRequest>,
) -> Result<Json<Value>, AppError> {
    let start_filter = match request.start_date.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(value) => Some(normalize_date(value)?),
        None => None,
    };
    let end_filter = match request.end_date.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(value) => Some(normalize_date(value)?),
        None => None,
    };
    if let (Some(start), Some(end)) = (&start_filter, &end_filter) {
        if start > end {
            return Err(AppError::bad_request("结束日期不能早于开始日"));
        }
    }
    let focus_points = request
        .weak_points
        .as_deref()
        .map(parse_weak_points)
        .unwrap_or_default();

    struct PlanInfo {
        name: String,
        start_date: String,
        end_date: String,
        knowledge_tags: String,
    }

    let gathered = state.db.with(|conn| {
        let plan: Option<PlanInfo> = conn
            .query_row(
                "SELECT name, start_date, end_date, knowledge_tags FROM study_plans WHERE id = ?1 AND user_id = ?2 AND deleted_at IS NULL",
                params![request.plan_id, user_id],
                |row| {
                    Ok(PlanInfo {
                        name: row.get(0)?,
                        start_date: row.get(1)?,
                        end_date: row.get(2)?,
                        knowledge_tags: row.get(3)?,
                    })
                },
            )
            .optional()?;
        let Some(plan) = plan else {
            return Ok(None);
        };

        let checkins = fetch_checkins(conn, &user_id, &request.plan_id)?;
        let tasks = fetch_task_summary(conn, &user_id, &request.plan_id)?;
        Ok(Some((plan, checkins, tasks)))
    })?;

    let Some((plan, all_checkins, tasks)) = gathered else {
        return Err(AppError::not_found("计划不存在"));
    };

    let filtered: Vec<&CheckinRow> = all_checkins
        .iter()
        .filter(|checkin| {
            if let Some(start) = &start_filter {
                if &checkin.date < start {
                    return false;
                }
            }
            if let Some(end) = &end_filter {
                if &checkin.date > end {
                    return false;
                }
            }
            if !focus_points.is_empty() {
                let points = checkin
                    .weak_points
                    .as_deref()
                    .map(parse_weak_points)
                    .unwrap_or_default();
                return focus_points.iter().any(|focus| points.contains(focus));
            }
            true
        })
        .collect();

    let plan_duration = diff_days_inclusive(&plan.start_date, &plan.end_date).max(1);
    // 完成率的分母取「所选统计范围与计划周期的交集天数」：
    // 用户选择日期区间时不能仍拿整个计划天数作分母，否则按区间筛选后的完成率会失真。
    let scope_start = match &start_filter {
        Some(start) if start.as_str() > plan.start_date.as_str() => start.as_str(),
        _ => plan.start_date.as_str(),
    };
    let scope_end = match &end_filter {
        Some(end) if end.as_str() < plan.end_date.as_str() => end.as_str(),
        _ => plan.end_date.as_str(),
    };
    let scope_days = if scope_start <= scope_end {
        diff_days_inclusive(scope_start, scope_end).max(1)
    } else {
        1
    };
    let completed = filtered.iter().filter(|item| item.status == "completed").count();
    let completion_rate = completed as f64 / scope_days as f64 * 100.0;
    let avg_duration = if filtered.is_empty() {
        0.0
    } else {
        filtered.iter().map(|item| item.study_duration).sum::<i64>() as f64 / filtered.len() as f64
    };

    // 聚合薄弱点（来自打卡记录）
    let mut counter: std::collections::BTreeMap<String, i64> = std::collections::BTreeMap::new();
    for checkin in &filtered {
        if let Some(raw) = checkin.weak_points.as_deref() {
            for point in parse_weak_points(raw) {
                *counter.entry(point).or_insert(0) += 1;
            }
        }
    }
    let mut weak_points: Vec<(String, i64, i64)> = counter
        .into_iter()
        .map(|(name, frequency)| {
            let level = ((frequency + 2) / 3).clamp(1, 5);
            (name, frequency, level)
        })
        .collect();
    weak_points.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));

    let weak_points_json: Vec<Value> = weak_points
        .iter()
        .map(|(name, frequency, level)| json!({ "name": name, "frequency": frequency, "level": level }))
        .collect();

    let data = json!({
        "planName": plan.name,
        "planDuration": plan_duration,
        "scopeDays": scope_days,
        "totalCheckins": filtered.len(),
        "completedCheckins": completed,
        "completionRate": round1(completion_rate),
        "avgStudyDuration": avg_duration.round() as i64,
        "weakPoints": weak_points_json,
        "knowledgeTags": plan.knowledge_tags,
        "taskTotal": tasks.0,
        "taskCompleted": tasks.1,
        "range": {
            "startDate": start_filter,
            "endDate": end_filter,
            "focusWeakPoints": focus_points,
        }
    });

    let user_prompt = build_diagnosis_prompt(&plan.name, &plan.knowledge_tags, &data, &filtered, &tasks.2);

    let (content, _stats) = state
        .generator
        .generate(DIAGNOSIS_SYSTEM_PROMPT, &user_prompt)
        .await
        .map_err(|error| AppError::upstream(format!("AI 诊断生成失败：{error}")))?;

    let id = db::new_id();
    let now = db::now_iso();
    let title = format!("学习诊断 - {}", plan.name);
    let data_json = data.to_string();

    state.db.with(|conn| {
        conn.execute(
            "INSERT INTO ai_diagnoses (id, user_id, plan_id, title, content, data, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![id, user_id, request.plan_id, title, content, data_json, now],
        )?;
        crate::study::push_message_conn(
            conn,
            &user_id,
            "diagnosis",
            "学习诊断已完成",
            &format!("「{}」的学习诊断报告已生成，点击查看。", plan.name),
            Some(&id),
        )
    })?;

    tracing::info!(plan = %plan.name, checkins = filtered.len(), "ai diagnosis created");

    Ok(Json(json!({
        "id": id,
        "planId": request.plan_id,
        "title": title,
        "content": content,
        "data": data,
        "createdAt": now,
    })))
}

fn fetch_checkins(conn: &Connection, user_id: &str, plan_id: &str) -> rusqlite::Result<Vec<CheckinRow>> {
    let mut stmt = conn.prepare(
        "SELECT date, status, study_duration, weak_points, remark FROM checkin_records
         WHERE user_id = ?1 AND plan_id = ?2 AND deleted_at IS NULL ORDER BY date ASC",
    )?;
    let rows = stmt.query_map(params![user_id, plan_id], |row| {
        Ok(CheckinRow {
            date: row.get(0)?,
            status: row.get(1)?,
            study_duration: row.get(2)?,
            weak_points: row.get(3)?,
            remark: row.get(4)?,
        })
    })?;
    rows.collect()
}

/// 返回 (任务总数, 已完成数, 待办标题列表)。
fn fetch_task_summary(conn: &Connection, user_id: &str, plan_id: &str) -> rusqlite::Result<(i64, i64, Vec<String>)> {
    let total: i64 = conn.query_row(
        "SELECT COUNT(*) FROM plan_tasks WHERE user_id = ?1 AND plan_id = ?2 AND deleted_at IS NULL",
        params![user_id, plan_id],
        |row| row.get(0),
    )?;
    let completed: i64 = conn.query_row(
        "SELECT COUNT(*) FROM plan_tasks WHERE user_id = ?1 AND plan_id = ?2 AND deleted_at IS NULL AND completed = 1",
        params![user_id, plan_id],
        |row| row.get(0),
    )?;
    let mut stmt = conn.prepare(
        "SELECT title FROM plan_tasks WHERE user_id = ?1 AND plan_id = ?2 AND deleted_at IS NULL AND completed = 0 ORDER BY sort_order ASC, created_at DESC LIMIT 12",
    )?;
    let pending = stmt
        .query_map(params![user_id, plan_id], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((total, completed, pending))
}

fn build_diagnosis_prompt(
    plan_name: &str,
    knowledge_tags: &str,
    data: &Value,
    checkins: &[&CheckinRow],
    pending_tasks: &[String],
) -> String {
    let mut prompt = String::new();
    prompt.push_str(&format!("【学习计划】{plan_name}\n"));
    if !knowledge_tags.trim().is_empty() {
        prompt.push_str(&format!("【知识点范围】{knowledge_tags}\n"));
    }
    prompt.push_str("\n【统计数据】\n");
    prompt.push_str(&serde_json::to_string_pretty(data).unwrap_or_default());
    prompt.push_str("\n\n【打卡记录明细】\n");
    if checkins.is_empty() {
        prompt.push_str("（所选范围内没有打卡记录）\n");
    } else {
        for checkin in checkins.iter().take(60) {
            let points = checkin.weak_points.as_deref().unwrap_or("无");
            let remark = checkin.remark.as_deref().filter(|v| !v.is_empty()).unwrap_or("无");
            prompt.push_str(&format!(
                "- {} | 状态 {} | 时长 {} 分钟 | 薄弱点：{} | 备注：{}\n",
                checkin.date, checkin.status, checkin.study_duration, points, remark
            ));
        }
    }
    prompt.push_str("\n【未完成任务】\n");
    if pending_tasks.is_empty() {
        prompt.push_str("（无）\n");
    } else {
        for title in pending_tasks {
            prompt.push_str(&format!("- {title}\n"));
        }
    }
    prompt.push_str("\n请基于以上记录生成学习诊断报告。\n");
    prompt
}

async fn diagnosis_history(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let items = state.db.with(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, plan_id, title, content, data, created_at FROM ai_diagnoses
             WHERE user_id = ?1 AND deleted_at IS NULL ORDER BY created_at DESC LIMIT 50",
        )?;
        let rows = stmt
            .query_map(params![user_id], |row| {
                let data_raw: Option<String> = row.get(4)?;
                let data: Value = data_raw
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or(Value::Null);
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "planId": row.get::<_, String>(1)?,
                    "title": row.get::<_, String>(2)?,
                    "content": row.get::<_, String>(3)?,
                    "data": data,
                    "createdAt": row.get::<_, String>(5)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!({ "items": items })))
}

async fn diagnosis_detail(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let item = state.db.with(|conn| {
        conn.query_row(
            "SELECT id, plan_id, title, content, data, created_at FROM ai_diagnoses WHERE id = ?1 AND user_id = ?2 AND deleted_at IS NULL",
            params![id, user_id],
            |row| {
                let data_raw: Option<String> = row.get(4)?;
                let data: Value = data_raw
                    .as_deref()
                    .and_then(|raw| serde_json::from_str(raw).ok())
                    .unwrap_or(Value::Null);
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "planId": row.get::<_, String>(1)?,
                    "title": row.get::<_, String>(2)?,
                    "content": row.get::<_, String>(3)?,
                    "data": data,
                    "createdAt": row.get::<_, String>(5)?,
                }))
            },
        )
        .optional()
    })?;
    let item = item.ok_or_else(|| AppError::not_found("诊断报告不存在"))?;
    Ok(Json(item))
}

async fn delete_diagnosis(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let affected = state.db.with(|conn| {
        conn.execute(
            "UPDATE ai_diagnoses SET deleted_at = ?1 WHERE id = ?2 AND user_id = ?3 AND deleted_at IS NULL",
            params![db::now_iso(), id, user_id],
        )
    })?;
    if affected == 0 {
        return Err(AppError::not_found("诊断报告不存在"));
    }
    Ok(Json(json!({ "message": "删除成功" })))
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::test_state;

    #[test]
    fn persist_qa_pair_saves_both_roles_atomically() {
        let state = test_state();
        let (user_id, assistant_id, created_at) = persist_qa_pair(
            &state.db,
            "u1",
            "问题",
            "回答",
            Some("导数"),
            r#"[{"index":1}]"#,
        )
        .expect("persist pair");
        assert_ne!(user_id, assistant_id);
        assert!(!created_at.is_empty());

        let rows = state
            .db
            .with(|conn| {
                let mut stmt = conn.prepare(
                    "SELECT id, role, content, knowledge_point, citations FROM ai_chats WHERE user_id = 'u1' ORDER BY rowid",
                )?;
                let rows = stmt
                    .query_map([], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, String>(2)?,
                            row.get::<_, Option<String>>(3)?,
                            row.get::<_, Option<String>>(4)?,
                        ))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>();
                rows
            })
            .expect("query");
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].0.as_str(), rows[0].1.as_str()), (user_id.as_str(), "user"));
        assert_eq!(rows[0].2, "问题");
        assert_eq!(rows[0].4, None);
        assert_eq!((rows[1].0.as_str(), rows[1].1.as_str()), (assistant_id.as_str(), "assistant"));
        assert_eq!(rows[1].2, "回答");
        assert_eq!(rows[1].3.as_deref(), Some("导数"));
        assert_eq!(rows[1].4.as_deref(), Some(r#"[{"index":1}]"#));
    }

    #[test]
    fn persist_qa_pair_rolls_back_question_when_answer_insert_fails() {
        let state = test_state();
        state
            .db
            .with(|conn| {
                conn.execute_batch(
                    "CREATE TRIGGER fail_assistant BEFORE INSERT ON ai_chats
                     WHEN NEW.role = 'assistant'
                     BEGIN SELECT RAISE(ABORT, 'simulated assistant insert failure'); END;",
                )
            })
            .expect("create trigger");

        let err = persist_qa_pair(&state.db, "u1", "问题", "回答", None, "[]")
            .expect_err("second insert must fail");
        assert!(matches!(err, AppError::Internal(_)));

        let count: i64 = state
            .db
            .with(|conn| conn.query_row("SELECT COUNT(*) FROM ai_chats", [], |row| row.get(0)))
            .expect("count");
        assert_eq!(count, 0, "回答写入失败时问题不得单独留库");
    }

    #[tokio::test]
    async fn clear_chat_history_only_deletes_current_user() {
        let state = test_state();
        state
            .db
            .with(|conn| {
                conn.execute_batch(
                    "INSERT INTO ai_chats (id, user_id, role, content, created_at) VALUES
                     ('c1', 'u1', 'user', 'q1', '2026-01-01T00:00:00Z'),
                     ('c2', 'u1', 'assistant', 'a1', '2026-01-01T00:00:00Z'),
                     ('c3', 'u2', 'user', 'q2', '2026-01-01T00:00:00Z');",
                )
            })
            .expect("seed chat history");

        let response = clear_chat_history(
            AuthUser {
                id: "u1".to_string(),
                username: "alice".to_string(),
                nickname: "Alice".to_string(),
            },
            State(state.clone()),
        )
        .await
        .expect("clear history");
        assert_eq!(response.0, json!({ "ok": true }));

        let remaining: Vec<String> = state
            .db
            .with(|conn| {
                let mut stmt = conn.prepare("SELECT id FROM ai_chats ORDER BY id")?;
                let rows = stmt
                    .query_map([], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>();
                rows
            })
            .expect("query remaining");
        assert_eq!(remaining, vec!["c3".to_string()]);
    }
}
