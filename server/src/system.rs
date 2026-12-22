//! 系统集成：开机自启（当前用户注册表 Run 项，仅 Windows 生效）。

use std::path::PathBuf;
use std::process::Command;

use axum::{routing::get, Json, Router};
use serde::Deserialize;
use serde_json::{json, Value};

use crate::{auth::AuthUser, error::AppError, state::AppState};

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const VALUE_NAME: &str = "Studia";

pub fn router() -> Router<AppState> {
    Router::new().route("/api/system/autostart", get(get_autostart).put(set_autostart))
}

#[derive(Debug, Deserialize)]
pub struct AutostartRequest {
    pub enabled: bool,
}

fn app_exe_path() -> Option<PathBuf> {
    if let Ok(value) = std::env::var("STUDIA_APP_EXE") {
        let path = PathBuf::from(value.trim());
        if path.is_file() {
            return Some(path);
        }
    }
    let exe = std::env::current_exe().ok()?;
    let candidate = exe.parent()?.join("Studia.exe");
    candidate.is_file().then_some(candidate)
}

fn is_enabled() -> bool {
    Command::new("reg")
        .args(["query", RUN_KEY, "/v", VALUE_NAME])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

async fn get_autostart(_: AuthUser) -> Json<Value> {
    let supported = cfg!(windows);
    Json(json!({
        "supported": supported,
        "enabled": supported && is_enabled(),
    }))
}

async fn set_autostart(
    _: AuthUser,
    Json(request): Json<AutostartRequest>,
) -> Result<Json<Value>, AppError> {
    if !cfg!(windows) {
        return Err(AppError::bad_request("开机自启目前仅支持 Windows"));
    }
    if request.enabled {
        let exe = app_exe_path().ok_or_else(|| {
            AppError::bad_request("未找到 Studia.exe，请先通过安装包或 bin\\ 下的程序运行一次")
        })?;
        let quoted = format!("\"{}\"", exe.display());
        let output = Command::new("reg")
            .args(["add", RUN_KEY, "/v", VALUE_NAME, "/t", "REG_SZ", "/d", &quoted, "/f"])
            .output()
            .map_err(|error| AppError::bad_request(format!("写入开机自启失败：{error}")))?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(AppError::bad_request(format!("写入开机自启失败：{stderr}")));
        }
    } else {
        // 不存在时 reg delete 会失败，忽略即可。
        let _ = Command::new("reg")
            .args(["delete", RUN_KEY, "/v", VALUE_NAME, "/f"])
            .output();
    }
    Ok(Json(json!({
        "supported": true,
        "enabled": is_enabled(),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn autostart_get_reports_supported_flag() {
        let auth = crate::test_util::test_auth_user();
        let Json(body) = get_autostart(auth).await;
        assert_eq!(body["supported"], cfg!(windows));
    }
}