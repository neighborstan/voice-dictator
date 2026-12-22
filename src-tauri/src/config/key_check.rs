//! Состояние проверки ключа без самого ключа и без ответов сервера.

use std::sync::{Mutex, MutexGuard};

use serde::Serialize;

use crate::api::{ApiClient, ApiError};

#[derive(Clone, Debug, Default, Eq, PartialEq, Serialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub(crate) enum KeyStatus {
    #[default]
    Missing,
    Checking,
    Accepted,
    Rejected,
    Unverified {
        message: String,
    },
}

#[derive(Default)]
struct State {
    revision: u64,
    status: KeyStatus,
    // Повторная проверка не заменяет ключ и не отменяет предыдущий HTTP 401.
    rejected: bool,
}

#[derive(Default)]
pub(crate) struct KeyCheck(Mutex<State>);

impl KeyCheck {
    fn lock(&self) -> MutexGuard<'_, State> {
        self.0.lock().expect("key check mutex poisoned")
    }

    pub(crate) fn begin(&self) -> u64 {
        self.start(false)
    }

    pub(crate) fn recheck(&self) -> u64 {
        self.start(true)
    }

    fn start(&self, same_key: bool) -> u64 {
        let mut state = self.lock();
        state.revision = state.revision.wrapping_add(1);
        state.rejected &= same_key;
        state.status = KeyStatus::Checking;
        state.revision
    }

    pub(crate) fn finish(&self, revision: u64, status: KeyStatus) -> bool {
        let mut state = self.lock();
        if state.revision != revision || state.status != KeyStatus::Checking {
            return false;
        }
        if !matches!(status, KeyStatus::Unverified { .. }) {
            state.rejected = status == KeyStatus::Rejected;
        }
        state.status = status;
        true
    }

    pub(crate) fn status(&self) -> KeyStatus {
        self.lock().status.clone()
    }

    pub(crate) fn access_status(&self) -> KeyStatus {
        let state = self.lock();
        if state.rejected {
            KeyStatus::Rejected
        } else {
            state.status.clone()
        }
    }

    pub(crate) fn revision(&self) -> u64 {
        self.lock().revision
    }

    /// HTTP 401 при диктовке важнее запоздалого ответа GET для того же ключа.
    pub(crate) fn reject(&self, revision: u64) -> bool {
        let mut state = self.lock();
        if state.revision != revision {
            return false;
        }
        state.revision = state.revision.wrapping_add(1);
        state.status = KeyStatus::Rejected;
        state.rejected = true;
        true
    }
}

/// Успех GET /v1/models подтверждает доступ к списку моделей.
/// Отдельные модели и доступные средства при этом не проверяются.
pub(crate) async fn verify(base_url: &str, key: &str) -> KeyStatus {
    match ApiClient::validate_key(base_url, key).await {
        Ok(true) => KeyStatus::Accepted,
        Ok(false) | Err(ApiError::InvalidKey | ApiError::AuthFailed) => KeyStatus::Rejected,
        Err(error) => KeyStatus::Unverified {
            message: error.to_string(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    #[test]
    fn retry_after_401_cannot_reenable_capture_until_acceptance_or_replacement() {
        let check = KeyCheck::default();
        let offline = KeyStatus::Unverified {
            message: "network error".into(),
        };
        assert!(check.finish(check.begin(), offline.clone()));
        assert_eq!(check.access_status(), offline);
        assert!(check.reject(check.revision()));
        let retry = check.recheck();
        assert_eq!(check.status(), KeyStatus::Checking);
        assert_eq!(check.access_status(), KeyStatus::Rejected);
        assert!(check.finish(retry, offline.clone()));
        assert_eq!(check.status(), offline);
        assert_eq!(check.access_status(), KeyStatus::Rejected);
        assert!(check.finish(check.recheck(), KeyStatus::Accepted));
        assert_eq!(check.access_status(), KeyStatus::Accepted);
        assert!(check.reject(check.revision()));
        assert!(check.finish(check.begin(), offline.clone()));
        assert_eq!(check.access_status(), offline);
    }

    #[test]
    fn new_check_should_supersede_old_results_and_old_dictation_rejections() {
        let check = KeyCheck::default();
        assert_eq!(check.status(), KeyStatus::Missing);
        let startup = check.begin();
        let saved = check.begin();
        assert_ne!(startup, saved);
        assert!(!check.finish(startup, KeyStatus::Accepted));
        assert_eq!(check.status(), KeyStatus::Checking);
        assert!(check.finish(saved, KeyStatus::Accepted));
        assert!(!check.reject(startup));
        assert!(!check.finish(startup, KeyStatus::Rejected));
        assert!(!check.finish(saved, KeyStatus::Missing));
        assert_eq!(check.revision(), saved);
        assert_eq!(check.status(), KeyStatus::Accepted);
    }

    #[test]
    fn dictation_401_should_win_before_or_after_the_check_finishes() {
        for already_finished in [false, true] {
            let check = KeyCheck::default();
            let revision = check.begin();
            if already_finished {
                assert!(check.finish(revision, KeyStatus::Accepted));
            }
            assert!(check.reject(revision));
            assert_ne!(check.revision(), revision);
            assert!(!check.finish(revision, KeyStatus::Accepted));
            assert!(!check.reject(revision));
            assert_eq!(check.status(), KeyStatus::Rejected);
            let next = check.begin();
            assert!(check.finish(next, KeyStatus::Accepted));
            assert_eq!(check.status(), KeyStatus::Accepted);
        }
    }

    #[tokio::test]
    async fn malformed_key_should_be_rejected_before_any_request() {
        let server = MockServer::start().await;
        for key in ["", "TEST-KEY\r\nX: bad", "TEST-KEY invalid"] {
            assert_eq!(verify(&server.uri(), key).await, KeyStatus::Rejected);
        }
        assert!(server.received_requests().await.unwrap().is_empty());
    }

    #[tokio::test]
    async fn verify_should_only_request_models_and_keep_service_errors_distinct_from_401() {
        for status in [200, 204, 401, 403, 429, 503] {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/v1/models"))
                .and(header("Authorization", "Bearer TEST-KEY"))
                .respond_with(ResponseTemplate::new(status).set_body_json(json!({
                    "error": {"code": "insufficient_quota", "message": "TEST-PRIVATE"}
                })))
                .expect(1)
                .mount(&server)
                .await;

            let result = verify(&server.uri(), "TEST-KEY").await;
            let payload = serde_json::to_value(&result).unwrap();
            assert!(!format!("{result:?} {payload}").contains("TEST-"));
            match status {
                200 | 204 => assert_eq!(payload, json!({"state": "accepted"})),
                401 => assert_eq!(payload, json!({"state": "rejected"})),
                _ => {
                    assert_eq!(payload["state"], "unverified");
                    let message = payload["message"].as_str().unwrap();
                    assert!(message.contains(&format!("HTTP {status}")));
                    if status == 429 {
                        assert!(message.contains("quota"));
                    }
                }
            }
            let requests = server.received_requests().await.unwrap();
            assert_eq!(requests.len(), 1);
            assert!(requests[0].body.is_empty());
            assert_eq!(requests[0].url.query(), None);
        }
    }
}
