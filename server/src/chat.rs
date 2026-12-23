//! 对话页会话的服务端持久化（`/api/chat/sessions`）：把前端 Session 整包 JSON 存到 SQLite，
//! 登录后跨设备 / 重装不丢，离线时前端仍只用本地 store。

use axum::{
    extract::{DefaultBodyLimit, Path, Query, State},
    handler::Handler,
    routing::{get, put},
    Json, Router,
};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{auth::AuthUser, db, error::AppError, state::AppState};

/// 单个会话 JSON 的体积上限（字符数）：防止异常数据撑爆 SQLite。
const MAX_SESSION_DATA_CHARS: usize = 4 * 1024 * 1024;
/// 仅为会话写入路由放宽请求体上限：高于业务层 4 MiB 上限，使超限返回清晰的业务错误，
/// 而不是被 Axum 默认 2 MiB 上限直接以 413 拒绝；其他路由仍保持默认限制。
const MAX_SESSION_BODY_BYTES: usize = 8 * 1024 * 1024;
const MAX_TITLE_CHARS: usize = 200;
const LIST_LIMIT: i64 = 200;
const MAX_LIST_LIMIT: i64 = 1000;

#[derive(Debug, Deserialize)]
pub struct ListSessionsQuery {
    /// 分页游标：`"{updated_at}:{id}"`（上一页最后一条）。
    pub cursor: Option<String>,
    pub limit: Option<i64>,
}

fn parse_cursor(cursor: &str) -> Result<(i64, String), AppError> {
    let (updated_at, id) = cursor
        .split_once(':')
        .ok_or_else(|| AppError::bad_request("cursor 格式无效"))?;
    let updated_at = updated_at
        .parse::<i64>()
        .map_err(|_| AppError::bad_request("cursor 格式无效"))?;
    if id.is_empty() {
        return Err(AppError::bad_request("cursor 格式无效"));
    }
    Ok((updated_at, id.to_string()))
}

