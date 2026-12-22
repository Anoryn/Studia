//! 错题本 CRUD 接口（/api/mistake/*）。

use axum::{
    extract::{Path, Query, State},
    routing::{delete, get, post, put},
    Json, Router,
};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    auth::AuthUser,
    db::{self, Db},
    error::AppError,
    state::AppState,
};

pub const MISTAKE_STATUSES: [&str; 3] = ["open", "resolved", "ignored"];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/mistake/create", post(create_mistake))
        .route("/api/mistake/list", get(list_mistakes))
        .route("/api/mistake/detail/{id}", get(mistake_detail))
        .route("/api/mistake/update/{id}", put(update_mistake))
        .route("/api/mistake/status/{id}", put(update_mistake_status))
        .route("/api/mistake/delete/{id}", delete(delete_mistake))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateMistakeRequest {
    pub title: String,
    pub content: String,
    pub answer: Option<String>,
    pub analysis: Option<String>,
    pub tags: Option<String>,
    pub plan_id: Option<String>,
    pub weak_point_name: Option<String>,
    /// 初始状态：缺省 `open`，否则必须是 open / resolved / ignored。
    pub status: Option<String>,
    /// 创建时间（CSV 导入等场景保留原始日期）：缺省为当前时间。
    pub created_at: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateMistakeRequest {
    pub title: Option<String>,
    pub content: Option<String>,
    pub answer: Option<String>,
    pub analysis: Option<String>,
    pub tags: Option<String>,
    pub plan_id: Option<String>,
    pub weak_point_name: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StatusRequest {
    pub status: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MistakeListQuery {
    pub status: Option<String>,
    pub keyword: Option<String>,
    pub plan_id: Option<String>,
}

const MISTAKE_SELECT: &str = "SELECT id, plan_id, weak_point_name, title, content, answer, analysis, tags, status, created_at, updated_at FROM mistake_records";

fn mistake_row_to_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": row.get::<_, String>(0)?,
        "planId": row.get::<_, Option<String>>(1)?,
        "weakPointName": row.get::<_, Option<String>>(2)?,
        "title": row.get::<_, String>(3)?,
        "content": row.get::<_, String>(4)?,
        "answer": row.get::<_, Option<String>>(5)?,
        "analysis": row.get::<_, Option<String>>(6)?,
        "tags": row.get::<_, Option<String>>(7)?,
        "status": row.get::<_, String>(8)?,
        "createdAt": row.get::<_, String>(9)?,
        "updatedAt": row.get::<_, String>(10)?,
    }))
}

fn fetch_mistake(db: &Db, user_id: &str, id: &str) -> Result<Option<Value>, AppError> {
    db.with_read_conn(|conn| {
        conn.query_row(
            &format!("{MISTAKE_SELECT} WHERE id = ?1 AND user_id = ?2 AND deleted_at IS NULL"),
            params![id, user_id],
            mistake_row_to_json,
        )
        .optional()
    })
    .map_err(AppError::internal)
}

fn clean_optional(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

async fn create_mistake(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<CreateMistakeRequest>,
) -> Result<Json<Value>, AppError> {
    let title = request.title.trim().to_string();
    let content = request.content.trim().to_string();
    if title.is_empty() {
        return Err(AppError::bad_request("错题标题不能为空"));
    }
    if content.is_empty() {
        return Err(AppError::bad_request("题目内容不能为空"));
    }

    let status = match request.status.as_deref().map(str::trim) {
        None | Some("") => "open".to_string(),
        Some(value) if MISTAKE_STATUSES.contains(&value) => value.to_string(),
        Some(_) => {
            return Err(AppError::bad_request(
                "status 必须是 open / resolved / ignored 之一",
            ))
        }
    };
    let now = db::now_iso();
    let created_at = match request
        .created_at
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
    {
        Some(raw) => {
            let date = db::normalize_date(raw)?;
            format!("{date}T12:00:00.000+08:00")
        }
        None => now.clone(),
    };

    let id = db::new_id();
    state.db.with(|conn| {
        conn.execute(
            "INSERT INTO mistake_records (id, user_id, plan_id, weak_point_name, title, content, answer, analysis, tags, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                id,
                user_id,
                clean_optional(&request.plan_id),
                clean_optional(&request.weak_point_name),
                title,
                content,
                clean_optional(&request.answer),
                clean_optional(&request.analysis),
                clean_optional(&request.tags),
                status,
                created_at,
                now
            ],
        )
    })?;

    let item = fetch_mistake(&state.db, &user_id, &id)?.ok_or_else(|| AppError::internal(anyhow::anyhow!("mistake vanished after insert")))?;
    Ok(Json(item))
}

