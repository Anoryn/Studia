//! 统一错误类型与 HTTP 错误响应。

use axum::{
    response::{IntoResponse, Response},
    Json,
};

/// 服务端 5xx 时返回给客户端的通用文案：详细错误链只写服务端日志，不通过接口外泄。
pub const INTERNAL_ERROR_MESSAGE: &str = "服务器内部错误，请查看服务端日志";

/// 应用层错误。`IntoResponse` 决定最终返回给客户端的状态码与响应体。
#[derive(Debug)]
pub enum AppError {
    BadRequest(String),
    Unauthorized(String),
    NotFound(String),
    Upstream(String),
    Timeout(String),
    Internal(anyhow::Error),
    /// 环境错误，但响应体需要包含额外的上下文（如已完成/已失败的文件列表）。
    InternalWithBody {
        status: axum::http::StatusCode,
        body: serde_json::Value,
        original: Box<AppError>,
    },
}

impl AppError {
    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::BadRequest(message.into())
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        Self::Unauthorized(message.into())
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::NotFound(message.into())
    }

    pub fn upstream(message: impl Into<String>) -> Self {
        Self::Upstream(message.into())
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self::Timeout(message.into())
    }

    pub fn internal(error: anyhow::Error) -> Self {
        Self::Internal(error)
    }
}

impl std::fmt::Display for AppError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::BadRequest(message)
            | Self::Unauthorized(message)
            | Self::NotFound(message)
            | Self::Upstream(message)
            | Self::Timeout(message) => f.write_str(message),
            Self::Internal(error) => write!(f, "{error:#}"),
            Self::InternalWithBody { original, .. } => write!(f, "{original}"),
        }
    }
}

impl IntoResponse for AppError {
    fn into_response(self) -> Response {
        let (status, body) = match self {
            Self::BadRequest(message) => (
                axum::http::StatusCode::BAD_REQUEST,
                serde_json::json!({ "error": message }),
            ),
            Self::Unauthorized(message) => (
                axum::http::StatusCode::UNAUTHORIZED,
                serde_json::json!({ "error": message }),
            ),
            Self::NotFound(message) => (
                axum::http::StatusCode::NOT_FOUND,
                serde_json::json!({ "error": message }),
            ),
            Self::Upstream(message) => (
                axum::http::StatusCode::BAD_GATEWAY,
                serde_json::json!({ "error": message }),
            ),
            Self::Timeout(message) => (
                axum::http::StatusCode::GATEWAY_TIMEOUT,
                serde_json::json!({ "error": message }),
            ),
            Self::Internal(error) => {
                tracing::error!(error = %format!("{error:#}"), "internal server error");
                (
                    axum::http::StatusCode::INTERNAL_SERVER_ERROR,
                    serde_json::json!({ "error": INTERNAL_ERROR_MESSAGE }),
                )
            }
            Self::InternalWithBody {
                status,
                body,
                original,
            } => {
                tracing::error!(error = ?original, "internal server error with context");
                (status, body)
            }
        };

        (status, Json(body)).into_response()
    }
}

/// 让 `?` 直接作用于第三方错误（lancedb / arrow / reqwest）。
///
/// 不能同时为 `anyhow::Error` 写 `From`：两个 impl 潜在重叠会报 E0119，请用 `AppError::internal`。
impl<E> From<E> for AppError
where
    E: std::error::Error + Send + Sync + 'static,
{
    fn from(error: E) -> Self {
        Self::Internal(error.into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;

    #[test]
    fn not_found_maps_to_404() {
        let error = AppError::not_found("chunk `abc` not found");
        let response = error.into_response();
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}
