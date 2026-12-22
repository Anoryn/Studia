//! 本地账号：注册 / 登录 / 当前用户 / 退出（Argon2id + 不透明会话令牌）。

use argon2::password_hash::{rand_core::OsRng, SaltString};
use argon2::{Argon2, PasswordHash, PasswordHasher, PasswordVerifier};
use axum::{
    extract::FromRequestParts,
    http::{header::AUTHORIZATION, request::Parts, HeaderMap},
    routing::{delete, get, post, put},
    Json, Router,
};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{
    db::{self, Db},
    error::AppError,
    state::AppState,
};

const SESSION_DAYS: i64 = 30;

/// 通过 Bearer Token 解析出的当前登录用户。
#[derive(Debug, Clone)]
pub struct AuthUser {
    pub id: String,
    pub username: String,
    pub nickname: String,
}

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = AppError;

    async fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> Result<Self, Self::Rejection> {
        let token = bearer_token(&parts.headers)
            .ok_or_else(|| AppError::unauthorized("未登录：缺少 Authorization Bearer 令牌"))?;

        let now = db::now_iso();
        let user = state
            .db
            .with(|conn| {
                conn.query_row(
                    "SELECT u.id, u.username, u.nickname
                     FROM sessions s JOIN users u ON u.id = s.user_id
                     WHERE s.token = ?1 AND s.expires_at > ?2 AND u.is_disabled = 0",
                    params![token, now],
                    |row| {
                        Ok(AuthUser {
                            id: row.get(0)?,
                            username: row.get(1)?,
                            nickname: row.get(2)?,
                        })
                    },
                )
                .optional()
            })?
            .ok_or_else(|| AppError::unauthorized("登录已过期，请重新登录"))?;

        Ok(user)
    }
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    let raw = headers.get(AUTHORIZATION)?.to_str().ok()?.trim();
    let token = raw
        .strip_prefix("Bearer ")
        .or_else(|| raw.strip_prefix("bearer "))?
        .trim();
    (!token.is_empty()).then(|| token.to_string())
}

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/auth/register", post(register))
        .route("/api/auth/login", post(login))
        .route("/api/user/info", get(user_info))
        .route("/api/user/profile", put(update_profile))
        .route("/api/user/logout", post(logout))
        .route("/api/user/password", put(change_password))
        .route("/api/user/account", delete(delete_account))
}

/// 注销账号时需要清空的用户数据表（按 user_id 归属）。
const USER_OWNED_TABLES: [&str; 11] = [
    "sessions",
    "study_plans",
    "plan_tasks",
    "checkin_records",
    "weak_points",
    "ai_chats",
    "ai_diagnoses",
    "messages",
    "mistake_records",
    "review_records",
    "chat_sessions",
];

#[derive(Debug, Deserialize)]
pub struct ChangePasswordRequest {
    pub old_password: String,
    pub new_password: String,
}

#[derive(Debug, Deserialize)]
pub struct DeleteAccountRequest {
    pub password: String,
}

/// 校验当前用户的密码；不匹配返回 400 便于设置页直接提示。
async fn verify_user_password(state: &AppState, user_id: &str, password: &str) -> Result<(), AppError> {
    if password.is_empty() {
        return Err(AppError::bad_request("请输入当前密码"));
    }
    let stored: Option<String> = state.db.with(|conn| {
        conn.query_row(
            "SELECT password_hash FROM users WHERE id = ?1",
            params![user_id],
            |row| row.get(0),
        )
        .optional()
    })?;
    let Some(stored) = stored else {
        return Err(AppError::unauthorized("账号不存在或已注销"));
    };
    if !verify_password(password.to_string(), stored).await? {
        return Err(AppError::bad_request("当前密码不正确"));
    }
    Ok(())
}

