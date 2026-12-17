use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::{validate_enhancement, EnhanceError, EnhanceProvider, Result, ValidationResult};
use crate::api::ApiClient;

/// Максимум повторных попыток при rate limiting (429).
const MAX_RATE_LIMIT_RETRIES: u32 = 5;

/// Верхняя граница задержки backoff (секунды).
const MAX_BACKOFF_SEC: u64 = 16;

const SYSTEM_PROMPT: &str = "\
You are a text post-processor. Fix punctuation, grammar, and normalize \
spacing/capitalization in the following dictated text. Do NOT change meaning, \
do NOT add facts, do NOT rephrase, do NOT shorten or expand. Return only \
the corrected text, nothing else.";

const SYSTEM_PROMPT_WITH_LANG: &str = "\
You are a text post-processor. The text is dictated in {lang}. \
Fix punctuation, grammar, and normalize spacing/capitalization. \
Do NOT change meaning, do NOT add facts, do NOT rephrase, \
do NOT shorten or expand. Return only the corrected text, nothing else.";

/// Клиент улучшения текста через OpenAI Responses API.
///
/// Выполняет `POST /v1/responses` с системным промптом для пост-обработки текста.
/// Поддерживает retry с exponential backoff и обработку rate limiting (429).
pub struct OpenAiEnhancer {
    client: ApiClient,
    model: String,
    retry_count: u32,
    read_timeout: Duration,
}

#[derive(Serialize)]
struct ResponsesRequest<'a> {
    model: &'a str,
    instructions: &'a str,
    input: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    reasoning: Option<ReasoningParam>,
    #[serde(skip_serializing_if = "Option::is_none")]
    text: Option<TextParam>,
}

#[derive(Serialize)]
struct ReasoningParam {
    effort: &'static str,
}

#[derive(Serialize)]
struct TextParam {
    verbosity: &'static str,
}

#[derive(Deserialize, Default)]
struct ResponsesResponse {
    status: Option<String>,
    output: Vec<OutputItem>,
    #[serde(default)]
    usage: Option<UsageInfo>,
}

#[derive(Deserialize)]
struct UsageInfo {
    #[serde(default)]
    input_tokens: u32,
    #[serde(default)]
    output_tokens: u32,
    #[serde(default)]
    output_tokens_details: Option<OutputTokensDetails>,
}

#[derive(Deserialize, Default)]
struct OutputTokensDetails {
    #[serde(default)]
    reasoning_tokens: u32,
}

#[derive(Deserialize, Default)]
struct OutputItem {
    /// Тип элемента вывода (например: "message", "reasoning").
    #[serde(rename = "type", default)]
    r#type: String,
    status: Option<String>,
    /// Блоки содержимого. Присутствуют только у items типа "message".
    #[serde(default)]
    content: Vec<ContentBlock>,
}

#[derive(Deserialize, Default)]
struct ContentBlock {
    /// Тип блока содержимого (например: "output_text", "refusal").
    #[serde(rename = "type", default)]
    r#type: String,
    /// Текст. Присутствует только у блоков типа "output_text".
    #[serde(default)]
    text: String,
}

impl OpenAiEnhancer {
    /// Создает клиент OpenAI Responses API.
    ///
    /// - `base_url` - доверенный адрес API, проверяется до передачи ключа
    /// - `api_key` - Bearer-токен
    /// - `model` - модель из конфига
    /// - `connect_timeout` - таймаут установки соединения
    /// - `read_timeout` - таймаут ожидания ответа
    /// - `retry_count` - количество повторных попыток (0 = без retry)
    pub fn new(
        base_url: &str,
        api_key: &str,
        model: &str,
        connect_timeout: Duration,
        read_timeout: Duration,
        retry_count: u32,
    ) -> Result<Self> {
        Ok(Self {
            client: ApiClient::new(base_url, api_key, connect_timeout)?,
            model: model.trim().to_owned(),
            retry_count,
            read_timeout,
        })
    }