fn session_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<(i64, String, Value)> {
    let id: String = row.get(0)?;
    let updated_at: i64 = row.get(3)?;
    let value = json!({
        "id": id.clone(),
        "title": row.get::<_, String>(1)?,
        "pinned": row.get::<_, i64>(2)? != 0,
        "updatedAt": updated_at,
        "data": row.get::<_, String>(4)?,
    });
    Ok((updated_at, id, value))
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/chat/sessions", get(list_sessions))
        .route(
            "/api/chat/sessions/{id}",
            put(upsert_session.layer(DefaultBodyLimit::max(MAX_SESSION_BODY_BYTES)))
                .delete(delete_session),
        )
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
    Query(query): Query<ListSessionsQuery>,
) -> Result<Json<Value>, AppError> {
    let limit = query.limit.unwrap_or(LIST_LIMIT).clamp(1, MAX_LIST_LIMIT);
    let cursor = match query
        .cursor
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => Some(parse_cursor(raw)?),
        None => None,
    };

    let (items, next_cursor) = state
        .db
        .with_read_conn(|conn| {
            let fetch_limit = limit + 1;
            let mut rows: Vec<(i64, String, Value)> = Vec::new();
            match &cursor {
                Some((cursor_updated_at, cursor_id)) => {
                    let mut stmt = conn.prepare(
                        "SELECT id, title, pinned, updated_at, data FROM chat_sessions
                         WHERE user_id = ?1
                           AND (updated_at < ?2 OR (updated_at = ?2 AND id < ?3))
                         ORDER BY updated_at DESC, id DESC LIMIT ?4",
                    )?;
                    let mapped = stmt.query_map(
                        params![user_id, cursor_updated_at, cursor_id, fetch_limit],
                        session_row,
                    )?;
                    for row in mapped {
                        rows.push(row?);
                    }
                }
                None => {
                    let mut stmt = conn.prepare(
                        "SELECT id, title, pinned, updated_at, data FROM chat_sessions
                         WHERE user_id = ?1 ORDER BY updated_at DESC, id DESC LIMIT ?2",
                    )?;
                    let mapped = stmt.query_map(params![user_id, fetch_limit], session_row)?;
                    for row in mapped {
                        rows.push(row?);
                    }
                }
            }
            let has_more = rows.len() as i64 > limit;
            if has_more {
                rows.truncate(limit as usize);
            }
            let next_cursor = if has_more {
                rows.last()
                    .map(|(updated_at, id, _)| format!("{updated_at}:{id}"))
            } else {
                None
            };
            let items: Vec<Value> = rows.into_iter().map(|(_, _, value)| value).collect();
            Ok((items, next_cursor))
        })
        .map_err(AppError::internal)?;

    Ok(Json(json!({ "items": items, "nextCursor": next_cursor })))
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
        return Err(AppError::bad_request("会话数据过大（上限 4 MiB）"));
    }
    let title: String = request.title.trim().chars().take(MAX_TITLE_CHARS).collect();
    let pinned = if request.pinned { 1_i64 } else { 0_i64 };

    state.db.with(|conn| {
        conn.execute(
            "INSERT INTO chat_sessions (id, user_id, title, pinned, updated_at, data)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(user_id, id) DO UPDATE SET
                title = excluded.title,
                pinned = excluded.pinned,
                updated_at = excluded.updated_at,
                data = excluded.data",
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

        let Json(list) = list_sessions(
            auth.clone(),
            State(state.clone()),
            Query(ListSessionsQuery {
                cursor: None,
                limit: None,
            }),
        )
        .await
        .expect("list");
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
        let Json(other_list) = list_sessions(
            other.clone(),
            State(state.clone()),
            Query(ListSessionsQuery {
                cursor: None,
                limit: None,
            }),
        )
        .await
        .expect("other list");
        assert!(other_list["items"].as_array().unwrap().is_empty());
        delete_session(other, State(state.clone()), Path("s1".into())).await.expect("other delete");
        assert!(session_exists(&state.db, &auth.id, "s1"));

        delete_session(auth.clone(), State(state.clone()), Path("s1".into())).await.expect("delete");
        assert!(!session_exists(&state.db, &auth.id, "s1"));
        // 重复删除幂等
        delete_session(auth.clone(), State(state.clone()), Path("s1".into())).await.expect("idempotent");
    }

    #[tokio::test]
    async fn list_sessions_paginates_with_cursor() {
        let state = test_state();
        let auth = test_auth_user();
        for (id, updated_at) in [("s1", 100), ("s2", 200), ("s3", 200), ("s4", 300)] {
            upsert_session(
                auth.clone(),
                State(state.clone()),
                Path(id.into()),
                Json(body(id, updated_at)),
            )
            .await
            .expect("upsert");
        }

        // 排序：updated_at DESC, id DESC → s4(300), s3(200), s2(200), s1(100)
        let Json(first) = list_sessions(
            auth.clone(),
            State(state.clone()),
            Query(ListSessionsQuery {
                cursor: None,
                limit: Some(2),
            }),
        )
        .await
        .expect("first page");
        let ids: Vec<&str> = first["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["s4", "s3"]);
        let cursor = first["nextCursor"].as_str().expect("nextCursor").to_string();
        assert_eq!(cursor, "200:s3");

        let Json(second) = list_sessions(
            auth.clone(),
            State(state.clone()),
            Query(ListSessionsQuery {
                cursor: Some(cursor),
                limit: Some(2),
            }),
        )
        .await
        .expect("second page");
        let ids: Vec<&str> = second["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap())
            .collect();
        assert_eq!(ids, vec!["s2", "s1"]);
        assert!(second["nextCursor"].is_null(), "最后一页 nextCursor 应为 null");

        // 不传参数：默认第一页，nextCursor 为 null
        let Json(all) = list_sessions(
            auth.clone(),
            State(state.clone()),
            Query(ListSessionsQuery {
                cursor: None,
                limit: None,
            }),
        )
        .await
        .expect("default list");
        assert_eq!(all["items"].as_array().unwrap().len(), 4);
        assert!(all["nextCursor"].is_null());

        let err = list_sessions(
            auth.clone(),
            State(state.clone()),
            Query(ListSessionsQuery {
                cursor: Some("bad".into()),
                limit: None,
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)));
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

    #[tokio::test]
    async fn put_session_allows_body_over_2mib_and_reports_business_limit() {
        use axum::http::{header, StatusCode};

        let state = test_state();
        state
            .db
            .with(|conn| {
                conn.execute_batch(
                    "INSERT INTO users (id, username, password_hash, nickname, created_at, updated_at)
                     VALUES ('test-user', 'tester', 'hash', 'tester', '2026-01-01', '2026-01-01');
                     INSERT INTO sessions (token, user_id, expires_at, created_at)
                     VALUES ('test-token', 'test-user', '2099-01-01', '2026-01-01');",
                )
            })
            .expect("seed auth");

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().unwrap();
        let app = router().with_state(state);
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = reqwest::Client::new();
        let url = format!("http://{addr}/api/chat/sessions/s1");

        // 超过 Axum 默认 2 MiB、但仍在 8 MiB 请求体上限内：应进入业务层并返回清晰的 400。
        let oversized = serde_json::json!({
            "title": "x",
            "pinned": false,
            "updatedAt": 1,
            "data": "a".repeat(MAX_SESSION_DATA_CHARS + 1),
        })
        .to_string();
        let response = client
            .put(&url)
            .header(header::AUTHORIZATION, "Bearer test-token")
            .header(header::CONTENT_TYPE, "application/json")
            .body(oversized)
            .send()
            .await
            .expect("send >2MiB payload");
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let body: Value = response.json().await.expect("json body");
        assert!(
            body["error"].as_str().unwrap_or_default().contains("会话数据过大"),
            "应返回业务层大小错误：{body}"
        );

        // 超过 8 MiB 请求体上限：仍由 Axum 拒绝，避免超大请求耗尽内存。
        let huge = serde_json::json!({
            "title": "x",
            "pinned": false,
            "updatedAt": 1,
            "data": "a".repeat(MAX_SESSION_BODY_BYTES),
        })
        .to_string();
        let response = client
            .put(&url)
            .header(header::AUTHORIZATION, "Bearer test-token")
            .header(header::CONTENT_TYPE, "application/json")
            .body(huge)
            .send()
            .await
            .expect("send >8MiB payload");
        assert_eq!(response.status(), StatusCode::PAYLOAD_TOO_LARGE);

        server.abort();
    }
}