/// 修改密码：校验旧密码 → 更新哈希 → 保留当前设备会话，其他设备会话全部失效。
async fn change_password(
    AuthUser { id, .. }: AuthUser,
    headers: HeaderMap,
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(request): Json<ChangePasswordRequest>,
) -> Result<Json<Value>, AppError> {
    verify_user_password(&state, &id, &request.old_password).await?;
    validate_password(&request.new_password)?;
    if request.new_password == request.old_password {
        return Err(AppError::bad_request("新密码不能与当前密码相同"));
    }
    let hash = hash_password(request.new_password).await?;
    let now = db::now_iso();
    let current_token = bearer_token(&headers);
    state.db.with(|conn| {
        conn.execute(
            "UPDATE users SET password_hash = ?1, updated_at = ?2 WHERE id = ?3",
            params![hash, now, id],
        )?;
        match &current_token {
            Some(token) => conn.execute(
                "DELETE FROM sessions WHERE user_id = ?1 AND token <> ?2",
                params![id, token],
            ),
            None => conn.execute("DELETE FROM sessions WHERE user_id = ?1", params![id]),
        }?;
        Ok(())
    })?;
    tracing::info!("password updated; other sessions revoked");
    Ok(Json(json!({ "message": "密码已修改，其他设备需重新登录" })))
}

/// 注销账号：密码确认后在单个事务内删除该用户的全部数据与账号本身。
async fn delete_account(
    AuthUser { id, .. }: AuthUser,
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(request): Json<DeleteAccountRequest>,
) -> Result<Json<Value>, AppError> {
    verify_user_password(&state, &id, &request.password).await?;
    state.db.with(|conn| {
        conn.execute_batch("BEGIN IMMEDIATE")?;
        let outcome = (|| -> rusqlite::Result<()> {
            for table in USER_OWNED_TABLES {
                conn.execute(&format!("DELETE FROM {table} WHERE user_id = ?1"), params![id])?;
            }
            conn.execute("DELETE FROM users WHERE id = ?1", params![id])?;
            Ok(())
        })();
        match outcome {
            Ok(()) => conn.execute_batch("COMMIT"),
            Err(error) => {
                let _ = conn.execute_batch("ROLLBACK");
                Err(error)
            }
        }
    })?;
    tracing::info!("account deleted with all owned data");
    Ok(Json(json!({ "message": "账号已注销，所有数据已删除" })))
}

#[derive(Debug, Deserialize)]
pub struct RegisterRequest {
    pub username: String,
    pub password: String,
    #[serde(default)]
    pub nickname: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct LoginRequest {
    pub username: String,
    pub password: String,
}

#[derive(Debug, Deserialize)]
pub struct UpdateProfileRequest {
    pub nickname: Option<String>,
    pub avatar_url: Option<String>,
}

async fn register(
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(request): Json<RegisterRequest>,
) -> Result<Json<Value>, AppError> {
    let username = request.username.trim().to_string();
    let password = request.password;
    let nickname = request
        .nickname
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&username)
        .to_string();

    validate_credentials(&username, &password)?;

    let existing: Option<String> = state.db.with(|conn| {
        conn.query_row(
            "SELECT id FROM users WHERE username = ?1",
            params![username],
            |row| row.get(0),
        )
        .optional()
    })?;
    if existing.is_some() {
        return Err(AppError::bad_request("用户名已存在"));
    }

    let hash = hash_password(password).await?;
    let id = db::new_id();
    let now = db::now_iso();

    let inserted = state.db.with(|conn| {
        conn.execute(
            "INSERT INTO users (id, username, password_hash, nickname, avatar_url, role, is_disabled, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, NULL, 'user', 0, ?5, ?5)",
            params![id, username, hash, nickname, now],
        )
    });
    if let Err(error) = inserted {
        let message = error_message(&error);
        if message.contains("UNIQUE") {
            return Err(AppError::bad_request("用户名已存在"));
        }
        return Err(error);
    }

    let token = issue_session(&state.db, &id)?;
    tracing::info!(username = %username, "local account registered");
    Ok(Json(auth_payload(&token, &id, &username, &nickname, None)))
}