    /// Создает клиент из AppConfig и API-ключа.
    pub fn from_config(config: &crate::config::schema::AppConfig, api_key: &str) -> Result<Self> {
        Self::new(
            &config.api_base_url,
            api_key,
            &config.enhance_model,
            Duration::from_secs(config.connect_timeout_sec as u64),
            Duration::from_secs(config.read_timeout_enhance_sec as u64),
            config.retry_count,
        )
    }

    /// После отказа API передаём причину вызывающему коду для доставки
    /// исходной расшифровки с предупреждением.
    async fn do_enhance(&self, raw_text: &str, language: Option<&str>) -> Result<String> {
        let instructions = build_instructions(language);
        let mut retries_left = self.retry_count;
        let mut rate_limit_retries: u32 = 0;

        loop {
            match self.send_request(&instructions, raw_text).await {
                Ok(enhanced) => {
                    return match validate_enhancement(raw_text, &enhanced) {
                        ValidationResult::Ok(text) | ValidationResult::Fallback(text) => Ok(text),
                    };
                }
                Err(e @ EnhanceError::RateLimited { retry_after_sec }) => {
                    rate_limit_retries += 1;
                    if rate_limit_retries > MAX_RATE_LIMIT_RETRIES {
                        return Err(e);
                    }
                    tracing::warn!(
                        status = 429,
                        "Enhance rate limited, waiting {retry_after_sec}s \
                         (attempt {rate_limit_retries}/{MAX_RATE_LIMIT_RETRIES})"
                    );
                    tokio::time::sleep(Duration::from_secs(retry_after_sec)).await;
                }
                Err(e) if retries_left == 0 || !Self::is_retryable(&e) => return Err(e),
                Err(e) => {
                    let attempt = self.retry_count - retries_left;
                    let backoff_sec = 1u64
                        .checked_shl(attempt)
                        .unwrap_or(MAX_BACKOFF_SEC)
                        .min(MAX_BACKOFF_SEC);
                    tracing::warn!(
                        error = %e,
                        "Enhance request failed (retry {}/{}), backoff {backoff_sec}s",
                        attempt + 1,
                        self.retry_count
                    );
                    tokio::time::sleep(Duration::from_secs(backoff_sec)).await;
                    retries_left -= 1;
                }
            }
        }
    }

    /// Определяет, стоит ли повторять запрос при данной ошибке.
    ///
    /// Timeout намеренно НЕ retryable: сервер принял запрос и генерирует ответ,
    /// разрыв соединения и повторный запрос только увеличивают задержку и
    /// стоимость. При timeout нужно либо ждать дольше, либо fallback к raw.
    fn is_retryable(err: &EnhanceError) -> bool {
        match err {
            EnhanceError::Network => true,
            EnhanceError::Http { status } => *status >= 500,
            _ => false,
        }
    }

    /// Одиночный HTTP-запрос к Responses API.
    async fn send_request(&self, instructions: &str, input: &str) -> Result<String> {
        // Для произвольной модели оставляем настройки API по умолчанию.
        // Даже наличие полей reasoning и text зависит от модели.
        let effort = match self.model.as_str() {
            "gpt-6-luna" | "gpt-6.1-terra" => Some("low"),
            "gpt-5-mini" | "gpt-5-mini-2025-08-07" => Some("minimal"),
            _ => None,
        };
        let body = ResponsesRequest {
            model: &self.model,
            instructions,
            input,
            reasoning: effort.map(|effort| ReasoningParam { effort }),
            text: effort.map(|_| TextParam { verbosity: "low" }),
        };

        let (resp, status) = self
            .client
            .enhance::<ResponsesResponse>(&body, self.read_timeout)
            .await?;

        if let Some(usage) = &resp.usage {
            let reasoning = usage
                .output_tokens_details
                .as_ref()
                .map(|d| d.reasoning_tokens)
                .unwrap_or(0);
            tracing::info!(
                input_tokens = usage.input_tokens,
                output_tokens = usage.output_tokens,
                reasoning_tokens = reasoning,
                "enhance API usage"
            );
        }

        let text = extract_output_text(&resp, status)?;
        tracing::debug!(
            status,
            items = resp.output.len(),
            text_bytes = text.len(),
            "enhance API response received"
        );
        Ok(text)
    }
}

