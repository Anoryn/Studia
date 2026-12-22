//! 对话页会话的服务端持久化（`/api/chat/sessions`）：把前端 Session 整包 JSON 存到 SQLite，
//! 登录后跨设备 / 重装不丢，离线时前端仍只用本地 store。

use axum::{
    extract::{Path, State},
    routing::{get, put},
    Json, Router,
};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{auth::AuthUser, db, error::AppError, state::AppState};

/// 单个会话 JSON 的体积上限（字符数）：防止异常数据撑爆 SQLite。
const MAX_SESSION_DATA_CHARS: usize = 4 * 1024 * 1024;
const MAX_TITLE_CHARS: usize = 200;
const LIST_LIMIT: i64 = 200;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/chat/sessions", get(list_sessions))
        .route("/api/chat/sessions/{id}", put(upsert_session).delete(delete_session))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpsertSessionRequest {
    pub title: String,
    pub pinned: bool,
    pub updated_at: i64,
    /// 前端 Session 的 JSON 字符串（整包保存，服务端不解析内部结构）。
    pub data: String,
}

async fn list_sessions(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let items = state.db.with(|conn| {
        let mut stmt = conn.prepare(
            "SELECT id, title, pinned, updated_at, data FROM chat_sessions
             WHERE user_id = ?1 ORDER BY updated_at DESC LIMIT ?2",
        )?;
        let rows = stmt
            .query_map(params![user_id, LIST_LIMIT], |row| {
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "title": row.get::<_, String>(1)?,
                    "pinned": row.get::<_, i64>(2)? != 0,
                    "updatedAt": row.get::<_, i64>(3)?,
                    "data": row.get::<_, String>(4)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!({ "items": items })))
}

async fn upsert_session(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpsertSessionRequest>,
) -> Result<Json<Value>, AppError> {
    let id = id.trim().to_string();
    if id.is_empty() || id.len() > 128 {
        return Err(AppError::bad_request("会话 id 无效"));
    }
    if request.data.len() > MAX_SESSION_DATA_CHARS {
        return Err(AppError::bad_request("会话数据过大"));
    }
    let title: String = request.title.trim().chars().take(MAX_TITLE_CHARS).collect();
    let pinned = if request.pinned { 1_i64 } else { 0_i64 };

    state.db.with(|conn| {
        conn.execute(
            "INSERT INTO chat_sessions (id, user_id, title, pinned, updated_at, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(id) DO UPDATE SET
                title = excluded.title,
                pinned = excluded.pinned,
                updated_at = excluded.updated_at,
                data = excluded.data
             WHERE excluded.user_id = chat_sessions.user_id",
            params![id, user_id, title, pinned, request.updated_at, request.data],
        )
    })?;
    Ok(Json(json!({ "id": id, "message": "已保存" })))
}

async fn delete_session(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let affected = state.db.with(|conn| {
        conn.execute(
            "DELETE FROM chat_sessions WHERE id = ?1 AND user_id = ?2",
            params![id, user_id],
        )
    })?;
    if affected == 0 {
        // 幂等：重复删除不报错（前端同步队列可能重试）。
        return Ok(Json(json!({ "message": "会话不存在或已删除" })));
    }
    Ok(Json(json!({ "message": "已删除" })))
}

#[allow(dead_code)]
fn session_exists(db: &db::Db, user_id: &str, id: &str) -> bool {
    db.with(|conn| {
        conn.query_row(
            "SELECT 1 FROM chat_sessions WHERE id = ?1 AND user_id = ?2",
            params![id, user_id],
            |row| row.get::<_, i64>(0),
        )
        .optional()
        .map(|value| value.is_some())
    })
    .unwrap_or(false)
}

#[cfg(test)]
#[allow(unused_must_use)]
mod tests {
    use super::*;
    use crate::test_util::{test_auth_user, test_state};
    use axum::extract::{Path, State};

    fn body(title: &str, updated_at: i64) -> UpsertSessionRequest {
        UpsertSessionRequest {
            title: title.to_string(),
            pinned: false,
            updated_at,
            data: r#"{"id":"s1","messages":[]}"#.to_string(),
        }
    }

    #[tokio::test]
    async fn upsert_list_delete_are_scoped_to_owner() {
        let state = test_state();
        let auth = test_auth_user();

        upsert_session(auth.clone(), State(state.clone()), Path("s1".into()), Json(body("第一次", 100)))
            .await
            .expect("upsert");
        upsert_session(auth.clone(), State(state.clone()), Path("s1".into()), Json(body("改名后", 200)))
            .await
            .expect("upsert again");

        let Json(list) = list_sessions(auth.clone(), State(state.clone())).await.expect("list");
        let items = list["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "同一 id 应 upsert 而不是新增");
        assert_eq!(items[0]["title"], "改名后");
        assert_eq!(items[0]["updatedAt"], 200);

        // 其他用户看不到、也删不掉
        let other = AuthUser {
            id: "another-user".to_string(),
            username: "other".to_string(),
            nickname: "other".to_string(),
        };
        let Json(other_list) = list_sessions(other.clone(), State(state.clone())).await.expect("other list");
        assert!(other_list["items"].as_array().unwrap().is_empty());
        delete_session(other, State(state.clone()), Path("s1".into())).await.expect("other delete");
        assert!(session_exists(&state.db, &auth.id, "s1"));

        delete_session(auth.clone(), State(state.clone()), Path("s1".into())).await.expect("delete");
        assert!(!session_exists(&state.db, &auth.id, "s1"));
        // 重复删除幂等
        delete_session(auth.clone(), State(state.clone()), Path("s1".into())).await.expect("idempotent");
    }

    #[tokio::test]
    async fn rejects_oversized_payload_and_blank_id() {
        let state = test_state();
        let auth = test_auth_user();
        let mut huge = body("x", 1);
        huge.data = "a".repeat(MAX_SESSION_DATA_CHARS + 1);
        let err = upsert_session(auth.clone(), State(state.clone()), Path("s1".into()), Json(huge))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)));
        let err = upsert_session(auth, State(state.clone()), Path("  ".into()), Json(body("x", 1)))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)));
    }
}