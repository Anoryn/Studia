//! 生成客户端（OpenAI 兼容 /v1/chat/completions，非流式 + SSE）；思考通道内容不进入答案。

use std::sync::{Arc, RwLock};
use std::time::Duration;

use anyhow::{Context, Result};
use futures::{channel::mpsc, SinkExt, Stream, StreamExt};
use serde::{Deserialize, Serialize};

use crate::{
    config::ServiceConfig,
    llm::{bearer_header, join_url, normalize_api_base},
};

pub const DEFAULT_BASE_URL: &str = "http://127.0.0.1:9931/v1";

pub const DEFAULT_MODEL: &str = "google/gemma-4-12B-it-qat-q4_0-gguf:Q4_0";

pub const GENERATION_TIMEOUT_SECS: u64 = 180;

/// 本机 llama-server 的采样与输出预算：学习/讲题需要稳定、少跑题，同时避免无上限生成拖到超时。
/// 仅在 base_url 指向回环地址时附加这些参数；外部 OpenAI 兼容 API 保持完全不变。
const LOCAL_TEMPERATURE: f32 = 0.3;
const LOCAL_TOP_P: f32 = 0.9;
const LOCAL_MAX_TOKENS: u32 = 2048;
const LOCAL_REPEAT_PENALTY: f32 = 1.05;

#[derive(Debug, Clone, Copy)]
struct SamplingOptions {
    temperature: Option<f32>,
    top_p: Option<f32>,
    max_tokens: Option<u32>,
    repeat_penalty: Option<f32>,
}

/// 仅当配置的生成服务在本机（127.0.0.1 / localhost / ::1）时启用本地模型专属调优。
fn is_loopback_base_url(base_url: &str) -> bool {
    let trimmed = base_url.trim();
    let without_scheme = trimmed
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(trimmed);
    let authority = without_scheme
        .split(['/', '?', '#'])
        .next()
        .unwrap_or("");
    let host = if let Some(rest) = authority.strip_prefix('[') {
        rest.split(']').next().unwrap_or("")
    } else {
        authority.split(':').next().unwrap_or("")
    };
    matches!(
        host.to_ascii_lowercase().as_str(),
        "127.0.0.1" | "localhost" | "::1"
    )
}

fn sampling_options(base_url: &str) -> SamplingOptions {
    if is_loopback_base_url(base_url) {
        SamplingOptions {
            temperature: Some(LOCAL_TEMPERATURE),
            top_p: Some(LOCAL_TOP_P),
            max_tokens: Some(LOCAL_MAX_TOKENS),
            repeat_penalty: Some(LOCAL_REPEAT_PENALTY),
        }
    } else {
        SamplingOptions {
            temperature: None,
            top_p: None,
            max_tokens: None,
            repeat_penalty: None,
        }
    }
}

#[derive(Debug, Serialize)]
#[serde(untagged)]
enum ChatContent<'a> {
    /// 纯文本消息：保持旧的 `"content": "..."` 形状，兼容所有仅文本模型。
    Text(&'a str),
    /// 多模态消息：`[{type:"text"}, {type:"image_url", image_url:{url}}]`（OpenAI 兼容格式）。
    Parts(Vec<ContentPart<'a>>),
}

#[derive(Debug, Serialize)]
struct ContentPart<'a> {
    #[serde(rename = "type")]
    kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    image_url: Option<ImageUrl<'a>>,
}

#[derive(Debug, Serialize)]
struct ImageUrl<'a> {
    url: &'a str,
}

#[derive(Debug, Serialize)]
struct ChatMessage<'a> {
    role: &'a str,
    content: ChatContent<'a>,
}

