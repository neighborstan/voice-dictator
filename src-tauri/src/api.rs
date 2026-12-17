//! Общее назначение запросов с ключом, правила HTTP и безопасная диагностика.

use std::time::Duration;

use reqwest::header::{HeaderMap, HeaderValue, AUTHORIZATION, RETRY_AFTER};
use reqwest::{Client, RequestBuilder, Response, StatusCode};
use serde::de::DeserializeOwned;
use serde::Serialize;

pub(crate) const BASE_URL: &str = "https://api.openai.com";
const KEY_CHECK_TIMEOUT: Duration = Duration::from_secs(10);

/// Совместимость с записью корня со слешем и явным стандартным портом.
/// В запросы уходит только константа. Даже нормализуемые пути, userinfo,
/// поддомены и параметры из файла настроек недопустимы.
pub(crate) fn is_trusted_base(value: &str) -> bool {
    let origin = value.strip_suffix('/').unwrap_or(value);
    origin
        .strip_suffix(":443")
        .unwrap_or(origin)
        .eq_ignore_ascii_case(BASE_URL)
}

fn destination(value: &str) -> Result<&str, ApiError> {
    if is_trusted_base(value) {
        return Ok(BASE_URL);
    }
    // Локальные имитаторы доступны лишь в тестовой сборке. Этот путь
    // не меняет правила чтения и сохранения пользовательских настроек.
    #[cfg(test)]
    {
        let local = value.strip_suffix('/').unwrap_or(value);
        if let Some(port) = local.strip_prefix("http://127.0.0.1:") {
            if port
                .parse::<u16>()
                .is_ok_and(|n| n > 0 && n.to_string() == port)
            {
                return Ok(local);
            }
        }
    }
    Err(ApiError::UntrustedEndpoint)
}

/// Тело ответа, заголовки и исходные ошибки библиотек могут содержать
/// секреты. В том числе в Debug сохраняем только категории и числа.
#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum ApiError {
    #[error("untrusted API address, expected https://api.openai.com")]
    UntrustedEndpoint,
    #[error("invalid API key format")]
    InvalidKey,
    #[error("could not initialize the API client")]
    Client,
    #[error("could not prepare the API request")]
    Request,
    #[error("network error")]
    Network,
    #[error("request timeout")]
    Timeout,
    #[error("authentication failed (HTTP 401): check API key")]
    AuthFailed,
    #[error("rate limited (HTTP 429), retry after {retry_after_sec}s")]
    RateLimited { retry_after_sec: u64 },
    #[error("{reason} (HTTP {status})", reason = http_reason(*.status))]
    Http { status: u16 },
    #[error("timeout while reading API response (HTTP {status})")]
    ResponseTimeout { status: u16 },
    #[error("could not read API response (HTTP {status})")]
    ResponseRead { status: u16 },
    #[error("invalid response format (HTTP {status})")]
    InvalidResponse { status: u16 },
}

fn http_reason(status: u16) -> &'static str {
    match status {
        300..=399 => "API redirect blocked",
        403 => "API access denied",
        400..=499 => "API rejected the request",
        500..=599 => "API server error",
        _ => "unexpected API response",
    }
}

impl ApiError {
    fn transport(error: reqwest::Error) -> Self {
        if error.is_timeout() {
            Self::Timeout
        } else if error.is_builder() {
            Self::Request
        } else {
            Self::Network
        }
    }
}

/// Адрес и авторизация проверяются вместе. Вызывающий код передаёт
/// только параметры конкретной операции и не может менять получателя.
pub(crate) struct ApiClient {
    http: Client,
    origin: String,
}

impl ApiClient {
    pub(crate) fn new(
        base_url: &str,
        key: &str,
        connect_timeout: Duration,
    ) -> Result<Self, ApiError> {
        let origin = destination(base_url)?;
        if key.is_empty() || !key.bytes().all(|byte| byte.is_ascii_graphic()) {
            return Err(ApiError::InvalidKey);
        }
        let mut token =
            HeaderValue::try_from(format!("Bearer {key}")).map_err(|_| ApiError::InvalidKey)?;
        token.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, token);
        let builder = Client::builder()
            .default_headers(headers)
            .connect_timeout(connect_timeout)
            .user_agent(concat!("VoiceDictator/", env!("CARGO_PKG_VERSION")))
            .redirect(reqwest::redirect::Policy::none());
        #[cfg(not(test))]
        let builder = builder.https_only(true);
        #[cfg(test)]
        let builder = builder.no_proxy();

        Ok(Self {
            http: builder.build().map_err(|_| ApiError::Client)?,
            origin: origin.to_owned(),
        })
    }

    pub(crate) async fn validate_key(base_url: &str, key: &str) -> Result<bool, ApiError> {
        let client = Self::new(base_url, key, KEY_CHECK_TIMEOUT)?;
        let request = client.http.get(format!("{}/v1/models", client.origin));
        match Self::send(request, KEY_CHECK_TIMEOUT).await {
            Ok(_) => Ok(true),
            Err(ApiError::AuthFailed) => Ok(false),
            Err(error) => Err(error),
        }
    }

    pub(crate) async fn transcribe<T: DeserializeOwned>(
        &self,
        form: reqwest::multipart::Form,
        timeout: Duration,
    ) -> Result<(T, u16), ApiError> {
        let request = self
            .http
            .post(format!("{}/v1/audio/transcriptions", self.origin))
            .multipart(form);
        Self::decode(Self::send(request, timeout).await?).await
    }

    pub(crate) async fn enhance<T: DeserializeOwned>(
        &self,
        body: &impl Serialize,
        timeout: Duration,
    ) -> Result<(T, u16), ApiError> {
        let request = self
            .http
            .post(format!("{}/v1/responses", self.origin))
            .json(body);
        Self::decode(Self::send(request, timeout).await?).await
    }

    async fn send(request: RequestBuilder, timeout: Duration) -> Result<Response, ApiError> {
        let response = request
            .timeout(timeout)
            .send()
            .await
            .map_err(ApiError::transport)?;
        let status = response.status();
        match status {
            StatusCode::UNAUTHORIZED => Err(ApiError::AuthFailed),
            StatusCode::TOO_MANY_REQUESTS => {
                let retry_after_sec = response
                    .headers()
                    .get(RETRY_AFTER)
                    .and_then(|value| value.to_str().ok())
                    .and_then(|value| value.parse::<u64>().ok())
                    .unwrap_or(5)
                    .clamp(1, 60);
                Err(ApiError::RateLimited { retry_after_sec })
            }
            status if status.is_success() => Ok(response),
            // Включая 3xx. Не читаем ни тело ошибки, ни адрес перенаправления.
            _ => Err(ApiError::Http {
                status: status.as_u16(),
            }),
        }
    }

    async fn decode<T: DeserializeOwned>(response: Response) -> Result<(T, u16), ApiError> {
        let status = response.status().as_u16();
        let bytes = response.bytes().await.map_err(|error| {
            if error.is_timeout() {
                ApiError::ResponseTimeout { status }
            } else {
                ApiError::ResponseRead { status }
            }
        })?;
        let body =
            serde_json::from_slice(&bytes).map_err(|_| ApiError::InvalidResponse { status })?;
        Ok((body, status))
    }
}

#[cfg(test)]
mod tests;
