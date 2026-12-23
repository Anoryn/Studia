//! 学习平台接口：计划、任务、打卡、看板 / 总览、薄弱点、消息（含惰性到期提醒）。

use axum::{
    extract::{Path, Query, State},
    routing::{delete, get, post, put},
    Json, Router,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    auth::AuthUser,
    db::{self, each_date, normalize_date, parse_weak_points, Db},
    error::AppError,
    state::AppState,
};

pub const PLAN_STATUSES: [&str; 3] = ["in_progress", "paused", "completed"];
pub const CHECKIN_STATUSES: [&str; 3] = ["completed", "incomplete", "partial"];

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/plan/list", get(list_plans))
        .route("/api/plan/create", post(create_plan))
        .route("/api/plan/detail/{id}", get(get_plan))
        .route("/api/plan/update/{id}", put(update_plan))
        .route("/api/plan/status/{id}", put(update_plan_status))
        .route("/api/plan/delete/{id}", delete(delete_plan))
        .route("/api/task/create", post(create_task))
        .route("/api/task/list", get(list_tasks))
        .route("/api/task/update/{id}", put(update_task))
        .route("/api/task/complete/{id}", put(complete_task))
        .route("/api/task/sort", put(sort_tasks))
        .route("/api/checkin/today", get(today_tasks))
        .route("/api/checkin/submit", post(submit_checkin))
        .route("/api/checkin/history", get(checkin_history))
        .route("/api/checkin/supplement", post(supplement_checkin))
        .route("/api/data/dashboard", get(dashboard))
        .route("/api/data/overview", get(data_overview))
        .route("/api/data/progress/{plan_id}", get(progress))
        .route("/api/data/weak-point", get(weak_points))
        .route("/api/weak-point/{id}/status", put(update_weak_point_status))
        .route("/api/data/overdue", get(overdue))
        .route("/api/message/list", get(list_messages))
        .route("/api/message/read/all", put(read_all_messages))
        .route("/api/message/read/{id}", put(read_message))
}