/// 组装 system + user 消息；`images` 为空时保持纯字符串 content，有图片时 user 消息变为多模态 parts。
fn build_messages<'a>(
    system: &'a str,
    user: &'a str,
    images: &'a [String],
) -> Vec<ChatMessage<'a>> {
    let system_message = ChatMessage {
        role: "system",
        content: ChatContent::Text(system),
    };
    let user_message = if images.is_empty() {
        ChatMessage {
            role: "user",
            content: ChatContent::Text(user),
        }
    } else {
        let mut parts = Vec::with_capacity(images.len() + 1);
        parts.push(ContentPart {
            kind: "text",
            text: Some(user),
            image_url: None,
        });
        for url in images {
            parts.push(ContentPart {
                kind: "image_url",
                text: None,
                image_url: Some(ImageUrl { url: url.as_str() }),
            });
        }
        ChatMessage {
            role: "user",
            content: ChatContent::Parts(parts),
        }
    };
    vec![system_message, user_message]
}

#[derive(Debug, Serialize)]
struct StreamOptions {
    include_usage: bool,
}

#[derive(Debug, Serialize)]
struct ChatRequest<'a> {
    model: &'a str,
    messages: Vec<ChatMessage<'a>>,
    stream: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    stream_options: Option<StreamOptions>,
    #[serde(skip_serializing_if = "Option::is_none")]
    temperature: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    top_p: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    max_tokens: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    repeat_penalty: Option<f32>,
}

#[derive(Debug, Deserialize, Clone)]
struct LlamaTimings {
    #[serde(default)]
    predicted_ms: f64,
    #[serde(default)]
    predicted_n: u64,
}

#[derive(Debug, Deserialize)]
struct ChatCompletion {
    #[serde(default)]
    choices: Vec<CompletionChoice>,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default)]
    timings: Option<LlamaTimings>,
    #[serde(default)]
    error: Option<ApiErrorBody>,
}

#[derive(Debug, Deserialize)]
struct CompletionChoice {
    #[serde(default)]
    message: Option<MessageBody>,
}

#[derive(Debug, Deserialize)]
struct MessageBody {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
}

#[derive(Debug, Deserialize, Default, Clone, Copy)]
struct Usage {
    #[serde(default)]
    completion_tokens: u64,
}

#[derive(Debug, Deserialize)]
struct ApiErrorBody {
    #[serde(default)]
    message: Option<String>,
}

impl ApiErrorBody {
    fn message_or_default(&self) -> String {
        self.message
            .clone()
            .unwrap_or_else(|| "unknown error from model service".to_string())
    }
}

#[derive(Debug, Deserialize)]
struct StreamChunk {
    #[serde(default)]
    choices: Vec<StreamChoice>,
    #[serde(default)]
    usage: Option<Usage>,
    #[serde(default)]
    error: Option<ApiErrorBody>,
}

#[derive(Debug, Deserialize)]
struct StreamChoice {
    #[serde(default)]
    delta: Option<Delta>,
}

#[derive(Debug, Deserialize)]
struct Delta {
    #[serde(default)]
    content: Option<String>,
    #[serde(default)]
    reasoning_content: Option<String>,
    #[serde(default)]
    reasoning: Option<String>,
}

#[derive(Debug, Clone)]
pub enum ChatStreamEvent {
    Token(String),
    Done(GenerationStats),
}

#[derive(Debug)]
pub enum GenerateError {
    Timeout { seconds: u64 },
    Upstream(anyhow::Error),
}

impl std::fmt::Display for GenerateError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout { seconds } => {
                write!(f, "generation exceeded the {seconds}s time budget")
            }
            Self::Upstream(error) => write!(f, "{error:#}"),
        }
    }
}

impl std::error::Error for GenerateError {}

#[derive(Debug, Clone, Copy, Default)]
pub struct GenerationStats {
    pub eval_count: u64,
    pub eval_ms: u64,
    pub thinking_chars: usize,
}

#[derive(Debug, Clone)]
pub struct Generator {
    client: reqwest::Client,
    config: Arc<RwLock<ServiceConfig>>,
    timeout_secs: u64,
}

impl Generator {
    #[allow(dead_code)]
    pub fn new(
        base_url: impl AsRef<str>,
        model: impl Into<String>,
        timeout_secs: u64,
    ) -> Result<Self> {
        Self::with_api_key(base_url, model, timeout_secs, "")
    }