async fn list_mistakes(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<MistakeListQuery>,
) -> Result<Json<Value>, AppError> {
    let status = query.status.unwrap_or_else(|| "all".to_string());
    let keyword = query.keyword.map(|k| k.trim().to_lowercase()).filter(|k| !k.is_empty());
    let plan_id = query.plan_id.map(|p| p.trim().to_string()).filter(|p| !p.is_empty());

    let items = state
        .db
        .with_read_conn(|conn| {
            let mut stmt = conn.prepare(&format!(
                "{MISTAKE_SELECT} WHERE user_id = ?1 AND deleted_at IS NULL
             AND (?2 = 'all' OR status = ?2)
             AND (?3 IS NULL OR plan_id = ?3)
             ORDER BY CASE status WHEN 'open' THEN 0 WHEN 'resolved' THEN 1 ELSE 2 END, created_at DESC"
            ))?;
            let rows = stmt
                .query_map(params![user_id, status, plan_id], mistake_row_to_json)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .map_err(AppError::internal)?;

    let items: Vec<Value> = match keyword {
        Some(kw) => items
            .into_iter()
            .filter(|item| {
                ["title", "content", "tags", "weakPointName", "analysis"]
                    .iter()
                    .filter_map(|key| item.get(*key).and_then(Value::as_str))
                    .any(|text| text.to_lowercase().contains(&kw))
            })
            .collect(),
        None => items,
    };

    Ok(Json(json!({ "items": items })))
}

async fn mistake_detail(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let item = fetch_mistake(&state.db, &user_id, &id)?.ok_or_else(|| AppError::not_found("错题不存在"))?;
    Ok(Json(item))
}

async fn update_mistake(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateMistakeRequest>,
) -> Result<Json<Value>, AppError> {
    let existing = fetch_mistake(&state.db, &user_id, &id)?.ok_or_else(|| AppError::not_found("错题不存在"))?;

    let title = request
        .title
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| existing["title"].as_str().unwrap_or_default().to_string());
    let content = request
        .content
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| existing["content"].as_str().unwrap_or_default().to_string());
    let pick = |value: &Option<String>, key: &str| -> Option<String> {
        match value {
            Some(v) => clean_optional(&Some(v.clone())),
            None => existing.get(key).and_then(Value::as_str).map(str::to_string),
        }
    };
    let answer = pick(&request.answer, "answer");
    let analysis = pick(&request.analysis, "analysis");
    let tags = pick(&request.tags, "tags");
    let plan_id = pick(&request.plan_id, "planId");
    let weak_point_name = pick(&request.weak_point_name, "weakPointName");

    state.db.with(|conn| {
        conn.execute(
            "UPDATE mistake_records SET title = ?1, content = ?2, answer = ?3, analysis = ?4, tags = ?5, plan_id = ?6, weak_point_name = ?7, updated_at = ?8
             WHERE id = ?9 AND user_id = ?10 AND deleted_at IS NULL",
            params![title, content, answer, analysis, tags, plan_id, weak_point_name, db::now_iso(), id, user_id],
        )
    })?;

    let item = fetch_mistake(&state.db, &user_id, &id)?.ok_or_else(|| AppError::not_found("错题不存在"))?;
    Ok(Json(item))
}

async fn update_mistake_status(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<StatusRequest>,
) -> Result<Json<Value>, AppError> {
    if !MISTAKE_STATUSES.contains(&request.status.as_str()) {
        return Err(AppError::bad_request("status 必须是 open / resolved / ignored 之一"));
    }
    let affected = state.db.with(|conn| {
        conn.execute(
            "UPDATE mistake_records SET status = ?1, updated_at = ?2 WHERE id = ?3 AND user_id = ?4 AND deleted_at IS NULL",
            params![request.status, db::now_iso(), id, user_id],
        )
    })?;
    if affected == 0 {
        return Err(AppError::not_found("错题不存在"));
    }
    let item = fetch_mistake(&state.db, &user_id, &id)?.ok_or_else(|| AppError::not_found("错题不存在"))?;
    Ok(Json(item))
}

async fn delete_mistake(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let affected = state.db.with(|conn| {
        conn.execute(
            "UPDATE mistake_records SET deleted_at = ?1, updated_at = ?1 WHERE id = ?2 AND user_id = ?3 AND deleted_at IS NULL",
            params![db::now_iso(), id, user_id],
        )
    })?;
    if affected == 0 {
        return Err(AppError::not_found("错题不存在"));
    }
    Ok(Json(json!({ "message": "删除成功" })))
}
#[cfg(test)]
#[allow(unused_must_use)]
mod tests {
    use super::*;
    use crate::test_util::{test_auth_user, test_state};
    use axum::extract::{Path, Query, State};