// ---------------------------------------------------------------------------
// 学习计划
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePlanRequest {
    pub name: String,
    pub start_date: String,
    pub end_date: String,
    #[serde(default)]
    pub daily_tasks: String,
    #[serde(default)]
    pub knowledge_tags: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdatePlanRequest {
    pub name: Option<String>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub daily_tasks: Option<String>,
    pub knowledge_tags: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct StatusRequest {
    pub status: String,
}

#[derive(Debug, Deserialize)]
pub struct PlanListQuery {
    pub status: Option<String>,
}

fn plan_row_to_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    let start: String = row.get(2)?;
    let end: String = row.get(3)?;
    let done: i64 = row.get(9)?;
    let total = db::diff_days_inclusive(&start, &end).max(0);
    Ok(json!({
        "id": row.get::<_, String>(0)?,
        "name": row.get::<_, String>(1)?,
        "startDate": start,
        "endDate": end,
        "dailyTasks": row.get::<_, String>(4)?,
        "knowledgeTags": row.get::<_, String>(5)?,
        "status": row.get::<_, String>(6)?,
        "createdAt": row.get::<_, String>(7)?,
        "updatedAt": row.get::<_, String>(8)?,
        "completedDays": done,
        "totalDays": total,
    }))
}

const PLAN_SELECT: &str = "SELECT p.id, p.name, p.start_date, p.end_date, p.daily_tasks, p.knowledge_tags, p.status, p.created_at, p.updated_at,
    (SELECT COUNT(*) FROM checkin_records c
     WHERE c.plan_id = p.id AND c.user_id = p.user_id AND c.status = 'completed' AND c.deleted_at IS NULL
       AND c.date >= p.start_date AND c.date <= p.end_date) AS done
    FROM study_plans p";

fn fetch_plan(conn: &Connection, user_id: &str, id: &str) -> rusqlite::Result<Option<Value>> {
    let sql = format!("{PLAN_SELECT} WHERE p.id = ?1 AND p.user_id = ?2 AND p.deleted_at IS NULL");
    conn.query_row(&sql, params![id, user_id], plan_row_to_json)
        .optional()
}

async fn list_plans(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<PlanListQuery>,
) -> Result<Json<Value>, AppError> {
    let status = query.status.unwrap_or_else(|| "all".to_string());
    let plans = state
        .db
        .with_read_conn(|conn| {
            let sql = format!(
                "{PLAN_SELECT} WHERE p.user_id = ?1 AND p.deleted_at IS NULL AND (?2 = 'all' OR p.status = ?2) ORDER BY p.created_at DESC"
            );
            let mut stmt = conn.prepare(&sql)?;
            let rows = stmt
                .query_map(params![user_id, status], plan_row_to_json)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .map_err(AppError::internal)?;

    Ok(Json(json!({ "items": plans })))
}

async fn create_plan(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<CreatePlanRequest>,
) -> Result<Json<Value>, AppError> {
    let name = request.name.trim().to_string();
    if name.is_empty() {
        return Err(AppError::bad_request("计划名称不能为空"));
    }
    let start_date = normalize_date(&request.start_date)?;
    let end_date = normalize_date(&request.end_date)?;
    if start_date > end_date {
        return Err(AppError::bad_request("结束日期不能早于开始日"));
    }

    let id = db::new_id();
    let now = db::now_iso();
    let plan = state.db.with(|conn| {
        conn.execute(
            "INSERT INTO study_plans (id, user_id, name, start_date, end_date, daily_tasks, knowledge_tags, status, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 'in_progress', ?8, ?8)",
            params![
                id,
                user_id,
                name,
                start_date,
                end_date,
                request.daily_tasks.trim(),
                request.knowledge_tags.trim(),
                now
            ],
        )?;
        fetch_plan(conn, &user_id, &id)
    })?;

    Ok(Json(plan.unwrap_or_else(|| json!({ "id": id }))))
}

async fn get_plan(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let plan = state
        .db
        .with_read_conn(|conn| fetch_plan(conn, &user_id, &id))
        .map_err(AppError::internal)?
        .ok_or_else(|| AppError::not_found("计划不存在"))?;
    Ok(Json(plan))
}

async fn update_plan(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdatePlanRequest>,
) -> Result<Json<Value>, AppError> {
    let existing = state
        .db
        .with(|conn| fetch_plan(conn, &user_id, &id))?
        .ok_or_else(|| AppError::not_found("计划不存在"))?;

    let name = request
        .name
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| existing["name"].as_str().unwrap_or_default().to_string());
    let start_date = match request.start_date.as_deref() {
        Some(value) => normalize_date(value)?,
        None => existing["startDate"].as_str().unwrap_or_default().to_string(),
    };
    let end_date = match request.end_date.as_deref() {
        Some(value) => normalize_date(value)?,
        None => existing["endDate"].as_str().unwrap_or_default().to_string(),
    };
    if start_date > end_date {
        return Err(AppError::bad_request("结束日期不能早于开始日"));
    }
    let daily_tasks = request
        .daily_tasks
        .unwrap_or_else(|| existing["dailyTasks"].as_str().unwrap_or_default().to_string());
    let knowledge_tags = request
        .knowledge_tags
        .unwrap_or_else(|| existing["knowledgeTags"].as_str().unwrap_or_default().to_string());

    let plan = state.db.with(|conn| {
        conn.execute(
            "UPDATE study_plans SET name = ?1, start_date = ?2, end_date = ?3, daily_tasks = ?4, knowledge_tags = ?5, updated_at = ?6
             WHERE id = ?7 AND user_id = ?8",
            params![name, start_date, end_date, daily_tasks, knowledge_tags, db::now_iso(), id, user_id],
        )?;
        fetch_plan(conn, &user_id, &id)
    })?;

    let plan = plan.ok_or_else(|| AppError::not_found("计划不存在"))?;
    Ok(Json(plan))
}

async fn update_plan_status(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<StatusRequest>,
) -> Result<Json<Value>, AppError> {
    if !PLAN_STATUSES.contains(&request.status.as_str()) {
        return Err(AppError::bad_request(
            "status 必须是 in_progress / paused / completed 之一",
        ));
    }

    let plan = state.db.with(|conn| {
        let Some(existing) = fetch_plan(conn, &user_id, &id)? else {
            return Ok(None);
        };
        conn.execute(
            "UPDATE study_plans SET status = ?1, updated_at = ?2 WHERE id = ?3 AND user_id = ?4",
            params![request.status, db::now_iso(), id, user_id],
        )?;
        let plan_name = existing["name"].as_str().unwrap_or_default().to_string();
        push_message_conn(
            conn,
            &user_id,
            "system",
            "计划状态已更新",
            &format!("学习计划「{plan_name}」状态已更新为 {}", request.status),
            Some(&id),
        )?;
        fetch_plan(conn, &user_id, &id)
    })?;

    let plan = plan.ok_or_else(|| AppError::not_found("计划不存在"))?;
    Ok(Json(plan))
}

async fn delete_plan(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let affected = state.db.with(|conn| {
        conn.execute(
            "UPDATE study_plans SET deleted_at = ?1, updated_at = ?1 WHERE id = ?2 AND user_id = ?3 AND deleted_at IS NULL",
            params![db::now_iso(), id, user_id],
        )
    })?;
    if affected == 0 {
        return Err(AppError::not_found("计划不存在"));
    }
    Ok(Json(json!({ "message": "删除成功" })))
}

// ---------------------------------------------------------------------------
// 计划任务
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateTaskRequest {
    pub plan_id: String,
    pub title: String,
    pub description: Option<String>,
    pub task_date: Option<String>,
    pub sort_order: Option<i64>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateTaskRequest {
    pub title: Option<String>,
    pub description: Option<String>,
    pub task_date: Option<String>,
    pub sort_order: Option<i64>,
    pub completed: Option<bool>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskListQuery {
    pub plan_id: Option<String>,
    pub task_date: Option<String>,
    pub completed: Option<bool>,
}

#[derive(Debug, Deserialize)]
pub struct SortTasksRequest {
    pub items: Vec<SortTaskItem>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SortTaskItem {
    pub id: String,
    pub sort_order: i64,
}

fn task_row_to_json(row: &rusqlite::Row<'_>) -> rusqlite::Result<Value> {
    Ok(json!({
        "id": row.get::<_, String>(0)?,
        "planId": row.get::<_, String>(1)?,
        "title": row.get::<_, String>(2)?,
        "description": row.get::<_, Option<String>>(3)?,
        "taskDate": row.get::<_, Option<String>>(4)?,
        "sortOrder": row.get::<_, i64>(5)?,
        "completed": row.get::<_, i64>(6)? != 0,
        "completedAt": row.get::<_, Option<String>>(7)?,
        "createdAt": row.get::<_, String>(8)?,
    }))
}

const TASK_SELECT: &str = "SELECT id, plan_id, title, description, task_date, sort_order, completed, completed_at, created_at FROM plan_tasks";

async fn create_task(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<CreateTaskRequest>,
) -> Result<Json<Value>, AppError> {
    let title = request.title.trim().to_string();
    if title.is_empty() {
        return Err(AppError::bad_request("任务标题不能为空"));
    }
    let task_date = match request.task_date.as_deref().filter(|value| !value.trim().is_empty()) {
        Some(value) => Some(normalize_date(value)?),
        None => None,
    };

    let id = db::new_id();
    let task = state.db.with(|conn| {
        let owned: Option<String> = conn
            .query_row(
                "SELECT id FROM study_plans WHERE id = ?1 AND user_id = ?2 AND deleted_at IS NULL",
                params![request.plan_id, user_id],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            return Ok(None);
        }
        conn.execute(
            "INSERT INTO plan_tasks (id, user_id, plan_id, title, description, task_date, sort_order, completed, completed_at, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 0, NULL, ?8, ?8)",
            params![
                id,
                user_id,
                request.plan_id,
                title,
                request.description.clone().unwrap_or_default(),
                task_date,
                request.sort_order.unwrap_or(0),
                db::now_iso()
            ],
        )?;
        conn.query_row(
            &format!("{TASK_SELECT} WHERE id = ?1"),
            params![id],
            task_row_to_json,
        )
        .optional()
    })?;

    let task = task.ok_or_else(|| AppError::not_found("计划不存在"))?;
    Ok(Json(task))
}

async fn list_tasks(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<TaskListQuery>,
) -> Result<Json<Value>, AppError> {
    let task_date = match query.task_date.as_deref().filter(|value| !value.trim().is_empty()) {
        Some(value) => Some(normalize_date(value)?),
        None => None,
    };
    let completed = query.completed.map(|value| if value { 1_i64 } else { 0_i64 });

    let tasks = state
        .db
        .with_read_conn(|conn| {
            let mut stmt = conn.prepare(&format!(
                "{TASK_SELECT} WHERE user_id = ?1 AND deleted_at IS NULL
             AND (?2 IS NULL OR plan_id = ?2)
             AND (?3 IS NULL OR task_date = ?3)
             AND (?4 IS NULL OR completed = ?4)
             ORDER BY sort_order ASC, created_at DESC"
            ))?;
            let rows = stmt
                .query_map(params![user_id, query.plan_id, task_date, completed], task_row_to_json)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .map_err(AppError::internal)?;

    Ok(Json(json!({ "items": tasks })))
}

async fn update_task(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<UpdateTaskRequest>,
) -> Result<Json<Value>, AppError> {
    let task_date = match request.task_date.as_deref().filter(|value| !value.trim().is_empty()) {
        Some(value) => Some(normalize_date(value)?),
        None => None,
    };

    let updated = state.db.with(|conn| {
        let existing: Option<(String, String, Option<String>, Option<String>, i64, i64, Option<String>)> = conn
            .query_row(
                "SELECT plan_id, title, description, task_date, sort_order, completed, completed_at FROM plan_tasks WHERE id = ?1 AND user_id = ?2 AND deleted_at IS NULL",
                params![id, user_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?, row.get(5)?, row.get(6)?)),
            )
            .optional()?;
        let Some((plan_id, title, description, old_date, sort_order, completed, completed_at)) = existing else {
            return Ok(None);
        };

        let title = request
            .title
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
            .map(str::to_string)
            .unwrap_or(title);
        let description = request.description.or(description);
        let new_date = match request.task_date {
            Some(value) if value.trim().is_empty() => None,
            Some(_) => task_date,
            None => old_date,
        };
        let sort_order = request.sort_order.unwrap_or(sort_order);
        let (new_completed, new_completed_at) = match request.completed {
            Some(true) => (1_i64, Some(completed_at.unwrap_or_else(db::now_iso))),
            Some(false) => (0_i64, None),
            None => (completed, completed_at),
        };

        conn.execute(
            "UPDATE plan_tasks SET title = ?1, description = ?2, task_date = ?3, sort_order = ?4, completed = ?5, completed_at = ?6, updated_at = ?7
             WHERE id = ?8 AND user_id = ?9",
            params![title, description, new_date, sort_order, new_completed, new_completed_at, db::now_iso(), id, user_id],
        )?;
        let _ = plan_id;
        conn.query_row(&format!("{TASK_SELECT} WHERE id = ?1"), params![id], task_row_to_json)
            .optional()
    })?;

    let task = updated.ok_or_else(|| AppError::not_found("任务不存在"))?;
    Ok(Json(task))
}

async fn complete_task(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let task = state.db.with(|conn| {
        let affected = conn.execute(
            "UPDATE plan_tasks SET completed = 1, completed_at = ?1, updated_at = ?1 WHERE id = ?2 AND user_id = ?3 AND deleted_at IS NULL",
            params![db::now_iso(), id, user_id],
        )?;
        if affected == 0 {
            return Ok(None);
        }
        conn.query_row(&format!("{TASK_SELECT} WHERE id = ?1"), params![id], task_row_to_json)
            .optional()
    })?;
    let task = task.ok_or_else(|| AppError::not_found("任务不存在"))?;
    Ok(Json(task))
}

async fn sort_tasks(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<SortTasksRequest>,
) -> Result<Json<Value>, AppError> {
    state.db.with(|conn| {
        let tx = conn.transaction()?;
        for item in &request.items {
            tx.execute(
                "UPDATE plan_tasks SET sort_order = ?1, updated_at = ?2 WHERE id = ?3 AND user_id = ?4",
                params![item.sort_order, db::now_iso(), item.id, user_id],
            )?;
        }
        tx.commit()?;
        Ok(())
    })?;
    Ok(Json(json!({ "message": "排序成功" })))
}

// ---------------------------------------------------------------------------
// 打卡
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitCheckinRequest {
    pub plan_id: String,
    pub status: String,
    pub study_duration: Option<i64>,
    pub weak_points: Option<String>,
    pub remark: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SupplementCheckinRequest {
    pub plan_id: String,
    pub status: String,
    pub study_duration: Option<i64>,
    pub weak_points: Option<String>,
    pub remark: Option<String>,
    pub date: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckinHistoryQuery {
    pub start_date: Option<String>,
    pub end_date: Option<String>,
    pub limit: Option<i64>,
    pub offset: Option<i64>,
}

fn get_owned_plan_basic(conn: &Connection, user_id: &str, plan_id: &str) -> rusqlite::Result<Option<(String, String, String)>> {
    conn.query_row(
        "SELECT name, start_date, end_date FROM study_plans WHERE id = ?1 AND user_id = ?2 AND deleted_at IS NULL",
        params![plan_id, user_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )
    .optional()
}

fn get_owned_plan_status(conn: &Connection, user_id: &str, plan_id: &str) -> rusqlite::Result<Option<(String, String, String, String)>> {
    conn.query_row(
        "SELECT name, start_date, end_date, status FROM study_plans WHERE id = ?1 AND user_id = ?2 AND deleted_at IS NULL",
        params![plan_id, user_id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )
    .optional()
}

async fn today_tasks(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let today = db::today_str();
    let items = state
        .db
        .with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT p.id, p.name, p.daily_tasks, c.id, c.status, c.study_duration, c.weak_points, c.remark
             FROM study_plans p
             LEFT JOIN checkin_records c ON c.plan_id = p.id AND c.user_id = p.user_id AND c.date = ?1 AND c.deleted_at IS NULL
             WHERE p.user_id = ?2 AND p.status = 'in_progress' AND p.deleted_at IS NULL AND p.start_date <= ?1 AND p.end_date >= ?1
             ORDER BY p.created_at DESC",
            )?;
            let rows = stmt
                .query_map(params![today, user_id], |row| {
                    let checkin_id: Option<String> = row.get(3)?;
                    let status: Option<String> = row.get(4)?;
                    let duration: Option<i64> = row.get(5)?;
                    let weak_points: Option<String> = row.get(6)?;
                    let remark: Option<String> = row.get(7)?;
                    Ok(json!({
                        "planId": row.get::<_, String>(0)?,
                        "planName": row.get::<_, String>(1)?,
                        "dailyTasks": row.get::<_, String>(2)?,
                        "checkedIn": checkin_id.is_some(),
                        "checkinId": checkin_id,
                        "status": status,
                        "studyDuration": duration.unwrap_or(0),
                        "weakPoints": weak_points,
                        "remark": remark,
                        "date": today,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .map_err(AppError::internal)?;
    Ok(Json(json!({ "date": today, "items": items })))
}

async fn submit_checkin(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<SubmitCheckinRequest>,
) -> Result<Json<Value>, AppError> {
    save_checkin(&state.db, &user_id, request, None, false).await
}

async fn supplement_checkin(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<SupplementCheckinRequest>,
) -> Result<Json<Value>, AppError> {
    let date = normalize_date(&request.date)?;
    let today = db::today_str();
    if date > today {
        return Err(AppError::bad_request("不能补未来日期的打卡"));
    }
    let request = SubmitCheckinRequest {
        plan_id: request.plan_id,
        status: request.status,
        study_duration: request.study_duration,
        weak_points: request.weak_points,
        remark: request.remark,
    };
    save_checkin(&state.db, &user_id, request, Some(date), true).await
}

async fn save_checkin(
    db: &Db,
    user_id: &str,
    request: SubmitCheckinRequest,
    date_override: Option<String>,
    supplement: bool,
) -> Result<Json<Value>, AppError> {
    if !CHECKIN_STATUSES.contains(&request.status.as_str()) {
        return Err(AppError::bad_request(
            "status 必须是 completed / incomplete / partial 之一",
        ));
    }
    let duration = request.study_duration.unwrap_or(0).max(0);
    let date = date_override.unwrap_or_else(db::today_str);
    let weak_points = request
        .weak_points
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string);
    let remark = request.remark.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);

    let now = db::now_iso();
    let new_id = db::new_id();

    // 计划校验、当天已有记录读取、打卡写入与薄弱点差额调整全部放在同一个写事务内提交。
    // 使用 Immediate 事务在读取前即取得写锁，并发请求在写连接上串行化：
    // 后到者能读到先到者已提交的 weak_points，不会基于过期旧值重复减记 / 漏记。
    // `db.with` 的闭包只能返回 rusqlite::Result，业务校验错误经下面的插槽带出；
    // 闭包返回错误时事务被 drop 自动回滚。
    let mut checkin_error: Option<AppError> = None;
    let value = db.with(|conn| {
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

        // 1) 校验：计划存在、进行中、日期在计划范围内。
        let plan = get_owned_plan_status(&tx, user_id, &request.plan_id)?;
        let Some((plan_name, start_date, end_date, plan_status)) = plan else {
            checkin_error = Some(AppError::not_found("计划不存在"));
            return Err(rusqlite::Error::InvalidParameterName("checkin plan".into()));
        };
        if plan_status != "in_progress" {
            checkin_error = Some(AppError::bad_request("仅允许进行中计划打卡"));
            return Err(rusqlite::Error::InvalidParameterName("checkin status".into()));
        }
        if date < start_date || date > end_date {
            checkin_error = Some(AppError::bad_request("打卡日期必须在计划起止日期范围内"));
            return Err(rusqlite::Error::InvalidParameterName("checkin date".into()));
        }

        // 2) 查询当天已有记录（用于覆盖更新与薄弱点差额调整）。
        let existing: Option<(String, Option<String>, i64)> = tx
            .query_row(
                "SELECT id, weak_points, is_supplement FROM checkin_records WHERE user_id = ?1 AND plan_id = ?2 AND date = ?3 AND deleted_at IS NULL",
                params![user_id, request.plan_id, date],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .optional()?;
        if supplement {
            if let Some((_, _, is_supplement)) = &existing {
                if *is_supplement == 0 {
                    checkin_error = Some(AppError::bad_request("该日期已有正常打卡记录"));
                    return Err(rusqlite::Error::InvalidParameterName("checkin supplement".into()));
                }
            }
        }

        let old_weak_points = existing.as_ref().and_then(|(_, weak, _)| weak.clone());

        // 3) 写入打卡：存在则覆盖更新，否则插入。
        let record_id = match &existing {
            Some((id, _, _)) => {
                tx.execute(
                    "UPDATE checkin_records SET status = ?1, study_duration = ?2, weak_points = ?3, remark = ?4, is_supplement = ?5, updated_at = ?6 WHERE id = ?7",
                    params![request.status, duration, weak_points, remark, i64::from(supplement), now, id],
                )?;
                id.clone()
            }
            None => {
                tx.execute(
                    "INSERT INTO checkin_records (id, user_id, plan_id, status, study_duration, weak_points, remark, date, is_supplement, created_at, updated_at)
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?10)",
                    params![new_id, user_id, request.plan_id, request.status, duration, weak_points, remark, date, i64::from(supplement), now],
                )?;
                new_id.clone()
            }
        };

        // 4) 先减旧薄弱点、再加新薄弱点，与打卡记录同一事务提交。
        adjust_weak_points(&tx, user_id, old_weak_points.as_deref(), -1)?;
        adjust_weak_points(&tx, user_id, weak_points.as_deref(), 1)?;
        tx.commit()?;

        Ok(json!({
            "id": record_id,
            "planId": request.plan_id,
            "planName": plan_name,
            "status": request.status,
            "studyDuration": duration,
            "weakPoints": weak_points,
            "remark": remark,
            "date": date,
            "isSupplement": supplement,
            "createdAt": now,
        }))
    });

    let value = match value {
        Ok(value) => value,
        // `db.with` 已把 rusqlite 错误转成 AppError；业务校验错误优先还原原状态码。
        Err(db_error) => return Err(checkin_error.unwrap_or(db_error)),
    };
    Ok(Json(value))
}

/// 按打卡的薄弱点增减计数；频率 0 的旧记录保留（与原逻辑一致）。
fn adjust_weak_points(conn: &Connection, user_id: &str, raw: Option<&str>, delta: i64) -> rusqlite::Result<()> {
    let Some(raw) = raw else {
        return Ok(());
    };
    let now = db::now_iso();
    for point in parse_weak_points(raw) {
        let updated = conn.execute(
            "UPDATE weak_points
             SET frequency = MAX(0, frequency + ?1),
                 level = MIN(5, MAX(1, (MAX(0, frequency + ?1) + 2) / 3)),
                 updated_at = ?2
             WHERE user_id = ?3 AND name = ?4 AND deleted_at IS NULL",
            params![delta, now, user_id, point],
        )?;
        if updated == 0 && delta > 0 {
            let id = db::new_id();
            let inserted = conn.execute(
                "INSERT OR IGNORE INTO weak_points (id, user_id, name, category, frequency, level, status, created_at, updated_at)
                 VALUES (?1, ?2, ?3, 'default', 1, 1, 'open', ?4, ?4)",
                params![id, user_id, point, now],
            )?;
            if inserted == 0 {
                conn.execute(
                    "UPDATE weak_points
                     SET frequency = MAX(0, frequency + ?1),
                         level = MIN(5, MAX(1, (MAX(0, frequency + ?1) + 2) / 3)),
                         updated_at = ?2
                     WHERE user_id = ?3 AND name = ?4 AND deleted_at IS NULL",
                    params![delta, now, user_id, point],
                )?;
            }
        }
    }
    Ok(())
}

async fn checkin_history(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<CheckinHistoryQuery>,
) -> Result<Json<Value>, AppError> {
    let start = match query.start_date.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(value) => Some(normalize_date(value)?),
        None => None,
    };
    let end = match query.end_date.as_deref().filter(|v| !v.trim().is_empty()) {
        Some(value) => Some(normalize_date(value)?),
        None => None,
    };
    if let (Some(start), Some(end)) = (&start, &end) {
        if start > end {
            return Err(AppError::bad_request("结束日期不能早于开始日"));
        }
    }

    let limit = query.limit.unwrap_or(200).clamp(1, 1000);
    let offset = query.offset.unwrap_or(0).max(0);

    let (items, total) = state
        .db
        .with_read_conn(|conn| {
            let total: i64 = conn.query_row(
                "SELECT COUNT(*)
                 FROM checkin_records c JOIN study_plans p ON p.id = c.plan_id
                 WHERE c.user_id = ?1 AND c.deleted_at IS NULL
                   AND (?2 IS NULL OR c.date >= ?2)
                   AND (?3 IS NULL OR c.date <= ?3)",
                params![user_id, start, end],
                |row| row.get(0),
            )?;
            let mut stmt = conn.prepare(
                "SELECT c.id, c.plan_id, p.name, c.status, c.study_duration, c.weak_points, c.remark, c.date, c.is_supplement, c.created_at
                 FROM checkin_records c JOIN study_plans p ON p.id = c.plan_id
                 WHERE c.user_id = ?1 AND c.deleted_at IS NULL
                   AND (?2 IS NULL OR c.date >= ?2)
                   AND (?3 IS NULL OR c.date <= ?3)
                 ORDER BY c.date DESC, c.created_at DESC
                 LIMIT ?4 OFFSET ?5",
            )?;
            let rows = stmt
                .query_map(params![user_id, start, end, limit, offset], |row| {
                    Ok(json!({
                        "id": row.get::<_, String>(0)?,
                        "planId": row.get::<_, String>(1)?,
                        "planName": row.get::<_, String>(2)?,
                        "status": row.get::<_, String>(3)?,
                        "studyDuration": row.get::<_, i64>(4)?,
                        "weakPoints": row.get::<_, Option<String>>(5)?,
                        "remark": row.get::<_, Option<String>>(6)?,
                        "date": row.get::<_, String>(7)?,
                        "isSupplement": row.get::<_, i64>(8)? != 0,
                        "createdAt": row.get::<_, String>(9)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok((rows, total))
        })
        .map_err(AppError::internal)?;

    let has_more = offset + (items.len() as i64) < total;
    Ok(Json(json!({ "items": items, "total": total, "hasMore": has_more })))
}

// ---------------------------------------------------------------------------
// 学习数据
// ---------------------------------------------------------------------------

async fn dashboard(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let today = db::today_str();
    let summary = state
        .db
        .with_read_conn(|conn| {
            let current_plans: i64 = conn.query_row(
                "SELECT COUNT(*) FROM study_plans WHERE user_id = ?1 AND status = 'in_progress' AND deleted_at IS NULL AND start_date <= ?2 AND end_date >= ?2",
                params![user_id, today],
                |row| row.get(0),
            )?;
            let overdue_tasks: i64 = conn.query_row(
                "SELECT COUNT(*) FROM study_plans WHERE user_id = ?1 AND status = 'in_progress' AND deleted_at IS NULL AND end_date < ?2",
                params![user_id, today],
                |row| row.get(0),
            )?;
            let completed_today: i64 = conn.query_row(
                "SELECT COUNT(*) FROM checkin_records c JOIN study_plans p ON p.id = c.plan_id
                 WHERE c.user_id = ?1 AND c.date = ?2 AND c.status = 'completed' AND c.deleted_at IS NULL AND p.deleted_at IS NULL
                   AND p.start_date <= ?2 AND p.end_date >= ?2",
                params![user_id, today],
                |row| row.get(0),
            )?;
            let checked_in_today: i64 = conn.query_row(
                "SELECT COUNT(DISTINCT c.plan_id) FROM checkin_records c JOIN study_plans p ON p.id = c.plan_id
                 WHERE c.user_id = ?1 AND c.date = ?2 AND c.deleted_at IS NULL AND p.deleted_at IS NULL
                   AND p.status = 'in_progress' AND p.start_date <= ?2 AND p.end_date >= ?2",
                params![user_id, today],
                |row| row.get(0),
            )?;
            let todo_today = (current_plans - checked_in_today).max(0);
            Ok(json!({
                "todoToday": todo_today,
                "completedToday": completed_today,
                "overdueTasks": overdue_tasks,
                "warningCount": overdue_tasks + todo_today,
            }))
        })
        .map_err(AppError::internal)?;
    Ok(Json(summary))
}

async fn progress(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(plan_id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let today = db::today_str();
    let result = state
        .db
        .with_read_conn(|conn| {
            let Some((plan_name, start_date, end_date)) = get_owned_plan_basic(conn, &user_id, &plan_id)? else {
                return Ok(None);
            };
            let total_days = db::diff_days_inclusive(&start_date, &end_date).max(1);
            let elapsed_days = db::diff_days_inclusive(&start_date, &today).clamp(0, total_days);
            let theoretical = (elapsed_days as f64 / total_days as f64 * 100.0).min(100.0);

            let mut stmt = conn.prepare(
                "SELECT date, status, study_duration FROM checkin_records
                 WHERE user_id = ?1 AND plan_id = ?2 AND deleted_at IS NULL AND date >= ?3 AND date <= ?4",
            )?;
            let mut map = std::collections::HashMap::<String, (String, i64)>::new();
            let rows = stmt.query_map(params![user_id, plan_id, start_date, end_date], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, i64>(2)?))
            })?;
            for row in rows {
                let (date, status, duration) = row?;
                map.insert(date, (status, duration));
            }
            let completed = map.values().filter(|(status, _)| status == "completed").count();
            let actual = (completed as f64 / total_days as f64 * 100.0).min(100.0);
            let daily_data: Vec<Value> = each_date(&start_date, &end_date)
                .into_iter()
                .map(|date| {
                    let entry = map.get(&date);
                    json!({
                        "date": date,
                        "completed": entry.map(|(status, _)| status == "completed").unwrap_or(false),
                        "studyDuration": entry.map(|(_, duration)| *duration).unwrap_or(0),
                    })
                })
                .collect();

            Ok(Some(json!({
                "planName": plan_name,
                "theoreticalProgress": round1(theoretical),
                "actualProgress": round1(actual),
                "totalDays": total_days,
                "completedDays": completed,
                "dailyData": daily_data,
            })))
        })
        .map_err(AppError::internal)?;

    let value = result.ok_or_else(|| AppError::not_found("计划不存在"))?;
    Ok(Json(value))
}

fn round1(value: f64) -> f64 {
    (value * 10.0).round() / 10.0
}

async fn weak_points(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let items = state
        .db
        .with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT id, name, category, frequency, level, status FROM weak_points
             WHERE user_id = ?1 AND deleted_at IS NULL ORDER BY frequency DESC, name ASC",
            )?;
            let rows = stmt
                .query_map(params![user_id], |row| {
                    Ok(json!({
                        "id": row.get::<_, String>(0)?,
                        "name": row.get::<_, String>(1)?,
                        "category": row.get::<_, String>(2)?,
                        "frequency": row.get::<_, i64>(3)?,
                        "level": row.get::<_, i64>(4)?,
                        "status": row.get::<_, String>(5)?,
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .map_err(AppError::internal)?;
    Ok(Json(json!({ "items": items })))
}

#[derive(Debug, Deserialize)]
pub struct OverviewQuery {
    pub days: Option<i64>,
}

/// `GET /api/data/overview?days=30` —— 学习数据总览：近 N 天每日时长、连续打卡、累计统计、错题/复习待办数。
async fn data_overview(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Query(query): Query<OverviewQuery>,
) -> Result<Json<Value>, AppError> {
    let days = query.days.unwrap_or(30).clamp(7, 90);
    let today = db::today_str();
    let today_date = chrono::NaiveDate::parse_from_str(&today, "%Y-%m-%d")
        .map_err(|e| AppError::internal(anyhow::anyhow!("invalid today: {e}")))?;
    let start = (today_date - chrono::Duration::days(days - 1))
        .format("%Y-%m-%d")
        .to_string();

    let overview = state
        .db
        .with_read_conn(|conn| {
            // 近 N 天打卡聚合
        let mut map = std::collections::HashMap::<String, (i64, bool)>::new();
        {
            let mut stmt = conn.prepare(
                "SELECT date, COALESCE(SUM(study_duration), 0), MAX(CASE WHEN status = 'completed' THEN 1 ELSE 0 END)
                 FROM checkin_records
                 WHERE user_id = ?1 AND deleted_at IS NULL AND date >= ?2
                 GROUP BY date",
            )?;
            let rows = stmt.query_map(params![user_id, start], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, i64>(2)? != 0,
                ))
            })?;
            for row in rows {
                let (date, minutes, completed) = row?;
                map.insert(date, (minutes, completed));
            }
        }
        let daily: Vec<Value> = db::each_date(&start, &today)
            .into_iter()
            .map(|date| {
                let entry = map.get(&date);
                json!({
                    "date": date,
                    "minutes": entry.map(|(m, _)| *m).unwrap_or(0),
                    "checkedIn": entry.is_some(),
                    "completed": entry.map(|(_, c)| *c).unwrap_or(false),
                })
            })
            .collect();

        // 连续打卡天数（今天没打卡则从昨天往前数）；总览是用户级跨计划统计，
        // 历史打卡记录保留，因此不按单个计划的起止日期裁剪（与计划列表/进度口径不同）。
        let mut all_dates = std::collections::HashSet::<String>::new();
        {
            let mut stmt = conn.prepare(
                "SELECT DISTINCT date FROM checkin_records WHERE user_id = ?1 AND deleted_at IS NULL",
            )?;
            let rows = stmt.query_map(params![user_id], |row| row.get::<_, String>(0))?;
            for row in rows {
                all_dates.insert(row?);
            }
        }
        let mut cursor = today_date;
        if !all_dates.contains(&today) {
            cursor = cursor - chrono::Duration::days(1);
        }
        let mut streak = 0_i64;
        while all_dates.contains(&cursor.format("%Y-%m-%d").to_string()) {
            streak += 1;
            cursor = cursor - chrono::Duration::days(1);
        }

        let (total_minutes, total_checkins, completed_checkins): (i64, i64, i64) = conn.query_row(
            "SELECT COALESCE(SUM(study_duration), 0), COUNT(*), COALESCE(SUM(CASE WHEN status = 'completed' THEN 1 ELSE 0 END), 0)
             FROM checkin_records WHERE user_id = ?1 AND deleted_at IS NULL",
            params![user_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let open_mistakes: i64 = conn.query_row(
            "SELECT COUNT(*) FROM mistake_records WHERE user_id = ?1 AND deleted_at IS NULL AND status = 'open'",
            params![user_id],
            |row| row.get(0),
        )?;
        let pending_reviews: i64 = conn.query_row(
            "SELECT COUNT(*) FROM review_records WHERE user_id = ?1 AND deleted_at IS NULL AND status = 'pending'",
            params![user_id],
            |row| row.get(0),
        )?;

            Ok(json!({
                "days": days,
                "daily": daily,
                "streak": streak,
                "totals": {
                    "totalMinutes": total_minutes,
                    "totalCheckins": total_checkins,
                    "completedCheckins": completed_checkins,
                    "openMistakes": open_mistakes,
                    "pendingReviews": pending_reviews,
                }
            }))
        })
        .map_err(AppError::internal)?;

    Ok(Json(overview))
}

#[derive(Debug, Deserialize)]
pub struct WeakPointStatusRequest {
    pub status: String,
}

/// `PUT /api/weak-point/{id}/status` —— 薄弱点标记：open（重新打开）/ resolved（已掌握）/ ignored（忽略）。
async fn update_weak_point_status(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
    Json(request): Json<WeakPointStatusRequest>,
) -> Result<Json<Value>, AppError> {
    if !["open", "resolved", "ignored"].contains(&request.status.as_str()) {
        return Err(AppError::bad_request("status 必须是 open / resolved / ignored 之一"));
    }
    let item = state.db.with(|conn| {
        let affected = conn.execute(
            "UPDATE weak_points SET status = ?1, updated_at = ?2 WHERE id = ?3 AND user_id = ?4 AND deleted_at IS NULL",
            params![request.status, db::now_iso(), id, user_id],
        )?;
        if affected == 0 {
            return Ok(None);
        }
        conn.query_row(
            "SELECT id, name, category, frequency, level, status FROM weak_points WHERE id = ?1",
            params![id],
            |row| {
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "name": row.get::<_, String>(1)?,
                    "category": row.get::<_, String>(2)?,
                    "frequency": row.get::<_, i64>(3)?,
                    "level": row.get::<_, i64>(4)?,
                    "status": row.get::<_, String>(5)?,
                }))
            },
        )
        .optional()
    })?;
    let item = item.ok_or_else(|| AppError::not_found("薄弱点不存在"))?;
    Ok(Json(item))
}

async fn overdue(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let today = db::today_str();
    let items = state
        .db
        .with_read_conn(|conn| {
            let mut stmt = conn.prepare(
                "SELECT p.id, p.name, p.end_date,
                    (SELECT MAX(c.date) FROM checkin_records c
                     WHERE c.plan_id = p.id AND c.user_id = p.user_id AND c.deleted_at IS NULL
                       AND c.date >= p.start_date AND c.date <= p.end_date)
             FROM study_plans p
             WHERE p.user_id = ?1 AND p.status = 'in_progress' AND p.deleted_at IS NULL AND p.end_date < ?2
             ORDER BY p.end_date ASC",
            )?;
            let rows = stmt
                .query_map(params![user_id, today], |row| {
                    let end_date: String = row.get(2)?;
                    Ok(json!({
                        "planId": row.get::<_, String>(0)?,
                        "planName": row.get::<_, String>(1)?,
                        "endDate": end_date,
                        "lastCheckinDate": row.get::<_, Option<String>>(3)?,
                        "overdueDays": db::diff_days(&end_date, &today).max(0),
                    }))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })
        .map_err(AppError::internal)?;
    Ok(Json(json!({ "items": items })))
}

// ---------------------------------------------------------------------------
// 消息
// ---------------------------------------------------------------------------

pub fn push_message_conn(
    conn: &Connection,
    user_id: &str,
    kind: &str,
    title: &str,
    content: &str,
    related_id: Option<&str>,
) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT INTO messages (id, user_id, type, title, content, read, related_id, created_at) VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6, ?7)",
        params![db::new_id(), user_id, kind, title, content, related_id, db::now_iso()],
    )?;
    Ok(())
}

/// 惰性生成「到期提醒」：拉取消息列表时按当天状态补齐（逾期任务 / 今日复习 / 今日未打卡 / 计划即将到期 / 计划已到期）。
///
/// 不引入后台定时器：桌面应用不常驻也不会堆积历史提醒；去重键写在 `related_id`，同一事件同一日期只生成一条。
fn generate_due_reminders(
    conn: &Connection,
    user_id: &str,
    prefs: &crate::settings::StudyPrefs,
) -> rusqlite::Result<usize> {
    // 关闭学习提醒后不再生成新消息（已有消息仍可正常查看）。
    if !prefs.reminders_enabled {
        return Ok(0);
    }
    let today = db::today_str();
    let now = db::now_iso();
    let mut created = 0usize;
    // 每日类提醒（逾期 / 复习 / 打卡 / 即将到期）只在本地时间到达设定时刻后生成；
    // 「计划已到期」属于异常状态，任何时间都提醒。
    let after_reminder_time = chrono::Local::now()
        .format("%H:%M")
        .to_string()
        .as_str()
        >= prefs.reminder_time.as_str();

    let mut push_once = |title: &str, content: &str, related_id: &str| -> rusqlite::Result<()> {
        let exists: i64 = conn.query_row(
            "SELECT COUNT(*) FROM messages
             WHERE user_id = ?1 AND type = 'reminder' AND related_id = ?2 AND deleted_at IS NULL",
            params![user_id, related_id],
            |row| row.get(0),
        )?;
        if exists == 0 {
            conn.execute(
                "INSERT INTO messages (id, user_id, type, title, content, read, related_id, created_at)
                 VALUES (?1, ?2, 'reminder', ?3, ?4, 0, ?5, ?6)",
                params![db::new_id(), user_id, title, content, related_id, now],
            )?;
            created += 1;
        }
        Ok(())
    };

    if after_reminder_time {
    // 1) 逾期未完成的任务（每个任务每天最多一条，最多列 10 条）。
    let overdue_tasks: Vec<(String, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT t.id, t.title, t.task_date FROM plan_tasks t
             JOIN study_plans p ON p.id = t.plan_id AND p.deleted_at IS NULL
             WHERE t.user_id = ?1 AND t.deleted_at IS NULL AND t.completed = 0
               AND t.task_date IS NOT NULL AND t.task_date <> '' AND t.task_date < ?2
             ORDER BY t.task_date ASC LIMIT 10",
        )?;
        let rows = stmt.query_map(params![user_id, today], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (task_id, title, task_date) in &overdue_tasks {
        let days = db::diff_days(task_date, &today).max(1);
        push_once(
            "有任务逾期未完成",
            &format!("任务「{title}」原定 {task_date} 完成，已逾期 {days} 天，可在学习计划里勾选或调整日期。"),
            &format!("task-overdue:{task_id}:{today}"),
        )?;
    }

    // 2) 今日到期 / 已逾期的复习任务（每天一条汇总）。
    let (due_total, due_overdue): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(SUM(CASE WHEN review_date < ?2 THEN 1 ELSE 0 END), 0)
         FROM review_records
         WHERE user_id = ?1 AND deleted_at IS NULL AND status = 'pending' AND review_date <= ?2",
        params![user_id, today],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if due_total > 0 {
        let overdue_part = if due_overdue > 0 {
            format!("，其中 {due_overdue} 个已逾期")
        } else {
            String::new()
        };
        push_once(
            "今日复习提醒",
            &format!("今天有 {due_total} 个复习任务待完成{overdue_part}，完成后在复习计划里勾选。"),
            &format!("review-due:{today}"),
        )?;
    }

    // 3) 今日尚未打卡的进行中计划（每天一条汇总）。
    let pending_checkin: i64 = conn.query_row(
        "SELECT COUNT(*) FROM study_plans p
         WHERE p.user_id = ?1 AND p.status = 'in_progress' AND p.deleted_at IS NULL
           AND p.start_date <= ?2 AND p.end_date >= ?2
           AND NOT EXISTS (
             SELECT 1 FROM checkin_records c
             WHERE c.plan_id = p.id AND c.user_id = p.user_id AND c.date = ?2 AND c.deleted_at IS NULL
           )",
        params![user_id, today],
        |row| row.get(0),
    )?;
    if pending_checkin > 0 {
        push_once(
            "今日打卡提醒",
            &format!("今天有 {pending_checkin} 个进行中的学习计划还没有打卡，学完记得完成今日打卡。"),
            &format!("checkin-today:{today}"),
        )?;
    }

    } // end after_reminder_time

    // 4) 进行中的计划：3 天内结束 / 已到期仍未结束（每个计划只提醒一次）。
    let ending_or_expired: Vec<(String, String, String)> = {
        let mut stmt = conn.prepare(
            "SELECT id, name, end_date FROM study_plans
             WHERE user_id = ?1 AND status = 'in_progress' AND deleted_at IS NULL
               AND end_date <= date(?2, '+3 day')
             ORDER BY end_date ASC",
        )?;
        let rows = stmt.query_map(params![user_id, today], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    for (plan_id, name, end_date) in &ending_or_expired {
        if end_date.as_str() < today.as_str() {
            push_once(
                "学习计划已到期",
                &format!("「{name}」原定 {end_date} 结束，目前状态仍是进行中，可在学习计划里标记完成或调整期限。"),
                &format!("plan-expired:{plan_id}"),
            )?;
        } else if after_reminder_time {
            let left = db::diff_days(&today, end_date).max(0);
            let when = if left == 0 {
                "今天结束".to_string()
            } else {
                format!("{left} 天后（{end_date}）结束")
            };
            push_once(
                "学习计划即将到期",
                &format!("「{name}」将于{when}，记得检查剩余任务与打卡进度。"),
                &format!("plan-ending:{plan_id}"),
            )?;
        }
    }

    if created > 0 {
        tracing::info!(user = %user_id, created, "due reminders generated");
    }
    Ok(created)
}

async fn list_messages(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    let prefs = crate::settings::load_study_prefs(&state.db);
    let items = state.db.with(|conn| {
        generate_due_reminders(conn, &user_id, &prefs)?;
        let mut stmt = conn.prepare(
            "SELECT id, type, title, content, read, related_id, created_at FROM messages
             WHERE user_id = ?1 AND deleted_at IS NULL ORDER BY created_at DESC LIMIT 100",
        )?;
        let rows = stmt
            .query_map(params![user_id], |row| {
                Ok(json!({
                    "id": row.get::<_, String>(0)?,
                    "type": row.get::<_, String>(1)?,
                    "title": row.get::<_, String>(2)?,
                    "content": row.get::<_, String>(3)?,
                    "read": row.get::<_, i64>(4)? != 0,
                    "relatedId": row.get::<_, Option<String>>(5)?,
                    "createdAt": row.get::<_, String>(6)?,
                }))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(rows)
    })?;
    Ok(Json(json!({ "items": items })))
}

async fn read_all_messages(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
) -> Result<Json<Value>, AppError> {
    state.db.with(|conn| {
        conn.execute("UPDATE messages SET read = 1 WHERE user_id = ?1", params![user_id])
    })?;
    Ok(Json(json!({ "message": "全部已读" })))
}

async fn read_message(
    AuthUser { id: user_id, .. }: AuthUser,
    State(state): State<AppState>,
    Path(id): Path<String>,
) -> Result<Json<Value>, AppError> {
    let affected = state.db.with(|conn| {
        conn.execute(
            "UPDATE messages SET read = 1 WHERE id = ?1 AND user_id = ?2",
            params![id, user_id],
        )
    })?;
    if affected == 0 {
        return Err(AppError::not_found("消息不存在"));
    }
    Ok(Json(json!({ "message": "已读" })))
}
#[cfg(test)]
#[allow(unused_must_use)]
mod tests {
    use super::*;
    use crate::test_util::{test_auth_user, test_state};
    use axum::extract::{Path, Query, State};

    fn plan_req(name: &str, start: &str, end: &str) -> CreatePlanRequest {
        CreatePlanRequest {
            name: name.to_string(),
            start_date: start.to_string(),
            end_date: end.to_string(),
            daily_tasks: "复习高数".to_string(),
            knowledge_tags: "导数".to_string(),
        }
    }

    #[tokio::test]
    async fn plan_task_checkin_flow_updates_weak_points_and_messages() {
        let state = test_state();
        let auth = test_auth_user();
        let today = db::today_str();

        // 新建计划
        let Json(plan) = create_plan(
            auth.clone(),
            State(state.clone()),
            Json(plan_req("期末冲刺", &today, &today)),
        )
        .await
        .expect("create plan");
        let plan_id = plan["id"].as_str().unwrap().to_string();

        // 新建两个任务 → 完成第一个 → 排序（把第二个放到最前）
        let Json(t1) = create_task(
            auth.clone(),
            State(state.clone()),
            Json(CreateTaskRequest {
                plan_id: plan_id.clone(),
                title: "第一章".to_string(),
                description: None,
                task_date: Some(today.clone()),
                sort_order: Some(1),
            }),
        )
        .await
        .expect("task 1");
        let Json(t2) = create_task(
            auth.clone(),
            State(state.clone()),
            Json(CreateTaskRequest {
                plan_id: plan_id.clone(),
                title: "第二章".to_string(),
                description: None,
                task_date: Some(today.clone()),
                sort_order: Some(2),
            }),
        )
        .await
        .expect("task 2");
        let t1_id = t1["id"].as_str().unwrap().to_string();
        let t2_id = t2["id"].as_str().unwrap().to_string();

        complete_task(auth.clone(), State(state.clone()), Path(t1_id.clone()))
            .await
            .expect("complete task");
        sort_tasks(
            auth.clone(),
            State(state.clone()),
            Json(SortTasksRequest {
                items: vec![
                    SortTaskItem { id: t2_id.clone(), sort_order: 1 },
                    SortTaskItem { id: t1_id.clone(), sort_order: 2 },
                ],
            }),
        )
        .await
        .expect("sort tasks");

        let Json(tasks) = list_tasks(
            auth.clone(),
            State(state.clone()),
            Query(TaskListQuery {
                plan_id: Some(plan_id.clone()),
                task_date: None,
                completed: None,
            }),
        )
        .await
        .expect("list tasks");
        let items = tasks["items"].as_array().unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0]["id"], t2_id.as_str(), "排序后第二章应排在前面");
        assert_eq!(items[1]["completed"], true);

        // 打卡：写入记录并累加薄弱点
        let Json(checkin) = submit_checkin(
            auth.clone(),
            State(state.clone()),
            Json(SubmitCheckinRequest {
                plan_id: plan_id.clone(),
                status: "completed".to_string(),
                study_duration: Some(90),
                weak_points: Some("泰勒展开, 极限计算".to_string()),
                remark: Some("状态不错".to_string()),
            }),
        )
        .await
        .expect("submit checkin");
        assert_eq!(checkin["status"], "completed");
        assert_eq!(checkin["studyDuration"], 90);

        let Json(today_res) = today_tasks(auth.clone(), State(state.clone()))
            .await
            .expect("today tasks");
        assert_eq!(today_res["items"][0]["checkedIn"], true);

        let Json(wp) = weak_points(auth.clone(), State(state.clone()))
            .await
            .expect("weak points");
        let wp_text = wp.to_string();
        assert!(wp_text.contains("泰勒展开"));
        assert!(wp_text.contains("极限计算"));

        // 计划改为暂停 → 写入一条 system 消息
        update_plan_status(
            auth.clone(),
            State(state.clone()),
            Path(plan_id.clone()),
            Json(StatusRequest { status: "paused".to_string() }),
        )
        .await
        .expect("pause plan");

        let Json(msgs) = list_messages(auth.clone(), State(state.clone()))
            .await
            .expect("messages");
        let titles: Vec<String> = msgs["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["title"].as_str().unwrap_or_default().to_string())
            .collect();
        assert!(titles.iter().any(|t| t == "计划状态已更新"), "titles={titles:?}");
    }

    #[tokio::test]
    async fn reminders_cover_overdue_review_checkin_and_are_deduplicated_per_day() {
        let state = test_state();
        let auth = test_auth_user();
        let today = db::today_str();
        let yesterday = (chrono::Local::now() - chrono::Duration::days(1))
            .format("%Y-%m-%d")
            .to_string();

        // 把提醒时刻设为 00:00，保证任何运行时刻都已过提醒时间（默认 20:00 会让白天跑测试失败）。
        state
            .db
            .with(|conn| {
                conn.execute(
                    "INSERT INTO app_settings (key, value, updated_at) VALUES (?1, ?2, ?3)
                     ON CONFLICT(key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at",
                    params![
                        crate::settings::SETTINGS_KEY_STUDY_PREFS,
                        r#"{"remindersEnabled":true,"reminderTime":"00:00","focusMinutes":60}"#,
                        db::now_iso()
                    ],
                )
            })
            .expect("set study prefs");

        // 计划：昨天开始、今天结束（→ 今日未打卡提醒 + 即将到期提醒）
        let Json(plan) = create_plan(
            auth.clone(),
            State(state.clone()),
            Json(plan_req("高数强化", &yesterday, &today)),
        )
        .await
        .expect("create plan");
        let plan_id = plan["id"].as_str().unwrap().to_string();

        // 逾期任务：截止日期为昨天且未完成（→ 逾期任务提醒）
        create_task(
            auth.clone(),
            State(state.clone()),
            Json(CreateTaskRequest {
                plan_id: plan_id.clone(),
                title: "第一章习题".to_string(),
                description: None,
                task_date: Some(yesterday.clone()),
                sort_order: Some(1),
            }),
        )
        .await
        .expect("create overdue task");

        // 今日到期复习（直接写库，避免跨模块依赖）
        state
            .db
            .with(|conn| {
                conn.execute(
                    "INSERT INTO review_records (id, user_id, plan_id, title, content, weak_points, action_items, review_date, status, created_at, updated_at)
                     VALUES ('r-1', ?1, ?2, '极限复盘', '复盘极限计算', NULL, NULL, ?3, 'pending', ?3, ?3)",
                    params![auth.id, plan_id, today],
                )
            })
            .expect("insert review");

        let Json(first) = list_messages(auth.clone(), State(state.clone()))
            .await
            .expect("first list");
        let first_items = first["items"].as_array().unwrap();
        let reminder_types: Vec<&str> = first_items
            .iter()
            .filter(|m| m["type"] == "reminder")
            .map(|m| m["title"].as_str().unwrap())
            .collect();
        assert!(reminder_types.contains(&"有任务逾期未完成"), "titles={reminder_types:?}");
        assert!(reminder_types.contains(&"今日复习提醒"), "titles={reminder_types:?}");
        assert_eq!(
            reminder_types.iter().filter(|t| **t == "今日打卡提醒").count(),
            1,
            "今日未打卡提醒应恰好一条"
        );
        let count_first = first_items.len();

        // 同一天再次拉取：不能重复生成
        let Json(second) = list_messages(auth.clone(), State(state.clone()))
            .await
            .expect("second list");
        assert_eq!(second["items"].as_array().unwrap().len(), count_first);

        // 其他用户的提醒互不影响
        let other = AuthUser {
            id: "another-user".to_string(),
            username: "other".to_string(),
            nickname: "other".to_string(),
        };
        let Json(other_msgs) = list_messages(other, State(state.clone()))
            .await
            .expect("other user's messages");
        assert!(other_msgs["items"].as_array().unwrap().is_empty());
    }

    #[tokio::test]
    async fn checkin_rejects_dates_outside_plan_range_and_invalid_status() {
        let state = test_state();
        let auth = test_auth_user();
        let today = db::today_str();
        let future = (chrono::Local::now() + chrono::Duration::days(5))
            .format("%Y-%m-%d")
            .to_string();

        let Json(plan) = create_plan(
            auth.clone(),
            State(state.clone()),
            Json(plan_req("短期计划", &today, &today)),
        )
        .await
        .unwrap();
        let plan_id = plan["id"].as_str().unwrap().to_string();

        // 补未来日期的卡：拒绝
        let future_supplement = supplement_checkin(
            auth.clone(),
            State(state.clone()),
            Json(SupplementCheckinRequest {
                plan_id: plan_id.clone(),
                status: "completed".to_string(),
                study_duration: Some(30),
                weak_points: None,
                remark: None,
                date: future,
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(future_supplement, AppError::BadRequest(_)));

        // 非法状态：拒绝
        let bad_status = submit_checkin(
            auth.clone(),
            State(state.clone()),
            Json(SubmitCheckinRequest {
                plan_id: plan_id.clone(),
                status: "done".to_string(),
                study_duration: None,
                weak_points: None,
                remark: None,
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(bad_status, AppError::BadRequest(_)));
    }

    #[tokio::test]
    async fn shortening_plan_dates_filters_progress_without_deleting_history() {
        let state = test_state();
        let auth = test_auth_user();
        let today = db::today_str();
        let yesterday = (chrono::Local::now() - chrono::Duration::days(1))
            .format("%Y-%m-%d")
            .to_string();
        let two_days_ago = (chrono::Local::now() - chrono::Duration::days(2))
            .format("%Y-%m-%d")
            .to_string();

        let Json(plan) = create_plan(
            auth.clone(),
            State(state.clone()),
            Json(plan_req("周期调整", &two_days_ago, &today)),
        )
        .await
        .expect("create plan");
        let plan_id = plan["id"].as_str().unwrap().to_string();
        for (index, date) in [&two_days_ago, &yesterday, &today].iter().enumerate() {
            state
                .db
                .with(|conn| {
                    conn.execute(
                        "INSERT INTO checkin_records
                         (id, user_id, plan_id, status, study_duration, date, created_at, updated_at)
                         VALUES (?1, ?2, ?3, 'completed', 60, ?4, '2026-01-01', '2026-01-01')",
                        params![format!("c-{index}"), auth.id, plan_id, date],
                    )
                })
                .expect("insert checkin");
        }

        let Json(before) = progress(
            auth.clone(),
            State(state.clone()),
            Path(plan_id.clone()),
        )
        .await
        .expect("progress before");
        assert_eq!(before["completedDays"], 3);
        assert_eq!(before["actualProgress"], 100.0);

        // 缩短为「今天一天」：计划列表与进度统计只计当前范围内的打卡。
        update_plan(
            auth.clone(),
            State(state.clone()),
            Path(plan_id.clone()),
            Json(UpdatePlanRequest {
                name: None,
                start_date: Some(today.clone()),
                end_date: Some(today.clone()),
                daily_tasks: None,
                knowledge_tags: None,
            }),
        )
        .await
        .expect("shorten plan");

        let Json(updated_plan) = get_plan(auth.clone(), State(state.clone()), Path(plan_id.clone()))
            .await
            .expect("get plan");
        assert_eq!(updated_plan["completedDays"], 1, "计划列表应只统计当前周期内打卡");
        let Json(list) = list_plans(
            auth.clone(),
            State(state.clone()),
            Query(PlanListQuery { status: None }),
        )
        .await
        .expect("list plans");
        assert_eq!(list["items"][0]["completedDays"], 1);

        let Json(after) = progress(
            auth.clone(),
            State(state.clone()),
            Path(plan_id.clone()),
        )
        .await
        .expect("progress after");
        assert_eq!(after["totalDays"], 1);
        assert_eq!(after["completedDays"], 1);
        assert_eq!(after["actualProgress"], 100.0);
        assert_eq!(after["dailyData"].as_array().unwrap().len(), 1);
        assert_eq!(after["dailyData"][0]["date"], today);

        // 历史打卡记录本身不删除，仍可在打卡历史中查看。
        let raw_count: i64 = state
            .db
            .with(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM checkin_records WHERE user_id = ?1 AND plan_id = ?2",
                    params![auth.id, plan_id],
                    |row| row.get(0),
                )
            })
            .expect("count checkins");
        assert_eq!(raw_count, 3);
        let Json(history) = checkin_history(
            auth.clone(),
            State(state.clone()),
            Query(CheckinHistoryQuery {
                start_date: None,
                end_date: None,
                limit: None,
                offset: None,
            }),
        )
        .await
        .expect("checkin history");
        assert_eq!(history["total"], 3);

        // 把计划结束日改到昨天：今天的打卡不计入看板与逾期计划的最近打卡日。
        update_plan(
            auth.clone(),
            State(state.clone()),
            Path(plan_id.clone()),
            Json(UpdatePlanRequest {
                name: None,
                start_date: Some(two_days_ago.clone()),
                end_date: Some(yesterday.clone()),
                daily_tasks: None,
                knowledge_tags: None,
            }),
        )
        .await
        .expect("end plan yesterday");
        let Json(board) = dashboard(auth.clone(), State(state.clone()))
            .await
            .expect("dashboard");
        assert_eq!(board["completedToday"], 0);
        assert_eq!(board["todoToday"], 0);
        let Json(overdue_list) = overdue(auth.clone(), State(state.clone()))
            .await
            .expect("overdue");
        assert_eq!(overdue_list["items"][0]["lastCheckinDate"], yesterday);
    }

    /// 读取某计划当天打卡记录的薄弱点原文与记录条数。
    fn record_weak_points(
        state: &AppState,
        user_id: &str,
        plan_id: &str,
    ) -> (Option<String>, i64) {
        state
            .db
            .with(|conn| {
                conn.query_row(
                    "SELECT weak_points, COUNT(*) FROM checkin_records
                     WHERE user_id = ?1 AND plan_id = ?2 AND deleted_at IS NULL",
                    params![user_id, plan_id],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
            })
            .expect("query checkin record")
    }

    /// 读取用户薄弱点表的 `名称 -> 频率` 映射。
    fn weak_point_frequencies(state: &AppState, user_id: &str) -> Vec<(String, i64)> {
        state
            .db
            .with(|conn| {
                let mut stmt = conn
                    .prepare("SELECT name, frequency FROM weak_points WHERE user_id = ?1 AND deleted_at IS NULL")?;
                let rows = stmt
                    .query_map(params![user_id], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows)
            })
            .expect("query weak point frequencies")
    }

    fn checkin_request(plan_id: &str, weak_points: Option<&str>) -> SubmitCheckinRequest {
        SubmitCheckinRequest {
            plan_id: plan_id.to_string(),
            status: "completed".to_string(),
            study_duration: Some(60),
            weak_points: weak_points.map(str::to_string),
            remark: None,
        }
    }

    #[tokio::test]
    async fn checkin_overwrite_chain_adjusts_weak_points_without_residue() {
        let state = test_state();
        let auth = test_auth_user();
        let today = db::today_str();

        let Json(plan) = create_plan(
            auth.clone(),
            State(state.clone()),
            Json(plan_req("覆盖打卡", &today, &today)),
        )
        .await
        .expect("create plan");
        let plan_id = plan["id"].as_str().unwrap().to_string();

        // 连续三次覆盖：A = 泰勒展开, 极限计算 → B = 泰勒展开, 积分技巧 → C = 积分技巧, 级数收敛。
        save_checkin(
            &state.db,
            &auth.id,
            checkin_request(&plan_id, Some("泰勒展开, 极限计算")),
            None,
            false,
        )
        .await
        .expect("checkin A");
        save_checkin(
            &state.db,
            &auth.id,
            checkin_request(&plan_id, Some("泰勒展开, 积分技巧")),
            None,
            false,
        )
        .await
        .expect("checkin B");
        save_checkin(
            &state.db,
            &auth.id,
            checkin_request(&plan_id, Some("积分技巧, 级数收敛")),
            None,
            false,
        )
        .await
        .expect("checkin C");

        // 打卡记录只保留最后一次的薄弱点，且当天仅一条记录。
        let (record_raw, record_count) = record_weak_points(&state, &auth.id, &plan_id);
        assert_eq!(record_count, 1, "同一天覆盖更新不应产生重复记录");
        let record_points: std::collections::HashSet<String> =
            db::parse_weak_points(record_raw.as_deref().unwrap_or_default())
                .into_iter()
                .collect();
        assert_eq!(
            record_points,
            std::collections::HashSet::from(["积分技巧".to_string(), "级数收敛".to_string()]),
            "打卡记录应为最后一次提交的薄弱点"
        );

        // 薄弱点表频率与最终记录完全一致：C 中各项频率 1；中间值 B / 旧值 A 不得残留计数。
        let freq: std::collections::HashMap<String, i64> =
            weak_point_frequencies(&state, &auth.id).into_iter().collect();
        for name in ["积分技巧", "级数收敛"] {
            assert_eq!(freq.get(name), Some(&1), "最终记录项 `{name}` 频率应为 1");
        }
        for name in ["泰勒展开", "极限计算"] {
            assert_eq!(freq.get(name), Some(&0), "被替换的旧项 `{name}` 不应残留计数");
        }
        // 任何不在最终记录集合里的薄弱点都不应有正频率。
        for (name, frequency) in &freq {
            if !record_points.contains(name) {
                assert_eq!(*frequency, 0, "残留薄弱点 `{name}` 频率应为 0");
            }
        }
    }

    #[tokio::test]
    async fn concurrent_checkins_serialize_and_keep_weak_points_consistent() {
        let state = test_state();
        let auth = test_auth_user();
        let today = db::today_str();

        let Json(plan) = create_plan(
            auth.clone(),
            State(state.clone()),
            Json(plan_req("并发打卡", &today, &today)),
        )
        .await
        .expect("create plan");
        let plan_id = plan["id"].as_str().unwrap().to_string();

        // 基线打卡 A，随后两个请求并发覆盖为 B / C。
        save_checkin(
            &state.db,
            &auth.id,
            checkin_request(&plan_id, Some("极限计算")),
            None,
            false,
        )
        .await
        .expect("baseline checkin");

        let state_b = state.clone();
        let plan_id_b = plan_id.clone();
        let auth_b = auth.id.clone();
        let task_b = tokio::spawn(async move {
            save_checkin(
                &state_b.db,
                &auth_b,
                checkin_request(&plan_id_b, Some("泰勒展开, 积分技巧")),
                None,
                false,
            )
            .await
        });
        let state_c = state.clone();
        let plan_id_c = plan_id.clone();
        let auth_c = auth.id.clone();
        let task_c = tokio::spawn(async move {
            save_checkin(
                &state_c.db,
                &auth_c,
                checkin_request(&plan_id_c, Some("积分技巧, 级数收敛")),
                None,
                false,
            )
            .await
        });

        let (res_b, res_c) = (task_b.await.expect("join B"), task_c.await.expect("join C"));
        res_b.expect("checkin B succeeds");
        res_c.expect("checkin C succeeds");

        // 无论哪个请求后提交，打卡记录与薄弱点表必须一致：记录集合内频率 1，其余被触碰过的项频率 0。
        let (record_raw, record_count) = record_weak_points(&state, &auth.id, &plan_id);
        assert_eq!(record_count, 1, "并发覆盖不应产生重复打卡记录");
        let record_points: std::collections::HashSet<String> =
            db::parse_weak_points(record_raw.as_deref().unwrap_or_default())
                .into_iter()
                .collect();
        let freq: std::collections::HashMap<String, i64> =
            weak_point_frequencies(&state, &auth.id).into_iter().collect();

        for name in &record_points {
            assert_eq!(freq.get(name), Some(&1), "记录项 `{name}` 频率应为 1");
        }
        for name in ["泰勒展开", "级数收敛", "极限计算"] {
            if !record_points.contains(name) {
                assert_eq!(freq.get(name), Some(&0), "被替换项 `{name}` 不应残留计数");
            }
        }
        for (name, frequency) in &freq {
            if !record_points.contains(name) {
                assert_eq!(*frequency, 0, "残留薄弱点 `{name}` 频率应为 0");
            }
        }
    }
}