    pub fn with_api_key(
        base_url: impl AsRef<str>,
        model: impl Into<String>,
        timeout_secs: u64,
        api_key: impl Into<String>,
    ) -> Result<Self> {
        let config = ServiceConfig {
            base_url: base_url.as_ref().to_string(),
            model: model.into(),
            api_key: api_key.into(),
        };
        Self::shared(Arc::new(RwLock::new(config)), timeout_secs)
    }

    /// 与设置中心共用同一份配置句柄。
    pub fn shared(config: Arc<RwLock<ServiceConfig>>, timeout_secs: u64) -> Result<Self> {
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(timeout_secs))
            .build()
            .context("failed to build HTTP client")?;
        Ok(Self {
            client,
            config,
            timeout_secs,
        })
    }

    pub fn model(&self) -> String {
        self.config.read().unwrap().model.clone()
    }

    pub fn endpoint(&self) -> String {
        let cfg = self.config.read().unwrap().clone();
        join_url(&normalize_api_base(&cfg.base_url), "chat/completions")
    }

    fn apply_auth(api_key: &str, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match bearer_header(api_key) {
            Some(value) => request.header(reqwest::header::AUTHORIZATION, value),
            None => request,
        }
    }

    pub async fn generate(
        &self,
        system: &str,
        user: &str,
    ) -> std::result::Result<(String, GenerationStats), GenerateError> {
        self.generate_with_images(system, user, &[]).await
    }

    /// 带图片的多模态生成；`images` 为 `data:image/...;base64,...` 形式的 Data URL。
    pub async fn generate_with_images(
        &self,
        system: &str,
        user: &str,
        images: &[String],
    ) -> std::result::Result<(String, GenerationStats), GenerateError> {
        let cfg = self.config.read().unwrap().clone();
        let endpoint = join_url(&normalize_api_base(&cfg.base_url), "chat/completions");
        let sampling = sampling_options(&cfg.base_url);
        let request = ChatRequest {
            model: &cfg.model,
            messages: build_messages(system, user, images),
            stream: false,
            stream_options: None,
            temperature: sampling.temperature,
            top_p: sampling.top_p,
            max_tokens: sampling.max_tokens,
            repeat_penalty: sampling.repeat_penalty,
        };

        let response = Self::apply_auth(
            &cfg.api_key,
            self.client.post(&endpoint).json(&request),
        )
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    GenerateError::Timeout {
                        seconds: self.timeout_secs,
                    }
                } else {
                    GenerateError::Upstream(anyhow::anyhow!(
                        "failed to reach model service at {}: {error:#}",
                        endpoint
                    ))
                }
            })?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(GenerateError::Upstream(anyhow::anyhow!(
                "chat completions API returned {} for model `{}`: {}",
                status,
                cfg.model,
                body.trim()
            )));
        }

        let payload: ChatCompletion = response.json().await.map_err(|error| {
            GenerateError::Upstream(anyhow::anyhow!(
                "failed to decode chat completions response: {error:#}"
            ))
        })?;

        if let Some(error) = payload.error {
            return Err(GenerateError::Upstream(anyhow::anyhow!(
                "model service error: {}",
                error.message_or_default()
            )));
        }

        let message = payload
            .choices
            .into_iter()
            .next()
            .and_then(|choice| choice.message);

        // llama.cpp 的 timings 更准确（usage 缺失时也能给出生成 token 数）；外部 API 无此字段则回落 usage。
        let eval_count = payload
            .usage
            .map(|usage| usage.completion_tokens)
            .filter(|count| *count > 0)
            .or_else(|| payload.timings.as_ref().map(|t| t.predicted_n))
            .unwrap_or(0);
        let eval_ms = payload
            .timings
            .as_ref()
            .map(|t| t.predicted_ms.round() as u64)
            .unwrap_or(0);

        let (content, thinking) = match message {
            Some(message) => {
                let thinking = message.reasoning_content.or(message.reasoning);
                (message.content.unwrap_or_default(), thinking)
            }
            None => (String::new(), None),
        };

        if content.trim().is_empty() {
            return Err(GenerateError::Upstream(anyhow::anyhow!(
                "model service returned an empty answer for model `{}`",
                cfg.model
            )));
        }

        let stats = GenerationStats {
            eval_count,
            eval_ms,
            thinking_chars: thinking
                .map(|thinking| thinking.chars().count())
                .unwrap_or(0),
        };

        Ok((content, stats))
    }

    /// 连接阶段错误以 `Err` 返回；进入流之后的错误通过流内 `Err` 项表达。
    /// 纯文本流式对话的便捷封装（多模态走 `stream_chat_with_images`）。
    #[allow(dead_code)]
    pub async fn stream_chat(
        &self,
        system: &str,
        user: &str,
    ) -> std::result::Result<
        impl Stream<Item = std::result::Result<ChatStreamEvent, GenerateError>> + Send + 'static,
        GenerateError,
    > {
        self.stream_chat_with_images(system, user, &[]).await
    }

    /// 带图片的流式多模态对话；`images` 为 Data URL 列表。
    pub async fn stream_chat_with_images(
        &self,
        system: &str,
        user: &str,
        images: &[String],
    ) -> std::result::Result<
        impl Stream<Item = std::result::Result<ChatStreamEvent, GenerateError>> + Send + 'static,
        GenerateError,
    > {
        let cfg = self.config.read().unwrap().clone();
        let endpoint = join_url(&normalize_api_base(&cfg.base_url), "chat/completions");
        let sampling = sampling_options(&cfg.base_url);
        let request = ChatRequest {
            model: &cfg.model,
            messages: build_messages(system, user, images),
            stream: true,
            stream_options: Some(StreamOptions {
                include_usage: true,
            }),
            temperature: sampling.temperature,
            top_p: sampling.top_p,
            max_tokens: sampling.max_tokens,
            repeat_penalty: sampling.repeat_penalty,
        };

        let response = Self::apply_auth(
            &cfg.api_key,
            self.client.post(&endpoint).json(&request),
        )
            .send()
            .await
            .map_err(|error| {
                if error.is_timeout() {
                    GenerateError::Timeout {
                        seconds: self.timeout_secs,
                    }
                } else {
                    GenerateError::Upstream(anyhow::anyhow!(
                        "failed to reach model service at {}: {error:#}",
                        endpoint
                    ))
                }
            })?;

        let status = response.status();
        if !status.is_success() {
            let body = response.text().await.unwrap_or_default();
            return Err(GenerateError::Upstream(anyhow::anyhow!(
                "chat completions API returned {} for model `{}`: {}",
                status,
                cfg.model,
                body.trim()
            )));
        }

        let model = cfg.model.clone();
        let mut bytes = response.bytes_stream();
        let (mut tx, rx) = mpsc::channel::<std::result::Result<ChatStreamEvent, GenerateError>>(32);

        // 后台任务把字节流切成 SSE 行并逐条投递；接收端断开即退出。
        // 网络 chunk 可能在任意字节边界切开 UTF-8 字符，必须先按字节累积，
        // 等完整的一行（`\n`）到达后再整体解码，不能对每个 chunk 单独做 lossy 解码。
        tokio::spawn(async move {
            let mut buffer: Vec<u8> = Vec::new();
            let mut stats = GenerationStats::default();
            let mut done_sent = false;

            while let Some(item) = bytes.next().await {
                match item {
                    Ok(chunk) => buffer.extend_from_slice(&chunk),
                    Err(error) => {
                        let _ = tx
                            .send(Err(GenerateError::Upstream(anyhow::anyhow!(
                                "failed reading model stream for `{model}`: {error:#}"
                            ))))
                            .await;
                        return;
                    }
                }

                while let Some(position) = buffer.iter().position(|byte| *byte == b'\n') {
                    let line_bytes: Vec<u8> = buffer.drain(..=position).collect();
                    let line = String::from_utf8_lossy(&line_bytes);
                    match deliver(line.trim(), &mut stats, &mut done_sent, &mut tx).await {
                        Continue::Yes => {}
                        Continue::Stop => return,
                    }
                }
            }

            // 处理流结束时的最后一行（有的服务端最后一行不以换行结尾）。
            if !buffer.is_empty() {
                let tail = String::from_utf8_lossy(&buffer);
                let tail = tail.trim();
                if !tail.is_empty() {
                    if let Continue::Stop = deliver(tail, &mut stats, &mut done_sent, &mut tx).await {
                        return;
                    }
                }
            }

            // 个别服务端不发送 `data: [DONE]`，靠流正常结束兜底补一个 done。
            if !done_sent {
                let _ = tx.send(Ok(ChatStreamEvent::Done(stats))).await;
            }
        });

        Ok(rx)
    }
}