async fn login(
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(request): Json<LoginRequest>,
) -> Result<Json<Value>, AppError> {
    let username = request.username.trim().to_string();

    let row: Option<(String, String, String, String, Option<String>, i64)> = state.db.with(|conn| {
        conn.query_row(
            "SELECT id, username, password_hash, nickname, avatar_url, is_disabled FROM users WHERE username = ?1",
            params![username],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            },
        )
        .optional()
    })?;

    let Some((id, username, password_hash, nickname, avatar_url, disabled)) = row else {
        return Err(AppError::unauthorized("用户名或密码错误"));
    };
    if disabled != 0 {
        return Err(AppError::unauthorized("账号已被禁用"));
    }
    if !verify_password(request.password, password_hash).await? {
        return Err(AppError::unauthorized("用户名或密码错误"));
    }

    let token = issue_session(&state.db, &id)?;
    Ok(Json(auth_payload(
        &token,
        &id,
        &username,
        &nickname,
        avatar_url.as_deref(),
    )))
}

async fn user_info(
    AuthUser {
        id,
        username,
        nickname,
    }: AuthUser,
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Result<Json<Value>, AppError> {
    let avatar_url: Option<String> = state.db.with(|conn| {
        conn.query_row(
            "SELECT avatar_url FROM users WHERE id = ?1",
            params![id],
            |row| row.get(0),
        )
    })?;

    Ok(Json(json!({
        "userId": id,
        "username": username,
        "nickname": nickname,
        "avatarUrl": avatar_url,
    })))
}

async fn logout(
    AuthUser { id, .. }: AuthUser,
    headers: HeaderMap,
    axum::extract::State(state): axum::extract::State<AppState>,
) -> Result<Json<Value>, AppError> {
    if let Some(token) = bearer_token(&headers) {
        state.db.with(|conn| {
            conn.execute("DELETE FROM sessions WHERE token = ?1", params![token])
        })?;
    }
    let _ = id;
    Ok(Json(json!({ "message": "已退出登录" })))
}

/// 更新昵称 / 头像（复用 `/api/user/profile`，PUT）。
pub async fn update_profile(
    AuthUser { id, .. }: AuthUser,
    axum::extract::State(state): axum::extract::State<AppState>,
    Json(request): Json<UpdateProfileRequest>,
) -> Result<Json<Value>, AppError> {
    if let Some(nickname) = request.nickname.as_deref().map(str::trim) {
        if !nickname.is_empty() {
            state.db.with(|conn| {
                conn.execute(
                    "UPDATE users SET nickname = ?1, updated_at = ?2 WHERE id = ?3",
                    params![nickname, db::now_iso(), id],
                )
            })?;
        }
    }
    if let Some(avatar_url) = request.avatar_url.as_deref() {
        state.db.with(|conn| {
            conn.execute(
                "UPDATE users SET avatar_url = ?1, updated_at = ?2 WHERE id = ?3",
                params![avatar_url, db::now_iso(), id],
            )
        })?;
    }

    let (username, nickname, avatar_url): (String, String, Option<String>) = state.db.with(|conn| {
        conn.query_row(
            "SELECT username, nickname, avatar_url FROM users WHERE id = ?1",
            params![id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
    })?;

    Ok(Json(json!({
        "userId": id,
        "username": username,
        "nickname": nickname,
        "avatarUrl": avatar_url,
    })))
}

fn validate_credentials(username: &str, password: &str) -> Result<(), AppError> {
    if username.chars().count() < 2 || username.chars().count() > 32 {
        return Err(AppError::bad_request("用户名长度需为 2–32 个字符"));
    }
    if username.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(AppError::bad_request("用户名不能包含空白或控制字符"));
    }
    validate_password(password)
}

fn validate_password(password: &str) -> Result<(), AppError> {
    if password.chars().count() < 6 {
        return Err(AppError::bad_request("密码至少 6 位"));
    }
    if password.chars().count() > 128 {
        return Err(AppError::bad_request("密码过长"));
    }
    Ok(())
}

async fn hash_password(password: String) -> Result<String, AppError> {
    tokio::task::spawn_blocking(move || {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|hash| hash.to_string())
            .map_err(|error| anyhow::anyhow!("password hashing failed: {error}"))
    })
    .await
    .map_err(|error| AppError::internal(anyhow::anyhow!("hash task failed: {error}")))?
    .map_err(AppError::internal)
}

async fn verify_password(password: String, stored: String) -> Result<bool, AppError> {
    tokio::task::spawn_blocking(move || {
        let Ok(parsed) = PasswordHash::new(&stored) else {
            return false;
        };
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    })
    .await
    .map_err(|error| AppError::internal(anyhow::anyhow!("verify task failed: {error}")))
}

fn issue_session(db: &Db, user_id: &str) -> Result<String, AppError> {
    let token = db::new_token();
    let now = db::now_iso();
    let expires_at = (chrono::Local::now() + chrono::Duration::days(SESSION_DAYS))
        .format("%Y-%m-%dT%H:%M:%S%.3f%:z")
        .to_string();

    db.with(|conn| {
        conn.execute(
            "INSERT INTO sessions (token, user_id, expires_at, created_at) VALUES (?1, ?2, ?3, ?4)",
            params![token, user_id, expires_at, now],
        )
    })?;
    Ok(token)
}

fn auth_payload(token: &str, id: &str, username: &str, nickname: &str, avatar_url: Option<&str>) -> Value {
    json!({
        "token": token,
        "user": {
            "userId": id,
            "username": username,
            "nickname": nickname,
            "avatarUrl": avatar_url,
        }
    })
}

fn error_message(error: &AppError) -> String {
    match error {
        AppError::Internal(inner) => format!("{inner:#}"),
        AppError::BadRequest(message)
        | AppError::Unauthorized(message)
        | AppError::NotFound(message)
        | AppError::Upstream(message)
        | AppError::Timeout(message) => message.clone(),
        AppError::InternalWithBody { original, .. } => error_message(original),
    }
}
#[cfg(test)]
#[allow(unused_must_use)]
mod tests {
    use super::*;
    use crate::test_util::test_state;
    use axum::extract::State;

    fn register_request(username: &str, password: &str, nickname: Option<&str>) -> RegisterRequest {
        RegisterRequest {
            username: username.to_string(),
            password: password.to_string(),
            nickname: nickname.map(str::to_string),
        }
    }

    #[tokio::test]
    async fn register_login_logout_flow() {
        let state = test_state();

        let Json(created) = register(
            State(state.clone()),
            Json(register_request("alice", "secret1", None)),
        )
        .await
        .expect("register should succeed");
        let token = created["token"].as_str().expect("token").to_string();
        assert_eq!(created["user"]["username"], "alice");
        // 未填昵称时默认取用户名
        assert_eq!(created["user"]["nickname"], "alice");
        assert!(created["user"]["userId"].as_str().unwrap().len() >= 16);

        let Json(logged) = login(
            State(state.clone()),
            Json(LoginRequest {
                username: "alice".to_string(),
                password: "secret1".to_string(),
            }),
        )
        .await
        .expect("login should succeed");
        assert!(logged["token"].as_str().unwrap().len() >= 32);

        // 错误密码 / 不存在的用户：统一 401，不泄露账号是否存在
        let wrong_password = login(
            State(state.clone()),
            Json(LoginRequest {
                username: "alice".to_string(),
                password: "wrong-pass".to_string(),
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(wrong_password, AppError::Unauthorized(_)));
        let no_such_user = login(
            State(state.clone()),
            Json(LoginRequest {
                username: "nobody".to_string(),
                password: "whatever".to_string(),
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(no_such_user, AppError::Unauthorized(_)));

        // 退出登录：只删除当前令牌对应的会话
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
        let auth = AuthUser {
            id: created["user"]["userId"].as_str().unwrap().to_string(),
            username: "alice".to_string(),
            nickname: "alice".to_string(),
        };
        logout(auth, headers, State(state.clone())).await.expect("logout");

        let remaining_after_logout: i64 = state
            .db
            .with(|conn| {
                conn.query_row(
                    "SELECT COUNT(*) FROM sessions WHERE token = ?1",
                    params![token],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert_eq!(remaining_after_logout, 0);
        // 另一条登录会话不应被误删
        let total: i64 = state
            .db
            .with(|conn| conn.query_row("SELECT COUNT(*) FROM sessions", [], |row| row.get(0)))
            .unwrap();
        assert_eq!(total, 1);
    }

    #[tokio::test]
    async fn register_validates_credentials_and_uniqueness() {
        let state = test_state();

        let short_name = register(State(state.clone()), Json(register_request("a", "secret1", None)))
            .await
            .unwrap_err();
        assert!(matches!(short_name, AppError::BadRequest(_)));

        let short_password = register(State(state.clone()), Json(register_request("bob", "123", None)))
            .await
            .unwrap_err();
        assert!(matches!(short_password, AppError::BadRequest(_)));

        let whitespace_name = register(
            State(state.clone()),
            Json(register_request("bo b", "secret1", None)),
        )
        .await
        .unwrap_err();
        assert!(matches!(whitespace_name, AppError::BadRequest(_)));

        register(
            State(state.clone()),
            Json(register_request("bob", "123456", Some("小豆"))),
        )
        .await
        .expect("first register should succeed");

        let duplicated = register(
            State(state.clone()),
            Json(register_request("bob", "another1", None)),
        )
        .await
        .unwrap_err();
        assert!(matches!(duplicated, AppError::BadRequest(_)));

        let Json(logged) = login(
            State(state.clone()),
            Json(LoginRequest {
                username: "bob".to_string(),
                password: "123456".to_string(),
            }),
        )
        .await
        .expect("login should succeed");
        assert_eq!(logged["user"]["nickname"], "小豆");

        // 密码以 Argon2id 哈希落库，不能是明文
        let stored: String = state
            .db
            .with(|conn| {
                conn.query_row(
                    "SELECT password_hash FROM users WHERE username = 'bob'",
                    [],
                    |row| row.get(0),
                )
            })
            .unwrap();
        assert!(stored.starts_with("$argon2"), "password must be hashed with Argon2");
        assert!(!stored.contains("123456"));
    }

    #[tokio::test]
    async fn update_profile_changes_nickname_and_avatar() {
        let state = test_state();
        let Json(created) = register(
            State(state.clone()),
            Json(register_request("carol", "secret1", None)),
        )
        .await
        .unwrap();
        let id = created["user"]["userId"].as_str().unwrap().to_string();
        let auth = AuthUser {
            id,
            username: "carol".to_string(),
            nickname: "carol".to_string(),
        };

        let Json(updated) = update_profile(
            auth,
            State(state.clone()),
            Json(UpdateProfileRequest {
                nickname: Some(" 新昵称 ".to_string()),
                avatar_url: Some("https://example.com/a.png".to_string()),
            }),
        )
        .await
        .expect("update profile");
        assert_eq!(updated["nickname"], "新昵称");
        assert_eq!(updated["avatarUrl"], "https://example.com/a.png");
    }
}

#[cfg(test)]
#[allow(unused_must_use)]
mod security_tests {
    use super::*;
    use crate::test_util::test_state;
    use axum::extract::State;
    use axum::http::HeaderMap;

    fn bearer_headers(token: &str) -> HeaderMap {
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, format!("Bearer {token}").parse().unwrap());
        headers
    }

    fn user_of(payload: &Value) -> AuthUser {
        AuthUser {
            id: payload["user"]["userId"].as_str().unwrap().to_string(),
            username: payload["user"]["username"].as_str().unwrap().to_string(),
            nickname: payload["user"]["nickname"].as_str().unwrap().to_string(),
        }
    }

    #[tokio::test]
    async fn change_password_requires_old_and_revokes_other_sessions() {
        let state = test_state();
        let Json(created) = register(
            State(state.clone()),
            Json(RegisterRequest { username: "alice".into(), password: "secret1".into(), nickname: None }),
        )
        .await
        .unwrap();
        let token1 = created["token"].as_str().unwrap().to_string();
        let auth = user_of(&created);
        let Json(second) = login(
            State(state.clone()),
            Json(LoginRequest { username: "alice".into(), password: "secret1".into() }),
        )
        .await
        .unwrap();
        let token2 = second["token"].as_str().unwrap().to_string();
        assert_ne!(token1, token2);

        let wrong_old = change_password(
            auth.clone(),
            bearer_headers(&token1),
            State(state.clone()),
            Json(ChangePasswordRequest { old_password: "nope".into(), new_password: "secret2".into() }),
        )
        .await;
        assert!(wrong_old.is_err());
        let too_short = change_password(
            auth.clone(),
            bearer_headers(&token1),
            State(state.clone()),
            Json(ChangePasswordRequest { old_password: "secret1".into(), new_password: "123".into() }),
        )
        .await;
        assert!(too_short.is_err());
        let same = change_password(
            auth.clone(),
            bearer_headers(&token1),
            State(state.clone()),
            Json(ChangePasswordRequest { old_password: "secret1".into(), new_password: "secret1".into() }),
        )
        .await;
        assert!(same.is_err());

        change_password(
            auth.clone(),
            bearer_headers(&token1),
            State(state.clone()),
            Json(ChangePasswordRequest { old_password: "secret1".into(), new_password: "secret2".into() }),
        )
        .await
        .unwrap();

        // 当前设备 token1 仍有效，另一设备 token2 已失效
        let tokens: Vec<String> = state
            .db
            .with(|conn| {
                let mut stmt = conn.prepare("SELECT token FROM sessions WHERE user_id = ?1")?;
                let rows = stmt
                    .query_map(params![auth.id], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                Ok(rows)
            })
            .unwrap();
        assert_eq!(tokens, vec![token1]);
        // 旧密码登录失败，新密码成功
        assert!(login(
            State(state.clone()),
            Json(LoginRequest { username: "alice".into(), password: "secret1".into() }),
        )
        .await
        .is_err());
        assert!(login(
            State(state.clone()),
            Json(LoginRequest { username: "alice".into(), password: "secret2".into() }),
        )
        .await
        .is_ok());
    }

    #[tokio::test]
    async fn delete_account_wipes_owned_rows_after_password_check() {
        let state = test_state();
        let Json(created) = register(
            State(state.clone()),
            Json(RegisterRequest { username: "bob".into(), password: "secret1".into(), nickname: None }),
        )
        .await
        .unwrap();
        let auth = user_of(&created);
        state
            .db
            .with(|conn| {
                conn.execute(
                    "INSERT INTO chat_sessions (id, user_id, title, pinned, updated_at, data) VALUES ('c1', ?1, 't', 0, 1, '{}')",
                    params![auth.id],
                )?;
                conn.execute(
                    "INSERT INTO messages (id, user_id, type, title, content, read, created_at) VALUES ('m1', ?1, 'reminder', 't', 'c', 0, '2026-01-01')",
                    params![auth.id],
                )
            })
            .unwrap();

        let wrong = delete_account(
            auth.clone(),
            State(state.clone()),
            Json(DeleteAccountRequest { password: "bad".into() }),
        )
        .await;
        assert!(wrong.is_err(), "密码不对不能注销");
        let users: i64 = state
            .db
            .with(|conn| conn.query_row("SELECT COUNT(*) FROM users WHERE id = ?1", params![auth.id], |r| r.get(0)))
            .unwrap();
        assert_eq!(users, 1, "密码错误时账号必须保留");

        delete_account(
            auth.clone(),
            State(state.clone()),
            Json(DeleteAccountRequest { password: "secret1".into() }),
        )
        .await
        .unwrap();
        for table in ["users", "sessions", "messages", "chat_sessions"] {
            let count: i64 = state
                .db
                .with(|conn| conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0)))
                .unwrap();
            assert_eq!(count, 0, "{table} 应被清空");
        }
        // 用户名可重新注册
        assert!(register(
            State(state.clone()),
            Json(RegisterRequest { username: "bob".into(), password: "secret1".into(), nickname: None }),
        )
        .await
        .is_ok());
    }
}
