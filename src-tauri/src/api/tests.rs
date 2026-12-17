use super::*;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const TEST_KEY: &str = "TEST-PRIVATE-KEY";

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
