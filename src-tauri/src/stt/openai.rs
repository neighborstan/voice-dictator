use std::time::Duration;

use bytes::Bytes;
use serde::Deserialize;

use super::{Result, SttProvider};
use crate::api::{ApiClient, ApiError};

/// Максимум повторных попыток при rate limiting (429).
const MAX_RATE_LIMIT_RETRIES: u32 = 5;

/// Верхняя граница задержки backoff (секунды).
const MAX_BACKOFF_SEC: u64 = 16;

/// Клиент для OpenAI STT API.
///
/// Выполняет `POST /v1/audio/transcriptions` с multipart-данными.
/// Поддерживает retry с exponential backoff и обработку rate limiting (429).
pub struct OpenAiSttClient {
    client: ApiClient,
    model: String,
    retry_count: u32,
    read_timeout: Duration,
}

#[derive(Deserialize)]
struct TranscriptionResponse {
    text: String,
}

impl OpenAiSttClient {
    /// Создает клиент OpenAI STT API.
    ///
    /// - `base_url` - адрес API, проверяемый общим клиентом
    /// - `api_key` - Bearer-токен
    /// - `model` - модель STT из конфига
    /// - `connect_timeout` - таймаут установки соединения
    /// - `read_timeout` - таймаут ожидания ответа
    /// - `retry_count` - повторы при сбоях сети и ответах 5xx, для временных 429 действует отдельный лимит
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
            model: model.trim().to_string(),
            retry_count,
            read_timeout,
        })
    }

    /// Создает клиент из AppConfig и API-ключа.
    pub fn from_config(config: &crate::config::schema::AppConfig, api_key: &str) -> Result<Self> {
        Self::new(
            &config.api_base_url,
            api_key,
            &config.stt_model,
            Duration::from_secs(config.connect_timeout_sec as u64),
            Duration::from_secs(config.read_timeout_stt_sec as u64),
            config.retry_count,
        )
    }

    /// Транскрипция с retry и rate limiting.
    async fn do_transcribe(&self, audio: &[u8], language: Option<&str>) -> Result<String> {
        let audio_bytes = Bytes::copy_from_slice(audio);
        let mut retries_left = self.retry_count;
        let mut rate_limit_retries: u32 = 0;

        loop {
            match self.send_request(audio_bytes.clone(), language).await {
                Ok(text) => return Ok(text),
                Err(e @ ApiError::RateLimited { retry_after_sec }) => {
                    rate_limit_retries += 1;
                    if rate_limit_retries > MAX_RATE_LIMIT_RETRIES {
                        return Err(e.into());
                    }
                    tracing::warn!(
                        "STT rate limited (HTTP 429), waiting {retry_after_sec}s \
                         (attempt {rate_limit_retries}/{MAX_RATE_LIMIT_RETRIES})"
                    );
                    tokio::time::sleep(Duration::from_secs(retry_after_sec)).await;
                }
                Err(e) if retries_left == 0 || !Self::is_retryable(e) => return Err(e.into()),
                Err(e) => {
                    let attempt = self.retry_count - retries_left;
                    let backoff_sec = 1u64
                        .checked_shl(attempt)
                        .unwrap_or(MAX_BACKOFF_SEC)
                        .min(MAX_BACKOFF_SEC);
                    tracing::warn!(
                        "STT request failed (retry {}/{}), backoff {backoff_sec}s: {e}",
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
    fn is_retryable(err: ApiError) -> bool {
        matches!(
            err,
            ApiError::Network | ApiError::Timeout | ApiError::Http { status: 500..=599 }
        )
    }

    /// Одиночный HTTP-запрос транскрипции.
    async fn send_request(
        &self,
        audio: Bytes,
        language: Option<&str>,
    ) -> std::result::Result<String, ApiError> {
        let file_part = reqwest::multipart::Part::stream(audio)
            .file_name("audio.ogg")
            .mime_str("audio/ogg")
            .map_err(|_| ApiError::Request)?;

        let mut form = reqwest::multipart::Form::new()
            .text("model", self.model.clone())
            .text("response_format", "json")
            .part("file", file_part);

        if let Some(lang) = language.filter(|lang| *lang != "auto") {
            let field = match self.model.as_str() {
                "gpt-transcribe" => "languages[]",
                _ => "language",
            };
            form = form.text(field, lang.to_string());
        }

        let (body, _) = self
            .client
            .transcribe::<TranscriptionResponse>(form, self.read_timeout)
            .await?;

        Ok(body.text)
    }
}

impl SttProvider for OpenAiSttClient {
    async fn transcribe(&self, audio: &[u8], language: Option<&str>) -> Result<String> {
        self.do_transcribe(audio, language).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stt::SttError;

    #[test]
    fn client_should_be_created_with_valid_params() {
        let client = OpenAiSttClient::new(
            "https://api.openai.com",
            "test-key",
            "gpt-4o-mini-transcribe",
            Duration::from_secs(5),
            Duration::from_secs(30),
            3,
        );
        assert!(client.is_ok());
    }

    #[test]
    fn from_config_should_reject_untrusted_endpoint_before_transcription() {
        for endpoint in [
            "http://api.openai.com",
            "https://api.openai.com.example.invalid",
            "https://api.openai.com:8443",
            "https://api.openai.com/other",
        ] {
            let config = crate::config::schema::AppConfig {
                api_base_url: endpoint.into(),
                ..Default::default()
            };
            assert!(matches!(
                OpenAiSttClient::from_config(&config, "test-key"),
                Err(SttError::Api(ApiError::UntrustedEndpoint))
            ));
        }
    }

    #[test]
    fn client_should_store_model_from_constructor() {
        // Given / When
        let client = OpenAiSttClient::new(
            "https://api.openai.com",
            "key",
            "my-custom-model",
            Duration::from_secs(5),
            Duration::from_secs(30),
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
            api_base_url: "https://api.openai.com/".to_string(),
            stt_model: "custom-stt".to_string(),
            connect_timeout_sec: 10,
            read_timeout_stt_sec: 60,
            retry_count: 5,
            ..Default::default()
        };

        // When
        let client = OpenAiSttClient::from_config(&config, "api-key-123").unwrap();

        // Then
        assert_eq!(client.read_timeout, Duration::from_secs(60));
        assert_eq!(client.model, "custom-stt");
        assert_eq!(client.retry_count, 5);
    }

    #[test]
    fn is_retryable_should_return_true_for_network_error() {
        assert!(OpenAiSttClient::is_retryable(ApiError::Network));
    }

    #[test]
    fn is_retryable_should_return_true_for_timeout() {
        assert!(OpenAiSttClient::is_retryable(ApiError::Timeout));
    }

    #[test]
    fn is_retryable_should_return_true_for_5xx() {
        assert!(OpenAiSttClient::is_retryable(ApiError::Http {
            status: 500
        }));
        assert!(OpenAiSttClient::is_retryable(ApiError::Http {
            status: 503
        }));
    }

    #[test]
    fn is_retryable_should_return_false_for_auth_error() {
        assert!(!OpenAiSttClient::is_retryable(ApiError::AuthFailed));
    }

    #[test]
    fn is_retryable_should_return_false_for_400() {
        assert!(!OpenAiSttClient::is_retryable(ApiError::Http {
            status: 400
        }));
    }

    #[test]
    fn is_retryable_should_return_false_for_rate_limited() {
        assert!(!OpenAiSttClient::is_retryable(ApiError::RateLimited {
            retry_after_sec: 5,
        }));
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::stt::SttError;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Match, Mock, MockServer, Request, ResponseTemplate};

    fn make_test_audio() -> Vec<u8> {
        vec![0x4f, 0x67, 0x67, 0x53, 0x00, 0x02, 0x00, 0x00]
    }

    fn assert_safe_error(error: &SttError, status: u16, marker: &str) {
        for rendered in [error.to_string(), format!("{error:?}")] {
            assert!(rendered.contains(&status.to_string()));
            for value in [marker, "test-api-key", "TEST-AUDIO"] {
                assert!(!rendered.contains(value));
            }
        }
    }

    /// Matches if the raw request body contains the given substring.
    ///
    /// Useful for verifying multipart form fields without full parsing.
    struct BodyContains(String);

    impl Match for BodyContains {
        fn matches(&self, request: &Request) -> bool {
            let body = String::from_utf8_lossy(&request.body);
            body.contains(&self.0)
        }
    }

    async fn create_test_client(base_url: &str) -> OpenAiSttClient {
        OpenAiSttClient::new(
            base_url,
            "test-api-key",
            "gpt-4o-mini-transcribe",
            Duration::from_secs(5),
            Duration::from_secs(10),
            2,
        )
        .unwrap()
    }

    #[tokio::test]
    async fn transcribe_should_return_text_on_success() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .and(header("Authorization", "Bearer test-api-key"))
            .and(BodyContains("gpt-4o-mini-transcribe".into()))
            .and(BodyContains("audio.ogg".into()))
            .and(BodyContains("audio/ogg".into()))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "text": "hello world" })),
            )
            .mount(&server)
            .await;

        let client = create_test_client(&format!("{}/", server.uri())).await;

        // When
        let result = client.do_transcribe(&make_test_audio(), None).await;

        // Then
        assert_eq!(result.unwrap(), "hello world");
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert!(!String::from_utf8_lossy(&requests[0].body).contains("name=\"language\""));
    }

    #[tokio::test]
    async fn transcribe_should_never_forward_audio_or_key_on_redirect() {
        let other = MockServer::start().await;
        for status in [307, 308] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/v1/audio/transcriptions"))
                .respond_with(
                    ResponseTemplate::new(status)
                        .append_header("Location", format!("{}/TEST-REDIRECT", other.uri())),
                )
                .expect(1)
                .mount(&server)
                .await;

            let client = create_test_client(&server.uri()).await;
            let error = client.transcribe(b"TEST-AUDIO", None).await.unwrap_err();
            assert!(
                matches!(error, SttError::Api(ApiError::Http { status: code }) if code == status)
            );
            assert_safe_error(&error, status, "TEST-REDIRECT");
            assert!(other.received_requests().await.unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn transcribe_should_fail_on_401() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_transcribe(&make_test_audio(), None).await;

        // Then
        assert!(matches!(
            result.unwrap_err(),
            SttError::Api(ApiError::AuthFailed)
        ));
    }

    #[tokio::test]
    async fn transcribe_should_handle_rate_limiting() {
        // Given: first request -> 429, second -> 200
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(ResponseTemplate::new(429).append_header("Retry-After", "1"))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "text": "after rate limit" })),
            )
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_transcribe(&make_test_audio(), None).await;

        // Then
        assert_eq!(result.unwrap(), "after rate limit");
    }

    #[tokio::test]
    async fn transcribe_should_not_retry_when_credits_are_exhausted_even_with_retry_after() {
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(429)
                    .append_header("Retry-After", "1")
                    .set_body_json(serde_json::json!({
                        "error": {
                            "code": "credit_balance_exhausted",
                            "type": "insufficient_quota",
                            "message": "TEST-ECHO-429"
                        }
                    })),
            )
            .expect(1)
            .mount(&server)
            .await;
        let client = create_test_client(&server.uri()).await;

        let error = client.transcribe(b"TEST-AUDIO", None).await.unwrap_err();

        assert!(!matches!(
            error,
            SttError::Api(ApiError::RateLimited { .. })
        ));
        assert!(error.to_string().contains("HTTP 429"));
        assert!(!error.to_string().contains("TEST-ECHO-429"));
    }

    #[tokio::test]
    async fn transcribe_should_retry_on_5xx() {
        // Given: first request -> 500, second -> 200
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("error"))
            .up_to_n_times(1)
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "text": "recovered" })),
            )
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_transcribe(&make_test_audio(), None).await;

        // Then
        assert_eq!(result.unwrap(), "recovered");
    }

    #[tokio::test]
    async fn transcribe_should_fail_after_exhausting_retries() {
        // Given: always 500
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(ResponseTemplate::new(500).set_body_string("TEST-ECHO-500"))
            .expect(3)
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let error = client.do_transcribe(b"TEST-AUDIO", None).await.unwrap_err();

        // Then
        assert!(matches!(
            error,
            SttError::Api(ApiError::Http { status: 500 })
        ));
        assert_safe_error(&error, 500, "TEST-ECHO-500");
    }

    #[tokio::test]
    async fn transcribe_should_not_retry_on_400() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(ResponseTemplate::new(400).set_body_string("TEST-ECHO-400"))
            .expect(1) // should be called only once
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let error = client.do_transcribe(b"TEST-AUDIO", None).await.unwrap_err();

        // Then
        assert!(matches!(
            error,
            SttError::Api(ApiError::Http { status: 400 })
        ));
        assert_safe_error(&error, 400, "TEST-ECHO-400");
    }

    #[tokio::test]
    async fn transcribe_should_return_empty_text_as_is() {
        // Given: API возвращает только пробелы.
        // STT клиент не интерпретирует содержимое - возвращает текст как есть.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "text": "   " })),
            )
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let result = client.do_transcribe(&make_test_audio(), None).await;

        // Then
        assert_eq!(result.unwrap(), "   ");
    }

    #[tokio::test]
    async fn transcribe_should_fail_on_invalid_json() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(ResponseTemplate::new(200).set_body_string("TEST-DECODE-200"))
            .expect(1)
            .mount(&server)
            .await;

        let client = create_test_client(&server.uri()).await;

        // When
        let error = client.do_transcribe(b"TEST-AUDIO", None).await.unwrap_err();

        // Then
        assert!(matches!(
            error,
            SttError::Api(ApiError::InvalidResponse { status: 200 })
        ));
        assert_safe_error(&error, 200, "TEST-DECODE-200");
    }

    #[tokio::test]
    async fn transcribe_should_send_only_the_language_field_supported_by_the_model() {
        for (model, language, expected_field) in [
            (" gpt-transcribe ", Some("ru"), Some("languages[]")),
            ("gpt-4o-mini-transcribe", Some("ru"), Some("language")),
            ("gpt-transcribe", Some("auto"), None),
            ("gpt-transcribe", None, None),
        ] {
            let server = MockServer::start().await;
            Mock::given(method("POST"))
                .and(path("/v1/audio/transcriptions"))
                .respond_with(
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({ "text": "test" })),
                )
                .expect(1)
                .mount(&server)
                .await;
            let config = crate::config::schema::AppConfig {
                api_base_url: server.uri(),
                stt_model: model.into(),
                ..Default::default()
            };
            let client = OpenAiSttClient::from_config(&config, "test-api-key").unwrap();

            client
                .transcribe(&make_test_audio(), language)
                .await
                .unwrap();

            let requests = server.received_requests().await.unwrap();
            let body = String::from_utf8_lossy(&requests[0].body);
            assert!(body.contains(&format!("name=\"model\"\r\n\r\n{}\r\n", model.trim())));
            assert_eq!(
                body.matches("name=\"language").count(),
                usize::from(expected_field.is_some())
            );
            if let Some(field) = expected_field {
                assert!(body.contains(&format!("name=\"{field}\"\r\n\r\nru\r\n")));
            }
        }
    }

    #[tokio::test]
    async fn transcribe_should_timeout_on_slow_response() {
        // Given: server delays response longer than read_timeout
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "text": "too late" }))
                    .set_delay(Duration::from_secs(10)),
            )
            .mount(&server)
            .await;

        // Client with very short read_timeout and no retries
        let client = OpenAiSttClient::new(
            &server.uri(),
            "test-api-key",
            "gpt-4o-mini-transcribe",
            Duration::from_secs(5),
            Duration::from_millis(200), // very short read timeout
            0,                          // no retries
        )
        .unwrap();

        // When
        let result = client.do_transcribe(&make_test_audio(), None).await;

        // Then
        assert!(matches!(
            result.unwrap_err(),
            SttError::Api(ApiError::Timeout)
        ));
    }
}
