//! OpenAI 兼容接口公共工具（URL 规范化与拼接、Bearer 头）。

/// 规范化 OpenAI 兼容服务的 base URL：
/// - 缺 scheme 补 `http://`；
/// - 去掉结尾 `/`；
/// - 没有 `/v1` 后缀时自动补上（用户写 `http://127.0.0.1:9932` 也能用）。
pub fn normalize_api_base(input: &str) -> String {
    let trimmed = input.trim().trim_end_matches('/');
    let with_scheme = if trimmed.contains("://") {
        trimmed.to_string()
    } else {
        format!("http://{trimmed}")
    };

    if with_scheme.ends_with("/v1") {
        with_scheme
    } else {
        format!("{with_scheme}/v1")
    }
}

/// 拼接 `{base}/{path}`，两边多余的 `/` 都容错。
pub fn join_url(base: &str, path: &str) -> String {
    format!(
        "{}/{}",
        base.trim_end_matches('/'),
        path.trim_start_matches('/')
    )
}

/// 非空 API Key 才附带 `Authorization: Bearer ...`；本机 llama-server 用 `local` 占位。
pub fn bearer_header(api_key: &str) -> Option<String> {
    let key = api_key.trim();
    if key.is_empty() {
        None
    } else {
        Some(format!("Bearer {key}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_bare_host_and_port() {
        assert_eq!(
            normalize_api_base("127.0.0.1:9932"),
            "http://127.0.0.1:9932/v1"
        );
    }

    #[test]
    fn keeps_existing_v1_suffix() {
        assert_eq!(
            normalize_api_base("http://127.0.0.1:9933/v1/"),
            "http://127.0.0.1:9933/v1"
        );
    }

    #[test]
    fn appends_v1_when_missing() {
        assert_eq!(
            normalize_api_base("https://api.example.com/"),
            "https://api.example.com/v1"
        );
    }

    #[test]
    fn joins_paths_without_double_slash() {
        assert_eq!(
            join_url("http://127.0.0.1:9931/v1", "/chat/completions"),
            "http://127.0.0.1:9931/v1/chat/completions"
        );
    }

    #[test]
    fn bearer_header_skips_blank_key() {
        assert_eq!(bearer_header("  "), None);
        assert_eq!(bearer_header("local"), Some("Bearer local".to_string()));
    }
}
