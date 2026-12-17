use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TEST_KEY: &str = "TEST-PRIVATE-KEY";

async fn rejection(status: u16, body: String, retry_after: Option<&str>) -> ApiError {
    let server = MockServer::start().await;
    let mut response = ResponseTemplate::new(status).set_body_string(body);
    if let Some(value) = retry_after {
        response = response.append_header("Retry-After", value);
    }
    Mock::given(method("POST"))
        .and(path("/v1/responses"))
        .respond_with(response)
        .expect(1)
        .mount(&server)
        .await;
    let client = ApiClient::new(&server.uri(), TEST_KEY, KEY_CHECK_TIMEOUT).unwrap();
    let error = client
        .enhance::<serde_json::Value>(&serde_json::json!({}), KEY_CHECK_TIMEOUT)
        .await
        .unwrap_err();
    let message = error.to_string();
    assert!(message.contains(&format!("HTTP {status}")));
    assert!(message.len() <= 85);
    assert!(!message.contains(['&', '\r', '\n']));
    assert!(!format!("{message} {error:?}").contains("TEST-"));
    error
}

fn error_body(code: Option<&str>, kind: Option<&str>) -> String {
    serde_json::json!({
        "error": {
            "code": code,
            "type": kind,
            "message": format!("{TEST_KEY} credit_balance_exhausted TEST-TRANSCRIPT"),
            "param": "TEST-PARAM"
        }
    })
    .to_string()
}

#[tokio::test]
async fn spending_and_quota_codes_should_override_type_and_retry_after() {
    for (code, expected) in [
        ("credit_balance_exhausted", ApiError::CreditBalanceExhausted),
        (
            "organization_spend_limit_exceeded",
            ApiError::OrganizationSpendLimit,
        ),
        ("project_spend_limit_exceeded", ApiError::ProjectSpendLimit),
        ("api_key_spend_limit_exceeded", ApiError::ApiKeySpendLimit),
        (
            "organization_usage_limit_exceeded",
            ApiError::OrganizationUsageLimit,
        ),
        ("billing_hard_limit_reached", ApiError::BillingHardLimit),
        ("insufficient_quota", ApiError::InsufficientQuota),
    ] {
        let body = error_body(Some(code), Some("insufficient_quota"));
        let error = rejection(429, body, Some("2")).await;
        assert_eq!(error, expected);
        assert_eq!(
            error.to_string().contains("credits exhausted"),
            code == "credit_balance_exhausted"
        );
    }
    let body = error_body(None, Some("insufficient_quota"));
    assert_eq!(
        rejection(429, body, Some("2")).await,
        ApiError::InsufficientQuota
    );
}

#[tokio::test]
async fn temporary_limits_should_use_a_bounded_delay() {
    for (code, kind, header, retry_after_sec) in [
        (Some("rate_limit_exceeded"), Some("requests"), None, 5),
        (Some("slow_down"), None, Some("99"), 60),
        (None, Some("rate_limit_error"), Some("0"), 1),
        (Some("TEST-UNKNOWN"), Some("rate_limit_error"), None, 5),
        (None, None, Some("3"), 3),
    ] {
        assert_eq!(
            rejection(429, error_body(code, kind), header).await,
            ApiError::RateLimited { retry_after_sec }
        );
    }
}

#[tokio::test]
async fn ambiguous_or_malformed_limits_should_not_claim_an_empty_balance_or_retry() {
    let valid = error_body(Some("credit_balance_exhausted"), None);
    for body in [
        error_body(Some("TEST-UNKNOWN"), Some("TEST-TYPE")),
        error_body(None, None),
        format!("{{\"code\":\"credit_balance_exhausted\",\"message\":\"{TEST_KEY}\"}}"),
        format!("<html>{TEST_KEY}</html>"),
        format!("{valid}{}", " ".repeat(MAX_ERROR_BYTES)),
        format!("{valid}{{"),
    ] {
        let error = rejection(429, body, Some("TEST-BAD-HEADER")).await;
        assert_eq!(error, ApiError::Http { status: 429 });
        assert!(error.to_string().contains("Check credits and limits"));
    }
}

#[tokio::test]
async fn model_errors_should_match_the_observed_status_and_known_code() {
    for (status, code, expected) in [
        (404, "model_not_found", ApiError::ModelUnavailable),
        (400, "unsupported_parameter", ApiError::UnsupportedParameter),
        (400, "unsupported_value", ApiError::UnsupportedParameter),
        (400, "model_not_found", ApiError::Http { status: 400 }),
        (401, "credit_balance_exhausted", ApiError::AuthFailed),
        (403, "model_not_found", ApiError::Http { status: 403 }),
        (404, "TEST-UNKNOWN", ApiError::Http { status: 404 }),
        (500, "insufficient_quota", ApiError::Http { status: 500 }),
    ] {
        let body = error_body(Some(code), Some("TEST-TYPE"));
        assert_eq!(rejection(status, body, Some("2")).await, expected);
    }
}

