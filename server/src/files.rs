//! 通用文本文件读写（需登录）：前端「导出会话为 Markdown」写文件、错题 CSV 导入读文件。
//! 路径由用户在系统文件对话框里选定；经 PathGuard 校验后保留自选能力，同时拦截危险目标。

use axum::{extract::State, routing::post, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{auth::AuthUser, error::AppError, state::AppState};

const MAX_TEXT_BYTES: usize = 4 * 1024 * 1024;

pub fn router() -> Router<AppState> {
    Router::new()
        .route("/api/files/write", post(write_text))
        .route("/api/files/read", post(read_text))
}

#[derive(Debug, Deserialize)]
pub struct PathRequest {
    pub path: String,
}

#[derive(Debug, Deserialize)]
pub struct WriteRequest {
    pub path: String,
    pub content: String,
}

async fn write_text(
    _: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<WriteRequest>,
) -> Result<Json<Value>, AppError> {
    let path = state.path_guard.check_text_path(&request.path)?;
    if request.content.len() > MAX_TEXT_BYTES {
        return Err(AppError::bad_request("内容超过 4 MB 限制"));
    }
    let display_path = path.display().to_string();
    let content = request.content;
    tokio::task::spawn_blocking(move || -> Result<(), String> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)
                    .map_err(|error| format!("无法创建目录：{error}"))?;
            }
        }
        std::fs::write(&path, content.as_bytes()).map_err(|error| format!("写入失败：{error}"))
    })
    .await
    .map_err(|error| AppError::internal(anyhow::anyhow!("write task failed: {error}")))?
    .map_err(AppError::bad_request)?;
    Ok(Json(json!({
        "message": "已保存",
        "path": display_path,
    })))
}

async fn read_text(
    _: AuthUser,
    State(state): State<AppState>,
    Json(request): Json<PathRequest>,
) -> Result<Json<Value>, AppError> {
    let path = state.path_guard.check_text_path(&request.path)?;
    let content = tokio::task::spawn_blocking(move || -> Result<String, String> {
        let meta = std::fs::metadata(&path).map_err(|error| format!("读取失败：{error}"))?;
        if meta.len() as usize > MAX_TEXT_BYTES {
            return Err("文件超过 4 MB 限制".to_string());
        }
        std::fs::read_to_string(&path)
            .map_err(|error| format!("读取失败（需为 UTF-8 文本）：{error}"))
    })
    .await
    .map_err(|error| AppError::internal(anyhow::anyhow!("read task failed: {error}")))?
    .map_err(AppError::bad_request)?;
    Ok(Json(json!({ "content": content })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn write_then_read_roundtrip() {
        let auth = crate::test_util::test_auth_user();
        let state = crate::test_util::test_state();
        let path = std::env::temp_dir().join(format!("studia-files-{}.md", db_id()));
        let Json(saved) = write_text(
            auth.clone(),
            State(state.clone()),
            Json(WriteRequest {
                path: path.display().to_string(),
                content: "你好\n第二行".to_string(),
            }),
        )
        .await
        .expect("write");
        assert_eq!(saved["message"], "已保存");
        let Json(read) = read_text(
            auth.clone(),
            State(state.clone()),
            Json(PathRequest { path: path.display().to_string() }),
        )
        .await
        .expect("read");
        assert_eq!(read["content"], "你好\n第二行");
        let _ = std::fs::remove_file(&path);

        let empty = read_text(auth.clone(), State(state.clone()), Json(PathRequest { path: "  ".into() }))
            .await
            .unwrap_err();
        assert!(matches!(empty, AppError::BadRequest(_)));
        let missing = read_text(
            auth.clone(),
            State(state.clone()),
            Json(PathRequest {
                path: std::env::temp_dir().join("studia-not-exists-12345.txt").display().to_string(),
            }),
        )
        .await
        .unwrap_err();
        assert!(matches!(missing, AppError::BadRequest(_)));
    }

    fn db_id() -> String {
        crate::db::new_id()
    }
}