enum Continue {
    Yes,
    Stop,
}

async fn deliver(
    line: &str,
    stats: &mut GenerationStats,
    done_sent: &mut bool,
    tx: &mut mpsc::Sender<std::result::Result<ChatStreamEvent, GenerateError>>,
) -> Continue {
    if line.is_empty() {
        return Continue::Yes;
    }

    match parse_stream_line(line, stats, done_sent) {
        Ok(Some(event)) => {
            if tx.send(Ok(event)).await.is_err() {
                Continue::Stop
            } else {
                Continue::Yes
            }
        }
        Ok(None) => Continue::Yes,
        Err(error) => {
            let _ = tx.send(Err(error)).await;
            Continue::Stop
        }
    }
}

/// 解析一行 SSE。非 `data:` 行（注释、event、id、空行）一律忽略。
fn parse_stream_line(
    line: &str,
    stats: &mut GenerationStats,
    done_sent: &mut bool,
) -> std::result::Result<Option<ChatStreamEvent>, GenerateError> {
    let Some(payload) = line.strip_prefix("data:") else {
        return Ok(None);
    };
    let payload = payload.trim();

    if payload.is_empty() {
        return Ok(None);
    }

    if payload == "[DONE]" {
        if *done_sent {
            return Ok(None);
        }
        *done_sent = true;
        return Ok(Some(ChatStreamEvent::Done(*stats)));
    }

    let parsed: StreamChunk = serde_json::from_str(payload).map_err(|error| {
        GenerateError::Upstream(anyhow::anyhow!(
            "failed to decode model stream chunk `{payload}`: {error:#}"
        ))
    })?;

    if let Some(error) = parsed.error {
        return Err(GenerateError::Upstream(anyhow::anyhow!(
            "model stream error: {}",
            error.message_or_default()
        )));
    }

    if let Some(usage) = parsed.usage {
        stats.eval_count = usage.completion_tokens;
    }

    if let Some(choice) = parsed.choices.into_iter().next() {
        if let Some(delta) = choice.delta {
            // 思考通道即便被意外打开也不进入答案，只累计字符数。
            if let Some(reasoning) = delta.reasoning_content.or(delta.reasoning) {
                stats.thinking_chars += reasoning.chars().count();
            }
            if let Some(content) = delta.content {
                if !content.is_empty() {
                    return Ok(Some(ChatStreamEvent::Token(content)));
                }
            }
        }
    }

    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_token_delta() {
        let mut stats = GenerationStats::default();
        let mut done = false;
        let event = parse_stream_line(
            r#"data: {"choices":[{"delta":{"content":"你好"},"index":0}]}"#,
            &mut stats,
            &mut done,
        )
        .expect("token chunk should parse");

        match event {
            Some(ChatStreamEvent::Token(text)) => assert_eq!(text, "你好"),
            other => panic!("expected a token event, got {other:?}"),
        }
    }

    #[test]
    fn done_sentinel_emits_done_with_usage() {
        let mut stats = GenerationStats::default();
        let mut done = false;
        let usage_line = r#"data: {"choices":[],"usage":{"prompt_tokens":10,"completion_tokens":42}}"#;
        assert!(parse_stream_line(usage_line, &mut stats, &mut done)
            .expect("usage chunk should parse")
            .is_none());

        let event = parse_stream_line("data: [DONE]", &mut stats, &mut done)
            .expect("done sentinel should parse");
        match event {
            Some(ChatStreamEvent::Done(stats)) => assert_eq!(stats.eval_count, 42),
            other => panic!("expected a done event, got {other:?}"),
        }
        assert!(done);
    }

    #[test]
    fn reasoning_is_counted_but_never_emitted() {
        let mut stats = GenerationStats::default();
        let mut done = false;
        let event = parse_stream_line(
            r#"data: {"choices":[{"delta":{"content":"","reasoning_content":"想一下"}}]}"#,
            &mut stats,
            &mut done,
        )
        .expect("reasoning chunk should parse");

        assert!(event.is_none(), "reasoning-only chunk must not become an answer token");
        assert_eq!(stats.thinking_chars, 3);
    }

    #[test]
    fn non_data_lines_are_ignored() {
        let mut stats = GenerationStats::default();
        let mut done = false;
        for line in [": keep-alive", "event: message", "id: 1", ""] {
            assert!(parse_stream_line(line, &mut stats, &mut done)
                .expect("non data line should be ignored")
                .is_none());
        }
    }

    #[test]
    fn error_chunk_surfaces_as_error() {
        let mut stats = GenerationStats::default();
        let mut done = false;
        let error = parse_stream_line(
            r#"data: {"error":{"message":"model not found"}}"#,
            &mut stats,
            &mut done,
        )
        .expect_err("error chunk must fail the stream");

        assert!(
            error.to_string().contains("model not found"),
            "unexpected error: {error}"
        );
    }

    #[test]
    fn detects_loopback_model_endpoints() {
        assert!(is_loopback_base_url("http://127.0.0.1:9931/v1"));
        assert!(is_loopback_base_url("http://localhost:9931/v1"));
        assert!(is_loopback_base_url("127.0.0.1:9931"));
        assert!(is_loopback_base_url("http://[::1]:9931/v1"));
        assert!(!is_loopback_base_url("https://api.openai.com/v1"));
        assert!(!is_loopback_base_url("https://127.0.0.1.evil.example/v1"));
    }

    #[test]
    fn local_sampling_only_applies_to_loopback_endpoints() {
        let local = sampling_options("http://127.0.0.1:9931/v1");
        assert_eq!(local.temperature, Some(LOCAL_TEMPERATURE));
        assert_eq!(local.top_p, Some(LOCAL_TOP_P));
        assert_eq!(local.max_tokens, Some(LOCAL_MAX_TOKENS));
        assert_eq!(local.repeat_penalty, Some(LOCAL_REPEAT_PENALTY));

        let remote = sampling_options("https://api.example.com/v1");
        assert!(remote.temperature.is_none());
        assert!(remote.top_p.is_none());
        assert!(remote.max_tokens.is_none());
        assert!(remote.repeat_penalty.is_none());
    }

    #[test]
    fn text_only_messages_keep_plain_string_content() {
        let messages = build_messages("sys", "你好", &[]);
        let value = serde_json::to_value(&messages).expect("serialize messages");
        assert_eq!(value[0]["content"], "sys");
        assert_eq!(value[1]["content"], "你好");
    }

    #[test]
    fn messages_with_images_use_openai_multimodal_parts() {
        let images = vec!["data:image/png;base64,AAAA".to_string()];
        let messages = build_messages("sys", "看图", &images);
        let value = serde_json::to_value(&messages).expect("serialize messages");
        assert_eq!(value[0]["content"], "sys");
        assert_eq!(value[1]["content"][0]["type"], "text");
        assert_eq!(value[1]["content"][0]["text"], "看图");
        assert_eq!(value[1]["content"][1]["type"], "image_url");
        assert_eq!(
            value[1]["content"][1]["image_url"]["url"],
            "data:image/png;base64,AAAA"
        );
    }

    #[test]
    fn malformed_json_surfaces_as_error() {
        let mut stats = GenerationStats::default();
        let mut done = false;
        let error = parse_stream_line("data: not json", &mut stats, &mut done)
            .expect_err("malformed chunk must fail the stream");

        assert!(error.to_string().contains("failed to decode model stream chunk"));
    }
}
