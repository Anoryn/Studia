//! 复习计划 CRUD 接口（/api/review/*）。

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
    db::{self, normalize_date},
    error::AppError,
    state::AppState,
};

pub const REVIEW_STATUSES: [&str; 2] = ["pending", "done"];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/review/create", post(create_review))
        .route("/api/review/list", get(list_reviews))
        .route("/api/review/detail/{id}", get(review_detail))
        .route("/api/review/status/{id}", put(update_review_status))
        .route("/api/review/rate/{id}", post(rate_review))
        .route("/api/review/delete/{id}", delete(delete_review))
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateReviewRequest {
    pub title: String,
    pub content: String,
    pub weak_points: Option<String>,
    pub action_items: Option<String>,
    pub plan_id: Option<String>,
    pub review_date: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StatusRequest {
    pub status: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReviewListQuery {
    pub status: Option<String>,
}

const REVIEW_SELECT: &str = "SELECT id, plan_id, title, content, weak_points, action_items, review_date, status, created_at, interval_days, ease, review_count FROM review_records";

fn review_row_to_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": row.get::<_, String>(0)?,
        "planId": row.get::<_, Option<String>>(1)?,
        "title": row.get::<_, String>(2)?,
        "content": row.get::<_, String>(3)?,
        "weakPoints": row.get::<_, Option<String>>(4)?,
        "actionItems": row.get::<_, Option<String>>(5)?,
        "reviewDate": row.get::<_, String>(6)?,
        "status": row.get::<_, String>(7)?,
        "createdAt": row.get::<_, String>(8)?,
        "intervalDays": row.get::<_, i64>(9)?,
        "ease": row.get::<_, f64>(10)?,
        "reviewCount": row.get::<_, i64>(11)?,
    }))
}

#[derive(Debug, Deserialize)]
pub struct RateRequest {
    pub rating: String,
}

/// SM-2 间隔重复：again=1 天并降 ease；hard×1.2；good 第 1 次 1 天、第 2 次 3 天、之后 interval×ease；easy 再 ×1.3。
fn next_schedule(rating: &str, interval: i64, ease: f64, count: i64) -> (i64, f64) {
    let interval_f = interval.max(1) as f64;
    let (next_interval, next_ease) = match rating {
        "again" => (1.0, (ease - 0.2).max(1.3)),
        "hard" => ((interval_f * 1.2).round().max(1.0), (ease - 0.15).max(1.3)),
        "good" => {
            let next = match count {
                0 => 1.0,
                1 => 3.0,
                _ => (interval_f * ease).round().max(1.0),
            };
            (next, ease)
        }
        _ => (((interval_f * ease * 1.3).round() + 1.0), (ease + 0.15).min(3.0)),
    };
    (next_interval.round().clamp(1.0, 365.0) as i64, next_ease)
}

