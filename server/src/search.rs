//! 跨模块全局搜索（GET /api/search?q=）：知识库文档、错题、复习、学习计划与任务、消息、对话会话。

use axum::{
    extract::{Query, State},
    routing::get,
    Json, Router,
};
use rusqlite::params;
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{auth::AuthUser, error::AppError, state::AppState};

const LIMIT_PER_KIND: i64 = 6;

pub fn router() -> Router<AppState> {
    Router::new().route("/api/search", get(search))
}

#[derive(Debug, Deserialize)]
pub struct SearchQuery {
    pub q: Option<String>,
}

fn like_pattern(keyword: &str) -> String {
    let escaped = keyword
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_");
    format!("%{escaped}%")
}

fn snippet(text: &str, keyword: &str, radius: usize) -> String {
    let chars: Vec<char> = text.chars().collect();
    let lower: Vec<char> = text.to_lowercase().chars().collect();
    let needle: Vec<char> = keyword.to_lowercase().chars().collect();
    let pos = if needle.is_empty() || chars.len() != lower.len() {
        0
    } else {
        lower
            .windows(needle.len())
            .position(|window| window == needle.as_slice())
            .unwrap_or(0)
    };
    let start = pos.saturating_sub(radius);
    let end = (pos + needle.len() + radius).min(chars.len());
    let mut out = String::new();
    if start > 0 {
        out.push('…');
    }
    out.extend(&chars[start..end]);
    if end < chars.len() {
        out.push('…');
    }
    out.replace('\n', " ")
}