#[test]
fn destination_should_be_canonical_or_rejected_before_authorization() {
    for trusted in [
        BASE_URL,
        "https://api.openai.com/",
        "https://API.OPENAI.COM:443/",
    ] {
        assert!(is_trusted_base(trusted));
        assert_eq!(destination(trusted), Ok(BASE_URL));
    }
    for other in [
        "",
        "https://example.invalid",
        "http://api.openai.com",
        "https://api.openai.com:444",
        "https://api.openai.com.example.invalid",
        "https://api.openai.com@other.invalid",
        "https://user@api.openai.com",
        "https://api.openai.com/v1",
        "https://api.openai.com/../",
        "https://api.openai.com//",
        "https://api.openai.com?x=1",
        "https://api.openai.com/#x",
        "https://api.openai.com\n",
        "https://api.openai.com\\@other.invalid",
        "http://localhost.example.invalid",
        "http://127.0.0.1:99@other.invalid",
    ] {
        assert!(!is_trusted_base(other));
        assert!(matches!(
            ApiClient::new(other, "", KEY_CHECK_TIMEOUT),
            Err(ApiError::UntrustedEndpoint)
        ));
    }
    // Исключение для тестовых запросов не должно попасть в настройки приложения.
    assert!(!is_trusted_base("http://127.0.0.1:8080"));
}

#[test]
fn invalid_authorization_should_fail_without_disclosing_the_key() {
    for bad in [
        "",
        "TEST-PRIVATE-KEY\r\nX: bad",
        "TEST-PRIVATE-KEY trailing",
    ] {
        let Err(error) = ApiClient::new(BASE_URL, bad, KEY_CHECK_TIMEOUT) else {
            panic!("accepted invalid header");
        };
        assert_eq!(error, ApiError::InvalidKey);
        assert!(!format!("{error} {error:?}").contains(TEST_KEY));
    }
}

#[tokio::test]
async fn key_check_should_distinguish_rejection_from_service_failures_without_echoes() {
    for status in [200, 204, 400, 401, 403, 429, 500, 503] {
        let server = MockServer::start().await;
        Mock::given(method("GET"))
            .and(path("/v1/models"))
            .and(header("Authorization", "Bearer TEST-PRIVATE-KEY"))
            .respond_with(
                ResponseTemplate::new(status)
                    .set_body_string(format!("TEST-ECHO-{status} {TEST_KEY}")),
            )
            .expect(1)
            .mount(&server)
            .await;
        let result = crate::check_key(&format!("{}/", server.uri()), TEST_KEY).await;
        match status {
            200 | 204 => assert_eq!(result, Ok(true)),
            401 => assert_eq!(result, Ok(false)),
            _ => {
                let error = result.unwrap_err();
                assert!(error.contains("API key check"));
                assert!(error.contains(&format!("HTTP {status}")));
                assert!(!error.contains(TEST_KEY));
                assert!(!error.contains("TEST-ECHO"));
            }
        }
        let requests = server.received_requests().await.unwrap();
        assert_eq!(requests.len(), 1);
        assert!(requests[0].body.is_empty());
        assert_eq!(requests[0].url.query(), None);
    }
}

#[tokio::test]
async fn key_check_should_never_follow_a_redirect_even_on_the_same_origin() {
    let second = MockServer::start().await;
    for status in [301, 302, 303, 307, 308] {
        let first = MockServer::start().await;
        let location = if status == 302 {
            "/TEST-LOCATION".to_string()
        } else {
            format!("{}/TEST-LOCATION", second.uri())
        };
        Mock::given(path("/v1/models"))
            .respond_with(
                ResponseTemplate::new(status).append_header("Location", location.as_str()),
            )
            .expect(1)
            .mount(&first)
            .await;
        let error = crate::check_key(&first.uri(), TEST_KEY).await.unwrap_err();
        assert!(error.contains(&format!("HTTP {status}")));
        assert!(error.contains("redirect blocked"));
        assert!(!error.contains("TEST-LOCATION"));
        assert_eq!(first.received_requests().await.unwrap().len(), 1);
    }
    assert!(second.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn disconnection_before_and_after_headers_should_preserve_only_observed_status() {
    for with_headers in [false, true] {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let header_end = loop {
                assert_ne!(socket.read_buf(&mut request).await.unwrap(), 0);
                if let Some(start) = request.windows(4).position(|s| s == b"\r\n\r\n") {
                    break start + 4;
                }
            };
            let headers = std::str::from_utf8(&request[..header_end]).unwrap();
            assert!(headers.starts_with("POST /v1/audio/transcriptions "));
            let length = headers
                .lines()
                .find_map(|line| {
                    let (name, value) = line.split_once(':')?;
                    name.eq_ignore_ascii_case("content-length")
                        .then(|| value.trim().parse::<usize>().unwrap())
                })
                .expect("multipart length");
            while request.len() < header_end + length {
                assert_ne!(socket.read_buf(&mut request).await.unwrap(), 0);
            }
            assert!(String::from_utf8_lossy(&request[header_end..]).contains("TEST-AUDIO"));
            if with_headers {
                socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 128\r\nConnection: close\r\n\r\nTEST-PARTIAL").await.unwrap();
            }
            socket.shutdown().await.unwrap();
        });
        let http = ApiClient::new(&base, TEST_KEY, Duration::from_secs(2)).unwrap();
        let form = reqwest::multipart::Form::new().text("file", "TEST-AUDIO");
        let error = http
            .transcribe::<serde_json::Value>(form, Duration::from_secs(2))
            .await
            .unwrap_err();
        if with_headers {
            assert_eq!(error, ApiError::ResponseRead { status: 200 });
        } else {
            assert_eq!(error, ApiError::Network);
            assert!(!error.to_string().contains("HTTP"));
        }
        assert!(!format!("{error:?} {error}").contains("TEST-"));
        server.await.unwrap();
    }
}