    fn request(title: &str, content: &str) -> CreateMistakeRequest {
        CreateMistakeRequest {
            title: title.to_string(),
            content: content.to_string(),
            answer: Some("1".to_string()),
            analysis: Some("洛必达法则".to_string()),
            tags: Some("高数,极限".to_string()),
            plan_id: None,
            weak_point_name: Some("极限计算".to_string()),
            status: None,
            created_at: None,
        }
    }

    #[tokio::test]
    async fn mistake_crud_and_validation() {
        let state = test_state();
        let auth = test_auth_user();

        // 空标题 / 空题目内容：400
        let empty_title = create_mistake(auth.clone(), State(state.clone()), Json(request("  ", "题干")))
            .await
            .unwrap_err();
        assert!(matches!(empty_title, AppError::BadRequest(_)));
        let empty_content = create_mistake(auth.clone(), State(state.clone()), Json(request("标题", "  ")))
            .await
            .unwrap_err();
        assert!(matches!(empty_content, AppError::BadRequest(_)));

        let Json(created) = create_mistake(
            auth.clone(),
            State(state.clone()),
            Json(request("求极限", "lim_{x->0} sin x / x")),
        )
        .await
        .expect("create mistake");
        let id = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["status"], "open");
        assert_eq!(created["weakPointName"], "极限计算");

        // 关键字筛选
        let Json(listed) = list_mistakes(
            auth.clone(),
            State(state.clone()),
            Query(MistakeListQuery {
                status: None,
                keyword: Some("极限".to_string()),
                plan_id: None,
            }),
        )
        .await
        .expect("list mistakes");
        assert_eq!(listed["items"].as_array().unwrap().len(), 1);

        let Json(updated) = update_mistake_status(
            auth.clone(),
            State(state.clone()),
            Path(id.clone()),
            Json(StatusRequest { status: "resolved".to_string() }),
        )
        .await
        .expect("update status");
        assert_eq!(updated["status"], "resolved");

        let bad_status = update_mistake_status(
            auth.clone(),
            State(state.clone()),
            Path(id.clone()),
            Json(StatusRequest { status: "done".to_string() }),
        )
        .await
        .unwrap_err();
        assert!(matches!(bad_status, AppError::BadRequest(_)));

        // 其他用户看不到、也改不了
        let other = AuthUser {
            id: "another-user".to_string(),
            username: "other".to_string(),
            nickname: "other".to_string(),
        };
        let foreign = mistake_detail(other.clone(), State(state.clone()), Path(id.clone()))
            .await
            .unwrap_err();
        assert!(matches!(foreign, AppError::NotFound(_)));

        let Json(detail) = mistake_detail(auth.clone(), State(state.clone()), Path(id.clone()))
            .await
            .expect("detail");
        assert_eq!(detail["title"], "求极限");

        delete_mistake(auth.clone(), State(state.clone()), Path(id.clone()))
            .await
            .expect("delete");
        let gone = mistake_detail(auth.clone(), State(state.clone()), Path(id))
            .await
            .unwrap_err();
        assert!(matches!(gone, AppError::NotFound(_)));
    }

    #[tokio::test]
    async fn create_accepts_status_and_created_at_for_csv_roundtrip() {
        let state = test_state();
        let auth = test_auth_user();

        let mut req = request("CSV 错题", "题干内容");
        req.status = Some("resolved".to_string());
        req.created_at = Some("2026-01-15".to_string());
        let Json(created) = create_mistake(auth.clone(), State(state.clone()), Json(req))
            .await
            .expect("create with status and createdAt");
        assert_eq!(created["status"], "resolved");
        assert_eq!(created["createdAt"], "2026-01-15T12:00:00.000+08:00");
        assert_ne!(created["updatedAt"], created["createdAt"], "updatedAt 应为当前时间");

        let mut bad_status = request("错题", "题干");
        bad_status.status = Some("done".to_string());
        let err = create_mistake(auth.clone(), State(state.clone()), Json(bad_status))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)));

        let mut bad_date = request("错题", "题干");
        bad_date.created_at = Some("not-a-date".to_string());
        let err = create_mistake(auth.clone(), State(state.clone()), Json(bad_date))
            .await
            .unwrap_err();
        assert!(matches!(err, AppError::BadRequest(_)));
    }
}