async fn search(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<SearchQuery>,
) -> Result<Json<Value>, AppError> {
    let keyword = query.q.unwrap_or_default().trim().to_string();
    if keyword.is_empty() {
        return Ok(Json(json!({ "keyword": "", "items": [] })));
    }
    let keyword_for_db = keyword.clone();
    let items: Vec<Value> = state
        .db
        .with_read_conn(|conn| {
            let pattern = like_pattern(&keyword_for_db);
            let mut items: Vec<Value> = Vec::new();

            // 知识库文档：标题匹配 + 切片内容匹配（按文档 id 去重）
            let mut stmt = conn.prepare(
                "SELECT id, collection_id, source FROM documents WHERE source LIKE ?1 ESCAPE '\\'
                 ORDER BY indexed_at DESC LIMIT ?2",
            )?;
            let docs: Vec<(String, String, String)> = stmt
                .query_map(params![pattern, LIMIT_PER_KIND], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut seen_docs: std::collections::HashSet<String> = std::collections::HashSet::new();
            for (doc_id, collection_id, source) in docs {
                seen_docs.insert(doc_id.clone());
                items.push(json!({
                    "kind": "document",
                    "id": doc_id,
                    "collectionId": collection_id,
                    "title": source,
                    "snippet": "知识库文档",
                    "route": "/documents",
                }));
            }
            let mut stmt = conn.prepare(
                "SELECT d.id, d.collection_id, d.source, c.text FROM chunks c
                 JOIN documents d ON d.id = c.document_id
                 WHERE c.text LIKE ?1 ESCAPE '\\' LIMIT 40",
            )?;
            let chunk_hits: Vec<(String, String, String, String)> = stmt
                .query_map(params![pattern], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let mut content_docs = 0;
            for (doc_id, collection_id, source, text) in chunk_hits {
                if content_docs >= LIMIT_PER_KIND || !seen_docs.insert(doc_id.clone()) {
                    continue;
                }
                items.push(json!({
                    "kind": "document",
                    "id": doc_id,
                    "collectionId": collection_id,
                    "title": source,
                    "snippet": snippet(&text, &keyword, 36),
                    "route": "/documents",
                }));
                content_docs += 1;
            }

        // 错题
        let mut stmt = conn.prepare(
            "SELECT id, title, content FROM mistake_records
             WHERE user_id = ?1 AND deleted_at IS NULL
               AND (title LIKE ?2 ESCAPE '\\' OR content LIKE ?2 ESCAPE '\\')
             ORDER BY updated_at DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![user_id, pattern, LIMIT_PER_KIND], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, title, content) in rows {
            items.push(json!({
                "kind": "mistake",
                "id": id,
                "title": title,
                "snippet": snippet(&content, &keyword, 36),
                "route": "/mistakes",
            }));
        }

        // 复习
        let mut stmt = conn.prepare(
            "SELECT id, title, content FROM review_records
             WHERE user_id = ?1 AND deleted_at IS NULL
               AND (title LIKE ?2 ESCAPE '\\' OR content LIKE ?2 ESCAPE '\\')
             ORDER BY updated_at DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![user_id, pattern, LIMIT_PER_KIND], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, title, content) in rows {
            items.push(json!({
                "kind": "review",
                "id": id,
                "title": title,
                "snippet": snippet(&content, &keyword, 36),
                "route": "/review",
            }));
        }

        // 学习计划 / 任务
        let mut stmt = conn.prepare(
            "SELECT id, name, knowledge_tags, daily_tasks FROM study_plans
             WHERE user_id = ?1 AND deleted_at IS NULL
               AND (name LIKE ?2 ESCAPE '\\' OR knowledge_tags LIKE ?2 ESCAPE '\\' OR daily_tasks LIKE ?2 ESCAPE '\\')
             ORDER BY updated_at DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![user_id, pattern, LIMIT_PER_KIND], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, name, tags, daily_tasks) in rows {
            let extra = if tags.is_empty() { daily_tasks } else { tags };
            items.push(json!({
                "kind": "plan",
                "id": id,
                "title": name,
                "snippet": if extra.is_empty() { "学习计划".to_string() } else { snippet(&extra, &keyword, 36) },
                "route": "/plans",
            }));
        }
        let mut stmt = conn.prepare(
            "SELECT id, title, COALESCE(description, '') FROM plan_tasks
             WHERE user_id = ?1 AND deleted_at IS NULL
               AND (title LIKE ?2 ESCAPE '\\' OR description LIKE ?2 ESCAPE '\\')
             ORDER BY updated_at DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![user_id, pattern, LIMIT_PER_KIND], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, title, description) in rows {
            items.push(json!({
                "kind": "task",
                "id": id,
                "title": title,
                "snippet": if description.is_empty() { "学习任务".to_string() } else { snippet(&description, &keyword, 36) },
                "route": "/plans",
            }));
        }

        // 消息
        let mut stmt = conn.prepare(
            "SELECT id, title, content FROM messages
             WHERE user_id = ?1 AND deleted_at IS NULL
               AND (title LIKE ?2 ESCAPE '\\' OR content LIKE ?2 ESCAPE '\\')
             ORDER BY created_at DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![user_id, pattern, LIMIT_PER_KIND], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, title, content) in rows {
            items.push(json!({
                "kind": "message",
                "id": id,
                "title": title,
                "snippet": snippet(&content, &keyword, 36),
                "route": "/messages",
            }));
        }

        // 对话会话（标题匹配；点击后打开会话抽屉）
        let mut stmt = conn.prepare(
            "SELECT id, title FROM chat_sessions
             WHERE user_id = ?1 AND title LIKE ?2 ESCAPE '\\'
             ORDER BY updated_at DESC LIMIT ?3",
        )?;
        let rows = stmt
            .query_map(params![user_id, pattern, LIMIT_PER_KIND], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (id, title) in rows {
            items.push(json!({
                "kind": "chat",
                "id": id,
                "title": title,
                "snippet": "对话会话",
                "route": "/",
            }));
        }

            Ok::<Vec<Value>, rusqlite::Error>(items)
        })
        .map_err(AppError::internal)?;

    Ok(Json(json!({ "keyword": keyword, "items": items })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn like_and_snippet_helpers() {
        assert_eq!(like_pattern("50%_a"), "%50\\%\\_a%");
        let text = "一二三四五六泰勒展开七八九十";
        let out = snippet(text, "泰勒", 2);
        assert!(out.contains("泰勒"));
        assert!(out.starts_with('…'));
    }

    #[tokio::test]
    async fn empty_keyword_returns_no_items() {
        let state = crate::test_util::test_state();
        let auth = crate::test_util::test_auth_user();
        let Json(body) = search(
            auth,
            State(state),
            Query(SearchQuery { q: Some("  ".into()) }),
        )
        .await
        .expect("search");
        assert_eq!(body["items"].as_array().unwrap().len(), 0);
    }
}