impl EnhanceProvider for OpenAiEnhancer {
    async fn enhance(&self, raw_text: &str, language: Option<&str>) -> Result<String> {
        self.do_enhance(raw_text, language).await
    }
}

/// Формирует системный промпт с учетом языка.
fn build_instructions(language: Option<&str>) -> String {
    match language {
        Some(lang) if lang != "auto" => SYSTEM_PROMPT_WITH_LANG.replace("{lang}", lang),
        _ => SYSTEM_PROMPT.to_string(),
    }
}

/// Извлекает текст из ответа Responses API.
///
/// Берёт только items с `type == "message"` и content-блоки с `type == "output_text"`,
/// чтобы не включать reasoning-traces и служебные элементы в финальный текст.
fn extract_output_text(resp: &ResponsesResponse, status: u16) -> Result<String> {
    // В ответах без статуса сохраняем прежний разбор. Явно незавершённое
    // сообщение делает ненадёжным весь результат, даже при HTTP 200.
    if !matches!(resp.status.as_deref(), None | Some("completed")) {
        return Err(EnhanceError::InvalidResponse { status });
    }

    let mut text = String::new();
    for item in &resp.output {
        if !item.r#type.is_empty() && item.r#type != "message" {
            continue;
        }
        if !matches!(item.status.as_deref(), None | Some("completed")) {
            return Err(EnhanceError::InvalidResponse { status });
        }
        for block in &item.content {
            if block.r#type.is_empty() || block.r#type == "output_text" {
                text.push_str(&block.text);
            }
        }
    }

    if text.trim().is_empty() {
        return Err(EnhanceError::InvalidResponse { status });
    }

    Ok(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_should_be_created_with_valid_params() {
        let client = OpenAiEnhancer::new(
            "https://api.openai.com",
            "test-key",
            "gpt-5-mini",
            Duration::from_secs(5),
            Duration::from_secs(15),
            3,
        );
        assert!(client.is_ok());
    }

    #[test]
    fn client_should_accept_the_trusted_base_url_with_a_trailing_slash() {
        let client = OpenAiEnhancer::new(
            "https://api.openai.com/",
            "test-key",
            "gpt-5-mini",
            Duration::from_secs(5),
            Duration::from_secs(15),
            3,
        );
        assert!(client.is_ok());
    }

    #[test]
    fn client_should_store_model_from_constructor() {
        // Given / When
        let client = OpenAiEnhancer::new(
            "https://api.openai.com",
            "key",
            "my-custom-model",
            Duration::from_secs(5),
            Duration::from_secs(15),
            2,
        )
        .unwrap();

        // Then
        assert_eq!(client.model, "my-custom-model");
    }

    #[test]
    fn from_config_should_use_config_values() {
        // Given
        let config = crate::config::schema::AppConfig {
            enhance_model: "custom-enhance".to_string(),
            connect_timeout_sec: 10,
            read_timeout_enhance_sec: 30,
            retry_count: 5,
            ..Default::default()
        };

        // When
        let client = OpenAiEnhancer::from_config(&config, "api-key-123").unwrap();

        // Then
        assert_eq!(client.model, "custom-enhance");
        assert_eq!(client.retry_count, 5);
        assert_eq!(client.read_timeout, Duration::from_secs(30));
    }

    #[test]
    fn from_config_should_reject_an_untrusted_destination_before_sending_text() {
        for endpoint in [
            "https://api.openai.com.invalid",
            "http://api.openai.com",
            "https://api.openai.com:8443",
        ] {
            let config = crate::config::schema::AppConfig {
                api_base_url: endpoint.into(),
                ..Default::default()
            };
            assert!(matches!(
                OpenAiEnhancer::from_config(&config, "test-api-key"),
                Err(EnhanceError::UntrustedEndpoint)
            ));
        }
    }

    #[test]
    fn is_retryable_should_return_true_for_network_error() {
        assert!(OpenAiEnhancer::is_retryable(&EnhanceError::Network));
    }

    #[test]
    fn is_retryable_should_return_false_for_timeout() {
        // Timeout намеренно не retryable: сервер принял запрос и генерирует ответ.
        // Повторный запрос создаст дубль и увеличит стоимость.
        assert!(!OpenAiEnhancer::is_retryable(&EnhanceError::Timeout));
    }

    #[test]
    fn is_retryable_should_return_true_for_5xx() {
        assert!(OpenAiEnhancer::is_retryable(&EnhanceError::Http {
            status: 500
        }));
        assert!(OpenAiEnhancer::is_retryable(&EnhanceError::Http {
            status: 503
        }));
    }

    #[test]
    fn is_retryable_should_return_false_for_auth_error() {
        assert!(!OpenAiEnhancer::is_retryable(&EnhanceError::AuthFailed));
    }

    #[test]
    fn is_retryable_should_return_false_for_400() {
        assert!(!OpenAiEnhancer::is_retryable(&EnhanceError::Http {
            status: 400
        }));
    }

    #[test]
    fn is_retryable_should_return_false_for_rate_limited() {
        assert!(!OpenAiEnhancer::is_retryable(&EnhanceError::RateLimited {
            retry_after_sec: 5,
        }));
    }

    #[test]
    fn build_instructions_should_return_default_prompt_for_none() {
        let result = build_instructions(None);
        assert_eq!(result, SYSTEM_PROMPT);
    }

    #[test]
    fn build_instructions_should_return_default_prompt_for_auto() {
        let result = build_instructions(Some("auto"));
        assert_eq!(result, SYSTEM_PROMPT);
    }

    #[test]
    fn build_instructions_should_include_language() {
        let result = build_instructions(Some("ru"));
        assert!(result.contains("ru"));
        assert!(result.contains("text post-processor"));
    }

    #[test]
    fn extract_output_text_should_get_text_from_valid_response() {
        // Given
        let resp = ResponsesResponse {
            output: vec![OutputItem {
                content: vec![ContentBlock {
                    text: "Hello, world!".to_string(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };

        // When
        let result = extract_output_text(&resp, 200);

        // Then
        assert_eq!(result.unwrap(), "Hello, world!");
    }

    #[test]
    fn extract_output_text_should_join_multiple_blocks() {
        // Given
        let resp = ResponsesResponse {
            output: vec![OutputItem {
                content: vec![
                    ContentBlock {
                        text: "Hello, ".to_string(),
                        ..Default::default()
                    },
                    ContentBlock {
                        text: "world!".to_string(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };

        // When
        let result = extract_output_text(&resp, 200);

        // Then
        assert_eq!(result.unwrap(), "Hello, world!");
    }

    #[test]
    fn extract_output_text_should_fail_on_empty_output() {
        // Given
        let resp = ResponsesResponse {
            output: vec![],
            ..Default::default()
        };

        // When
        let result = extract_output_text(&resp, 202);

        // Then
        assert!(matches!(
            result.unwrap_err(),
            EnhanceError::InvalidResponse { status: 202 }
        ));
    }

    #[test]
    fn extract_output_text_should_fail_on_whitespace_only_text() {
        // Given
        let resp = ResponsesResponse {
            output: vec![OutputItem {
                content: vec![ContentBlock {
                    text: "   ".to_string(),
                    ..Default::default()
                }],
                ..Default::default()
            }],
            ..Default::default()
        };

        // When
        let result = extract_output_text(&resp, 200);

        // Then
        assert!(matches!(
            result.unwrap_err(),
            EnhanceError::InvalidResponse { status: 200 }
        ));
    }

    #[test]
    fn extract_output_text_should_ignore_output_items_without_content() {
        // Given: смешанный вывод - reasoning-элемент (пустой content) и message-элемент (с текстом).
        // Responses API может возвращать reasoning/служебные элементы без content-блоков.
        let resp = ResponsesResponse {
            output: vec![
                OutputItem {
                    content: vec![],
                    ..Default::default()
                },
                OutputItem {
                    content: vec![ContentBlock {
                        text: "Corrected text.".to_string(),
                        ..Default::default()
                    }],
                    ..Default::default()
                },
            ],
            ..Default::default()
        };

        // When
        let result = extract_output_text(&resp, 200);

        // Then
        assert_eq!(result.unwrap(), "Corrected text.");
    }

    #[test]
    fn extract_output_text_should_skip_reasoning_items() {
        // Given: API возвращает reasoning-item (type="reasoning") и message-item (type="message").
        // reasoning-item не должен попасть в финальный текст, даже если у него есть content.
        let resp = ResponsesResponse {
            status: Some("completed".into()),
            output: vec![
                OutputItem {
                    r#type: "reasoning".to_string(),
                    status: Some("incomplete".into()),
                    content: vec![ContentBlock {
                        r#type: "output_text".to_string(),
                        text: "internal reasoning trace".to_string(),
                    }],
                },
                OutputItem {
                    r#type: "message".to_string(),
                    status: Some("completed".into()),
                    content: vec![ContentBlock {
                        r#type: "output_text".to_string(),
                        text: "Final answer.".to_string(),
                    }],
                },
            ],
            ..Default::default()
        };

        // When
        let result = extract_output_text(&resp, 200);

        // Then: только message-item попадает в результат
        assert_eq!(result.unwrap(), "Final answer.");
    }

    #[test]
    fn extract_output_text_should_ignore_content_blocks_without_text() {
        // Given: output item со смешанными content-блоками, часть имеет пустой text
        // (например, refusal-блоки или image-блоки, которые десериализуются с "").
        let resp = ResponsesResponse {
            output: vec![OutputItem {
                content: vec![
                    ContentBlock {
                        text: String::new(),
                        ..Default::default()
                    },
                    ContentBlock {
                        text: "Real output.".to_string(),
                        ..Default::default()
                    },
                    ContentBlock {
                        text: String::new(),
                        ..Default::default()
                    },
                ],
                ..Default::default()
            }],
            ..Default::default()
        };

        // When
        let result = extract_output_text(&resp, 200);

        // Then
        assert_eq!(result.unwrap(), "Real output.");
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use wiremock::matchers::{body_json, header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn make_responses_json(text: &str) -> serde_json::Value {
        serde_json::json!({
            "id": "resp_test",
            "output": [{
                "type": "message",
                "content": [{
                    "type": "output_text",
                    "text": text
                }]
            }]
        })
    }

    async fn create_test_client(base_url: &str) -> OpenAiEnhancer {
        OpenAiEnhancer::new(
            base_url,
            "test-api-key",
            "gpt-5-mini",
            Duration::from_secs(5),
            Duration::from_secs(10),
            2,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn enhance_should_return_improved_text() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(make_responses_json("Hello, world!")),
            )
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_enhance("hello world", None).await;

        // Then
        assert_eq!(result.unwrap(), "Hello, world!");
    }

    #[tokio::test]
    async fn enhance_should_discard_partial_text_when_response_or_message_is_incomplete() {
        let raw = "первая часть и важный конец";
        for (response_status, message_status) in
            [("incomplete", "completed"), ("completed", "incomplete")]
        {
            let server = MockServer::start().await;
            let response = serde_json::json!({
                "status": response_status,
                "output": [{
                    "type": "message",
                    "status": "completed",
                    "content": [{"type": "output_text", "text": "Первая часть "}]
                }, {
                    "type": "message",
                    "status": message_status,
                    "content": [{"type": "output_text", "text": "и"}]
                }]
            });
            Mock::given(method("POST"))
                .and(path("/v1/responses"))
                .respond_with(ResponseTemplate::new(200).set_body_json(response))
                .expect(1)
                .mount(&server)
                .await;

            let client = create_test_client(&server.uri()).await;
            assert_eq!(
                client.do_enhance(raw, None).await,
                Err(EnhanceError::InvalidResponse { status: 200 })
            );
        }
    }

    #[tokio::test]
    async fn enhance_should_report_empty_response_without_retrying() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(200).set_body_json(make_responses_json("")))
            .expect(1)
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_enhance("hello world", None).await;

        // Then
        assert_eq!(result, Err(EnhanceError::InvalidResponse { status: 200 }));
    }

    #[tokio::test]
    async fn enhance_should_fallback_on_hallucination() {
        // Given: модель возвращает значительно больше текста, чем во входе
        let server = MockServer::start().await;
        let hallucinated = "this is a very long hallucinated response that has way too many \
            words compared to the original input text and should be detected as a hallucination \
            by our validation logic because the ratio exceeds the maximum allowed threshold";

        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(make_responses_json(hallucinated)),
            )
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_enhance("hello world test", None).await;

        // Then: fallback к исходному тексту — обнаружена галлюцинация
        assert_eq!(result.unwrap(), "hello world test");
    }

    #[tokio::test]
    async fn enhance_should_retry_on_server_error() {
        // Given: первый запрос → 500, второй → 200
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(500).set_body_string("error"))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(make_responses_json("Recovered text.")),
            )
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_enhance("recovered text", None).await;

        // Then
        assert_eq!(result.unwrap(), "Recovered text.");
    }

    #[tokio::test]
    async fn enhance_should_stop_at_a_redirect_on_the_first_attempt_or_a_retry() {
        let recipient = MockServer::start().await;
        let raw = "TEST-PRIVATE original text";
        for (status, after_error) in [(307u16, false), (308, true)] {
            let server = MockServer::start().await;
            if after_error {
                Mock::given(method("POST"))
                    .and(path("/v1/responses"))
                    .respond_with(ResponseTemplate::new(500).set_body_string("TEST-ECHO-500"))
                    .up_to_n_times(1)
                    .expect(1)
                    .mount(&server)
                    .await;
            }
            let destination = if after_error {
                format!("{}/unexpected", recipient.uri())
            } else {
                "/unexpected".to_string()
            };
            Mock::given(method("POST"))
                .and(path("/v1/responses"))
                .respond_with(
                    ResponseTemplate::new(status).append_header("Location", destination.as_str()),
                )
                .expect(1)
                .mount(&server)
                .await;

            let client = create_test_client(&server.uri()).await;
            assert_eq!(
                client.enhance(raw, None).await,
                Err(EnhanceError::Http { status })
            );
            let attempts = server.received_requests().await.unwrap();
            assert_eq!(attempts.len(), if after_error { 2 } else { 1 });
            assert!(recipient.received_requests().await.unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn enhance_should_report_auth_failure_without_retrying() {
        // Given: always 401
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(401))
            .expect(1)
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_enhance("my original text", None).await;

        // Then
        assert_eq!(result, Err(EnhanceError::AuthFailed));
    }

    #[tokio::test]
    async fn enhance_should_report_server_error_after_exhausting_retries() {
        // Given: always 500
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(500).set_body_string("TEST-ECHO-500 my text here"))
            .expect(3)
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_enhance("my text here", None).await;

        // Then
        assert_eq!(result, Err(EnhanceError::Http { status: 500 }));
    }

    #[tokio::test]
    async fn enhance_should_report_exhausted_credits_without_retrying() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(
                ResponseTemplate::new(429)
                    .append_header("Retry-After", "1")
                    .set_body_json(serde_json::json!({
                        "error": {
                            "type": "insufficient_quota",
                            "code": "credit_balance_exhausted",
                            "message": "TEST-PRIVATE-INPUT test-api-key"
                        }
                    })),
            )
            .expect(1)
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;
        let error = client
            .enhance("TEST-PRIVATE-INPUT", None)
            .await
            .unwrap_err();

        assert!(!matches!(error, EnhanceError::RateLimited { .. }));
        assert!(error.to_string().contains("HTTP 429"));
        for message in [error.to_string(), format!("{error:?}")] {
            assert!(!message.contains("TEST-PRIVATE-INPUT"));
            assert!(!message.contains("test-api-key"));
        }
    }

    #[tokio::test]
    async fn enhance_should_handle_rate_limiting() {
        // Given: first -> 429, second -> 200
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(429).append_header("Retry-After", "1"))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(make_responses_json("After rate limit.")),
            )
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_enhance("after rate limit", None).await;

        // Then
        assert_eq!(result.unwrap(), "After rate limit.");
    }

    #[tokio::test]
    async fn enhance_should_not_retry_on_400() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(400).set_body_string("bad request"))
            .expect(1)
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_enhance("some text", None).await;

        // Then
        assert_eq!(result, Err(EnhanceError::Http { status: 400 }));
    }

    #[tokio::test]
    async fn enhance_should_send_only_supported_model_parameters() {
        for (model, effort) in [
            ("gpt-6-luna", Some("low")),
            ("gpt-6.1-terra", Some("low")),
            ("gpt-5-mini", Some("minimal")),
            ("custom-model", None),
        ] {
            let server = MockServer::start().await;
            let mut expected = serde_json::json!({
                "model": model,
                "instructions": SYSTEM_PROMPT,
                "input": "test text"
            });
            if let Some(effort) = effort {
                expected["reasoning"] = serde_json::json!({ "effort": effort });
                expected["text"] = serde_json::json!({ "verbosity": "low" });
            }
            Mock::given(method("POST"))
                .and(path("/v1/responses"))
                .and(header("authorization", "Bearer test-api-key"))
                .and(header("content-type", "application/json"))
                .and(body_json(expected))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(make_responses_json("Test text.")),
                )
                .expect(1)
                .mount(&server)
                .await;

            let config = crate::config::schema::AppConfig {
                api_base_url: format!("{}/", server.uri()),
                enhance_model: format!(" {model} "),
                ..Default::default()
            };
            let client = OpenAiEnhancer::from_config(&config, "test-api-key").unwrap();

            assert_eq!(
                client.enhance("test text", None).await.unwrap(),
                "Test text."
            );
        }
    }

    #[tokio::test]
    async fn enhance_should_handle_invalid_json_response() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(200).set_body_string("not json"))
            .expect(1)
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_enhance("original text here", None).await;

        // Then
        assert_eq!(result, Err(EnhanceError::InvalidResponse { status: 200 }));
    }

    #[tokio::test]
    async fn enhance_should_timeout_on_slow_response() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(make_responses_json("too late"))
                    .set_delay(Duration::from_secs(10)),
            )
            .expect(1)
            .mount(&server)
            .await;

        let client = OpenAiEnhancer::new(
            &server.uri(),
            "test-api-key",
            "gpt-5-mini",
            Duration::from_secs(5),
            Duration::from_millis(200),
            2,
        )
        .unwrap();

        // When
        let result = client.do_enhance("my text", None).await;

        // Then
        assert_eq!(result, Err(EnhanceError::Timeout));
    }

    #[tokio::test]
    async fn send_request_should_return_invalid_response_for_unparseable_json_body() {
        // Given: сервер возвращает 200, но с невалидным JSON, который нельзя
        // распарсить как ResponsesResponse. Ошибка должна быть InvalidResponse, не Network.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(200).set_body_string("{not valid json!}"))
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;
        let instructions = build_instructions(None);

        // When
        let result = client.send_request(&instructions, "test input").await;

        // Then: тип ошибки должен быть InvalidResponse для однозначной диагностики
        let err = result.unwrap_err();
        assert!(
            matches!(err, EnhanceError::InvalidResponse { status: 200 }),
            "ожидался InvalidResponse, получено: {err:?}"
        );
    }

    #[tokio::test]
    async fn request_errors_should_keep_status_without_echoed_input_key_or_response() {
        let input = "TEST-PRIVATE-INPUT";
        for (status, marker) in [
            (400u16, "TEST-ECHO-400"),
            (500, "TEST-ECHO-500"),
            (200, "TEST-DECODE-200"),
        ] {
            let server = MockServer::start().await;
            // Строка вместо массива output может попасть в исходное сообщение ошибки serde.
            let response = serde_json::json!({
                "output": format!("{marker} {input} test-api-key")
            });
            Mock::given(method("POST"))
                .and(path("/v1/responses"))
                .respond_with(ResponseTemplate::new(status).set_body_json(response))
                .expect(1)
                .mount(&server)
                .await;

            let client = create_test_client(&server.uri()).await;
            let error = client.send_request(SYSTEM_PROMPT, input).await.unwrap_err();
            let expected = if status == 200 {
                EnhanceError::InvalidResponse { status }
            } else {
                EnhanceError::Http { status }
            };
            assert_eq!(error, expected);
            for message in [error.to_string(), format!("{error:?}")] {
                assert!(message.contains(&status.to_string()));
                for private in [marker, input, "test-api-key"] {
                    assert!(!message.contains(private));
                }
            }
        }
    }
}