async fn rate_review(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<RateRequest>,
) -> Result<Json<Value>, AppError> {
    if !["again", "hard", "good", "easy"].contains(&request.rating.as_str()) {
        return Err(AppError::bad_request("rating 必须是 again / hard / good / easy 之一"));
    }
    let today = db::today_str();
    let (updated, next_date) = state.db.with(|conn| {
        let current: Option<(i64, f64, i64)> = conn
            .query_row(
                "SELECT interval_days, ease, review_count FROM review_records
                 WHERE id = ?1 AND user_id = ?2 AND deleted_at IS NULL",
                params![id, user_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        let Some((interval, ease, count)) = current else {
            return Ok((None, None));
        };
        let (next_interval, next_ease) = next_schedule(&request.rating, interval, ease, count);
        let base = chrono::NaiveDate::parse_from_str(&today, "%Y-%m-%d")
            .map_err(|error| rusqlite::Error::ToSqlConversionFailure(error.into()))?;
        let next_date = (base + chrono::Duration::days(next_interval))
            .format("%Y-%m-%d")
            .to_string();
        conn.execute(
            "UPDATE review_records
             SET review_date = ?1, status = 'pending', interval_days = ?2, ease = ?3,
                 review_count = ?4, updated_at = ?5
             WHERE id = ?6 AND user_id = ?7",
            params![next_date, next_interval, next_ease, count + 1, db::now_iso(), id, user_id],
        )?;
        let row = conn
            .query_row(
                &format!("{REVIEW_SELECT} WHERE id = ?1 AND user_id = ?2"),
                params![id, user_id],
                review_row_to_json,
            )
            .optional()?;
        Ok((row, Some(next_date)))
    })?;
    let Some(updated) = updated else {
        return Err(AppError::not_found("复习记录不存在"));
    };
    tracing::debug!(target: "review", next = %next_date.unwrap_or_default(), "review rescheduled");
    Ok(Json(updated))
}

fn clean_optional(value: &Option<String>) -> Option<String> {
    value
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_string)
}

async fn create_review(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<CreateReviewRequest>,
) -> Result<Json<Value>, AppError> {
    let title = request.title.trim().to_string();
    let content = request.content.trim().to_string();
    if title.is_empty() {
        return Err(AppError::bad_request("复习标题不能为空"));
    }
    if content.is_empty() {
        return Err(AppError::bad_request("复习内容不能为空"));
    }
    let review_date = match clean_optional(&request.review_date) {
        Some(value) => normalize_date(&value)?,
        None => db::today_str(),
    };

    let id = db::new_id();
    let now = db::now_iso();
    let item = state.db.with(|conn| {
        conn.execute(
            "INSERT INTO review_records (id, user_id, plan_id, title, content, weak_points, action_items, review_date, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 'pending', ?9, ?9)",
            params![
                id,
                user_id,
                clean_optional(&request.plan_id),
                title,
                content,
                clean_optional(&request.weak_points),
                clean_optional(&request.action_items),
                review_date,
                now
            ],
        )?;
        conn.query_row(
            &format!("{REVIEW_SELECT} WHERE id = ?1"),
            params![id],
            review_row_to_json,
        )
        .optional()
    })?;

    let item = item.ok_or_else(|| AppError::internal(anyhow::anyhow!("review vanished after insert")))?;
    Ok(Json(item))
}

async fn list_reviews(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<ReviewListQuery>,
) -> Result<Json<Value>, AppError> {
    let status = query.status.unwrap_or_else(|| "all".to_string());
    let items = state.db.with(|conn| {
        let mut stmt = conn.prepare(&format!(
            "{REVIEW_SELECT} WHERE user_id = ?1 AND deleted_at IS NULL AND (?2 = 'all' OR status = ?2)
             ORDER BY CASE status WHEN 'pending' THEN 0 ELSE 1 END, review_date DESC, created_at DESC"
        ))?;
        let rows = stmt
            .query_map(params![user_id, status], review_row_to_json)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!({ "items": items })))
}

async fn review_detail(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let item = state.db.with(|conn| {
        conn.query_row(
            &format!("{REVIEW_SELECT} WHERE id = ?1 AND user_id = ?2 AND deleted_at IS NULL"),
            params![id, user_id],
            review_row_to_json,
        )
        .optional()
    })?;
    let item = item.ok_or_else(|| AppError::not_found("复习记录不存在"))?;
    Ok(Json(item))
}

async fn update_review_status(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<StatusRequest>,
) -> Result<Json<Value>, AppError> {
    if !REVIEW_STATUSES.contains(&request.status.as_str()) {
        return Err(AppError::bad_request("status 必须是 pending / done 之一"));
    }
    let affected = state.db.with(|conn| {
        conn.execute(
            "UPDATE review_records SET status = ?1, updated_at = ?2 WHERE id = ?3 AND user_id = ?4 AND deleted_at IS NULL",
            params![request.status, db::now_iso(), id, user_id],
        )
    })?;
    if affected == 0 {
        return Err(AppError::not_found("复习记录不存在"));
    }
    let item = state.db.with(|conn| {
        conn.query_row(
            &format!("{REVIEW_SELECT} WHERE id = ?1 AND user_id = ?2"),
            params![id, user_id],
            review_row_to_json,
        )
        .optional()
    })?;
    Ok(Json(item.unwrap_or_else(|| json!({ "id": id }))))
}

async fn delete_review(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let affected = state.db.with(|conn| {
        conn.execute(
            "UPDATE review_records SET deleted_at = ?1, updated_at = ?1 WHERE id = ?2 AND user_id = ?3 AND deleted_at IS NULL",
            params![db::now_iso(), id, user_id],
        )
    })?;
    if affected == 0 {
        return Err(AppError::not_found("复习记录不存在"));
    }
    Ok(Json(json!({ "message": "删除成功" })))
}
#[cfg(test)]
#[allow(unused_must_use)]
mod tests {
    use super::*;
    use crate::test_util::{test_auth_user, test_state};
    use axum::extract::{Path, Query, State};

    fn request(title: &str, content: &str, date: Option<&str>) -> CreateReviewRequest {
        CreateReviewRequest {
            title: title.to_string(),
            content: content.to_string(),
            weak_points: Some("泰勒展开".to_string()),
            action_items: Some("重做 3 道题".to_string()),
            plan_id: None,
            review_date: date.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn review_crud_and_status_filter() {
        let state = test_state();
        let auth = test_auth_user();
        let today = db::today_str();

        let empty_title = create_review(auth.clone(), State(state.clone()), Json(request(" ", "内容", None)))
            .await
            .unwrap_err();
        assert!(matches!(empty_title, AppError::BadRequest(_)));

        let Json(created) = create_review(
            auth.clone(),
            State(state.clone()),
            Json(request("泰勒公式复盘", "整理佩亚诺余项", Some(&today))),
        )
        .await
        .expect("create review");
        let id = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["status"], "pending");
        assert_eq!(created["reviewDate"], today);

        let Json(pending) = list_reviews(
            auth.clone(),
            State(state.clone()),
            Query(ReviewListQuery { status: Some("pending".to_string()) }),
        )
        .await
        .expect("list pending");
        assert_eq!(pending["items"].as_array().unwrap().len(), 1);

        let Json(done) = update_review_status(
            auth.clone(),
            State(state.clone()),
            Path(id.clone()),
            Json(StatusRequest { status: "done".to_string() }),
        )
        .await
        .expect("mark done");
        assert_eq!(done["status"], "done");

        let Json(empty_pending) = list_reviews(
            auth.clone(),
            State(state.clone()),
            Query(ReviewListQuery { status: Some("pending".to_string()) }),
        )
        .await
        .expect("list pending again");
        assert!(empty_pending["items"].as_array().unwrap().is_empty());

        let bad_status = update_review_status(
            auth.clone(),
            State(state.clone()),
            Path(id.clone()),
            Json(StatusRequest { status: "finished".to_string() }),
        )
        .await
        .unwrap_err();
        assert!(matches!(bad_status, AppError::BadRequest(_)));

        delete_review(auth.clone(), State(state.clone()), Path(id.clone()))
            .await
            .expect("delete");
        let gone = review_detail(auth.clone(), State(state.clone()), Path(id))
            .await
            .unwrap_err();
        assert!(matches!(gone, AppError::NotFound(_)));
    }

    #[tokio::test]
    async fn rate_review_reschedules_with_sm2() {
        let state = test_state();
        let auth = test_auth_user();
        let today = db::today_str();
        let Json(created) = create_review(
            auth.clone(),
            State(state.clone()),
            Json(request("复盘", "内容", Some(&today))),
        )
        .await
        .expect("create");
        let id = created["id"].as_str().unwrap().to_string();
        assert_eq!(created["intervalDays"], 1);

        let rate = |rating: &str| {
            let auth = auth.clone();
            let state = state.clone();
            let id = id.clone();
            let rating = rating.to_string();
            async move {
                rate_review(auth, State(state), Path(id), Json(RateRequest { rating })).await
            }
        };

        let Json(first) = rate("good").await.expect("first good");
        assert_eq!(first["intervalDays"], 1);
        assert_eq!(first["reviewCount"], 1);
        let Json(second) = rate("good").await.expect("second good");
        assert_eq!(second["intervalDays"], 3);
        let Json(easy) = rate("easy").await.expect("easy");
        assert!(easy["intervalDays"].as_i64().unwrap() > 3);
        let Json(again) = rate("again").await.expect("again");
        assert_eq!(again["intervalDays"], 1);
        assert!(again["ease"].as_f64().unwrap() < 2.5);
        assert_eq!(again["status"], "pending");

        let bad = rate("perfect").await.unwrap_err();
        assert!(matches!(bad, AppError::BadRequest(_)));
    }
}
