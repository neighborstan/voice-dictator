mod wording;
#[cfg(windows)]
pub(crate) use wording::localized_stage;

use std::sync::atomic::Ordering;

use tauri::{AppHandle, Manager, Runtime};

use crate::api::ApiError;
use crate::config::settings::Settings;
use crate::indicator::{self, Stage};
use crate::pipeline::PipelineState;
use crate::state::AppState;
use crate::stt::SttError;

const TITLE: &str = "Voice Dictator";
const ERROR_TITLE: &str = "Voice Dictator - Error";

/// В интерфейс передаём только категорию и безопасную причину, без текста
/// текущей диктовки и произвольных полей ответа API.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
pub(crate) struct DictationIssue {
    pub title: &'static str,
    pub detail: String,
    action: Option<ApiAction>,
    #[serde(skip)]
    cause: Option<ApiError>,
    #[serde(skip)]
    hint: &'static str,
    #[serde(skip)]
    pub(crate) rejected_key: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
enum ApiAction {
    Billing,
    Limits,
    Keys,
    Project,
}

impl DictationIssue {
    pub(crate) fn local(title: &'static str, detail: &'static str) -> Self {
        Self {
            title,
            detail: detail.into(),
            action: None,
            cause: None,
            hint: "See the tray for details",
            rejected_key: false,
        }
    }

    fn api(title: &'static str, error: ApiError) -> Self {
        let action = match error {
            ApiError::CreditBalanceExhausted
            | ApiError::InsufficientQuota
            | ApiError::Http { status: 429 } => Some(ApiAction::Billing),
            ApiError::OrganizationSpendLimit
            | ApiError::OrganizationUsageLimit
            | ApiError::BillingHardLimit => Some(ApiAction::Limits),
            ApiError::ApiKeySpendLimit => Some(ApiAction::Keys),
            ApiError::ProjectSpendLimit => Some(ApiAction::Project),
            _ => None,
        };
        Self {
            title,
            detail: error.to_string(),
            action,
            cause: Some(error),
            hint: match error {
                ApiError::AuthFailed | ApiError::InvalidKey => "API key rejected",
                ApiError::CreditBalanceExhausted => "API credits exhausted",
                ApiError::InsufficientQuota => "API quota exceeded",
                ApiError::ApiKeySpendLimit => "API key spending limit",
                ApiError::OrganizationSpendLimit => "Organization spending limit",
                ApiError::OrganizationUsageLimit => "Organization usage limit",
                ApiError::ProjectSpendLimit => "Project spending limit",
                ApiError::BillingHardLimit => "API spending limit",
                ApiError::RateLimited { .. } => "API rate limit",
                ApiError::Http { status: 429 } => "API limit reached",
                ApiError::Network => "Network error",
                ApiError::Timeout | ApiError::ResponseTimeout { .. } => "Request timed out",
                ApiError::ModelUnavailable => "Model unavailable",
                ApiError::UnsupportedParameter => "Unsupported model settings",
                _ => "API error — see the tray",
            },
            rejected_key: matches!(error, ApiError::AuthFailed | ApiError::InvalidKey),
        }
    }

    pub(crate) fn hotkey_unavailable() -> Self {
        Self {
            hint: "Choose a shortcut in Settings",
            ..Self::local(
                "Hotkey unavailable",
                "Open Settings and save a different hotkey, or use the tray menu.",
            )
        }
    }

    pub(crate) fn rejected_key() -> Self {
        Self {
            rejected_key: true,
            hint: "Check your key in Settings",
            ..Self::local(
                "API key rejected",
                "Replace the saved key in Settings or check it again.",
            )
        }
    }

    pub(crate) fn no_speech() -> Self {
        Self {
            hint: "Check your microphone",
            ..Self::local("No speech detected", "Check your microphone and try again.")
        }
    }

    pub(crate) fn transcription(error: SttError) -> Self {
        const TITLE: &str = "Transcription failed";
        match error {
            SttError::Api(e) => Self::api(TITLE, e),
            SttError::WorkerFailed => {
                Self::local(TITLE, "Processing stopped. Try recording again.")
            }
            SttError::EncodingFailed(_) => {
                Self::local(TITLE, "Could not encode audio. Try recording again.")
            }
        }
    }

    fn indicator_stage(&self) -> Stage {
        match self.cause {
            Some(ApiError::Network) => Stage::Error {
                title: "No connection",
                hint: "Check your network",
            },
            Some(ApiError::AuthFailed | ApiError::InvalidKey) => Stage::Error {
                title: "API key rejected",
                hint: "Replace your OpenAI key",
            },
            _ => Stage::Error {
                title: self.title,
                hint: self.hint,
            },
        }
    }

    pub(crate) fn message(&self) -> String {
        format!("{}: {}", self.title, self.detail)
    }
}

#[cfg(target_os = "macos")]
const MANUAL_PASTE: &str = "Paste with Cmd+V";
#[cfg(not(target_os = "macos"))]
const MANUAL_PASTE: &str = "Paste with Ctrl+V";

/// Итог диктовки без текста записи или данных системного буфера.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeliveryOutcome {
    PasteSent,
    ClipboardOnly,
    ReviewShown,
    ResultShown,
    ResultFailed,
    Cancelled,
    RestoreFailed,
    RestoreAndResultFailed,
}

// Idle сам по себе ничего не говорит об исходе диктовки.
fn progress_stage(old: AppState, new: AppState, enhance: bool) -> Option<Stage> {
    match (old, new) {
        (AppState::Idle, AppState::Recording) => Some(Stage::Recording),
        (AppState::Recording, AppState::Transcribing) => Some(Stage::Transcribing),
        (AppState::Transcribing, AppState::Enhancing) if enhance => Some(Stage::Enhancing),

        _ => None,
    }
}

pub fn notify_state_change<R: Runtime>(app: &AppHandle<R>, old: AppState, new: AppState) {
    let enabled = notifications_enabled(app);
    if enabled {
        let enhance = app
            .state::<PipelineState>()
            .enhance_enabled
            .load(Ordering::Relaxed);
        if progress_stage(old, new, enhance).is_some_and(|stage| indicator::show(app, stage)) {
            return;
        }
    }
    if let Some(body) = state_message(old, new, enabled) {
        send_notification(
            app,
            TITLE,
            if russian(app) {
                "Запись началась"
            } else {
                body
            },
        );
    }
}

pub(crate) fn notify_issue<R: Runtime>(app: &AppHandle<R>, issue: &DictationIssue) {
    if !indicator::show(app, issue.indicator_stage()) {
        let ru = russian(app);
        send_notification(app, error_title(ru), &issue.localized(ru).message());
    }
}

/// Сообщает об ошибке независимо от настройки обычных уведомлений.
pub fn notify_error<R: Runtime>(app: &AppHandle<R>, message: &str) {
    let ru = russian(app);
    let text = if ru {
        match message {
            "Could not open settings" => "Не удалось открыть настройки",
            _ => "Добавьте ключ в разделе OpenAI",
        }
    } else {
        message
    };
    send_notification(app, error_title(ru), text);
}

pub(crate) fn notify_address_restored<R: Runtime>(app: &AppHandle<R>) {
    send_notification(
        app,
        TITLE,
        if russian(app) {
            "Восстановлен адрес https://api.openai.com"
        } else {
            "API address restored to https://api.openai.com"
        },
    );
}

pub(crate) fn notify_settings_warning<R: Runtime>(app: &AppHandle<R>, message: &str) {
    let message = wording::settings_warning(message, russian(app));
    send_notification(app, TITLE, &message);
}

/// Отказ доставки важнее предупреждения о правке. Отмена не публикует
/// предупреждение о тексте, который пользователь решил не отправлять.
pub(crate) fn delivery_issue(
    outcome: DeliveryOutcome,
    warning: Option<ApiError>,
) -> Option<DictationIssue> {
    match outcome {
        DeliveryOutcome::Cancelled => None,
        DeliveryOutcome::ResultFailed
        | DeliveryOutcome::RestoreFailed
        | DeliveryOutcome::RestoreAndResultFailed => delivery_message(outcome, true)
            .map(|(_, body)| DictationIssue::local("Text delivery error", body)),
        _ => warning.map(|error| DictationIssue::api("Text enhancement failed", error)),
    }
}

/// Отправляет ровно одно итоговое сообщение, в том числе при отказе правки.
pub(crate) fn notify_delivery<R: Runtime>(
    app: &AppHandle<R>,
    outcome: DeliveryOutcome,
    issue: Option<&DictationIssue>,
) {
    let ru = russian(app);
    if let Some((title, body)) =
        delivery_fallback(outcome, notifications_enabled(app), issue, ru, |stage| {
            indicator::show(app, stage)
        })
    {
        send_notification(app, title, &body);
    }
}

fn delivery_fallback(
    outcome: DeliveryOutcome,
    enabled: bool,
    issue: Option<&DictationIssue>,
    ru: bool,
    show: impl FnOnce(Stage) -> bool,
) -> Option<(&'static str, String)> {
    let message = result_message(outcome, enabled, issue, ru)?;
    let unedited = |stage, hint| match issue {
        Some(warning) => Stage::Error {
            title: warning.hint,
            hint,
        },
        None => stage,
    };
    let stage = match outcome {
        DeliveryOutcome::PasteSent | DeliveryOutcome::ReviewShown => {
            unedited(Stage::Done, "Original text ready")
        }
        DeliveryOutcome::ClipboardOnly => unedited(Stage::Clipboard, "Original · Press Ctrl+V"),
        DeliveryOutcome::ResultShown => unedited(Stage::Result, "Original · Copy from result"),
        DeliveryOutcome::Cancelled => Stage::Cancelled,
        DeliveryOutcome::ResultFailed => Stage::Error {
            title: "Could not open Result",
            hint: "See the tray for details",
        },
        DeliveryOutcome::RestoreFailed => Stage::Error {
            title: "Clipboard restore failed",
            hint: "Check your clipboard",
        },
        DeliveryOutcome::RestoreAndResultFailed => Stage::Error {
            title: "Clipboard restore failed",
            hint: "Could not open Result",
        },
    };
    (!show(stage)).then_some(message)
}

fn russian<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.state::<Settings>().current().ui_language == "ru"
}

fn error_title(ru: bool) -> &'static str {
    if ru {
        "Voice Dictator · Ошибка"
    } else {
        ERROR_TITLE
    }
}

fn result_message(
    outcome: DeliveryOutcome,
    show: bool,
    issue: Option<&DictationIssue>,
    ru: bool,
) -> Option<(&'static str, String)> {
    let (title, body) = delivery_message(outcome, show || issue.is_some())?;
    let title = if title == ERROR_TITLE {
        error_title(ru)
    } else {
        title
    };
    let body = if ru { wording::delivery(outcome) } else { body };
    if let Some(warning) = issue.filter(|_| {
        matches!(
            outcome,
            DeliveryOutcome::PasteSent
                | DeliveryOutcome::ReviewShown
                | DeliveryOutcome::ResultShown
                | DeliveryOutcome::ClipboardOnly
        )
    }) {
        return Some((
            if ru {
                "Voice Dictator · Оригинал"
            } else {
                "Voice Dictator · Original"
            },
            format!("{} · {body}", warning.localized(ru).message()),
        ));
    }
    Some((title, body.to_owned()))
}

// Настройка зафиксирована при старте текущей диктовки.
fn notifications_enabled<R: Runtime>(app: &AppHandle<R>) -> bool {
    app.state::<PipelineState>()
        .show_notifications
        .load(Ordering::Relaxed)
}

fn state_message(old: AppState, new: AppState, show: bool) -> Option<&'static str> {
    (show && old == AppState::Idle && new == AppState::Recording).then_some("Recording started")
}

fn delivery_message(outcome: DeliveryOutcome, show: bool) -> Option<(&'static str, &'static str)> {
    match outcome {
        DeliveryOutcome::PasteSent | DeliveryOutcome::ReviewShown => {
            show.then_some((TITLE, "Done"))
        }
        DeliveryOutcome::ClipboardOnly => Some((TITLE, MANUAL_PASTE)),
        DeliveryOutcome::ResultShown => Some((TITLE, "Copy from the result window")),
        DeliveryOutcome::ResultFailed => Some((ERROR_TITLE, "Could not show the result")),
        DeliveryOutcome::Cancelled => show.then_some((TITLE, "Cancelled")),
        DeliveryOutcome::RestoreFailed => Some((ERROR_TITLE, "Check your clipboard")),
        DeliveryOutcome::RestoreAndResultFailed => {
            Some((ERROR_TITLE, "Could not restore clipboard or show result"))
        }
    }
}

fn send_notification<R: Runtime>(app: &AppHandle<R>, title: &str, body: &str) {
    use tauri_plugin_notification::NotificationExt;

    if let Err(error) = app.notification().builder().title(title).body(body).show() {
        tracing::warn!(%error, "failed to send notification");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transcription_issue_should_point_settings_to_the_relevant_limit() {
        let cases = [
            (
                ApiError::CreditBalanceExhausted,
                "credits exhausted",
                "billing",
            ),
            (ApiError::InsufficientQuota, "quota exceeded", "billing"),
            (
                ApiError::Http { status: 429 },
                "Check credits and limits",
                "billing",
            ),
            (ApiError::ApiKeySpendLimit, "Check key limits", "keys"),
            (
                ApiError::ProjectSpendLimit,
                "Check project limits",
                "project",
            ),
            (
                ApiError::OrganizationSpendLimit,
                "Check organization limits",
                "limits",
            ),
            (
                ApiError::OrganizationUsageLimit,
                "Check organization limits",
                "limits",
            ),
            (ApiError::BillingHardLimit, "Check billing limits", "limits"),
        ];
        for (error, hint, action) in cases {
            let issue = DictationIssue::transcription(error.into());
            assert!(issue.message().contains(hint), "{error:?}");
            assert_eq!(
                serde_json::to_value(&issue).unwrap(),
                serde_json::json!({
                    "title": "Transcription failed",
                    "detail": error.to_string(),
                    "action": action,
                }),
            );
        }
    }

    #[test]
    fn unrelated_errors_should_not_suggest_payment_or_expose_private_details() {
        let cases = [
            (ApiError::AuthFailed.into(), "HTTP 401"),
            (
                ApiError::RateLimited { retry_after_sec: 5 }.into(),
                "retry after 5s",
            ),
            (
                SttError::EncodingFailed("TEST-PRIVATE-KEY".into()),
                "encode audio",
            ),
        ];
        for (error, hint) in cases {
            let issue = DictationIssue::transcription(error);
            let payload = serde_json::to_value(&issue).unwrap();
            assert_eq!(payload.get("action"), Some(&serde_json::Value::Null));
            assert!(issue.message().contains(hint));
            let message = payload.to_string().to_lowercase();
            for forbidden in ["billing", "credits", "payment", "test-private-key"] {
                assert!(!message.contains(forbidden));
            }
        }
    }

    #[test]
    fn enhancement_warning_should_include_the_actual_delivery_in_one_message() {
        for (outcome, instruction) in [
            (DeliveryOutcome::ClipboardOnly, MANUAL_PASTE),
            (DeliveryOutcome::PasteSent, "Done"),
            (DeliveryOutcome::ResultShown, "Copy from the result window"),
        ] {
            let issue = delivery_issue(outcome, Some(ApiError::CreditBalanceExhausted)).unwrap();
            assert_eq!(issue.title, "Text enhancement failed");
            assert_eq!(serde_json::to_value(&issue).unwrap()["action"], "billing");
            for show in [false, true] {
                let (title, body) = result_message(outcome, show, Some(&issue), false).unwrap();
                assert_eq!(title, "Voice Dictator · Original");
                assert_eq!(
                    body,
                    format!("{} · {instruction}", issue.localized(false).message())
                );
            }
        }
    }

    #[test]
    fn cancellation_and_delivery_errors_should_supersede_enhancement_warnings() {
        let warning = Some(ApiError::CreditBalanceExhausted);
        let cancelled = DeliveryOutcome::Cancelled;
        let issue = delivery_issue(cancelled, warning);
        assert_eq!(issue, None);
        assert_eq!(
            result_message(cancelled, false, issue.as_ref(), false),
            None
        );
        assert_eq!(
            result_message(cancelled, true, issue.as_ref(), false),
            Some((TITLE, "Cancelled".to_owned()))
        );

        for outcome in [
            DeliveryOutcome::ResultFailed,
            DeliveryOutcome::RestoreFailed,
            DeliveryOutcome::RestoreAndResultFailed,
        ] {
            let issue = delivery_issue(outcome, warning).unwrap();
            assert_eq!(issue.title, "Text delivery error");
            assert_eq!(issue.action, None);
            let (_, expected) = delivery_message(outcome, true).unwrap();
            assert_eq!(issue.detail, expected);
            for show in [false, true] {
                assert_eq!(
                    result_message(outcome, show, Some(&issue), false),
                    Some((ERROR_TITLE, expected.to_owned()))
                );
            }
        }
    }

    #[test]
    fn indicator_replaces_native_delivery_messages_even_with_a_warning() {
        let sent = DeliveryOutcome::PasteSent;
        assert!(delivery_fallback(sent, false, None, false, |_| panic!("disabled")).is_none());
        for outcome in [
            sent,
            DeliveryOutcome::ResultShown,
            DeliveryOutcome::ClipboardOnly,
            DeliveryOutcome::RestoreFailed,
        ] {
            for warning in [None, Some(ApiError::Network)] {
                let issue = delivery_issue(outcome, warning);
                let mut shown = None;
                let fallback = delivery_fallback(outcome, true, issue.as_ref(), false, |stage| {
                    shown = Some(stage);
                    true
                });
                assert!(fallback.is_none());
                assert!(shown.is_some());
                if outcome == sent && warning.is_some() {
                    assert_eq!(
                        shown,
                        Some(Stage::Error {
                            title: "Network error",
                            hint: "Original text ready"
                        })
                    );
                }
                assert_eq!(
                    delivery_fallback(outcome, true, issue.as_ref(), false, |_| false),
                    result_message(outcome, true, issue.as_ref(), false)
                );
            }
        }
    }

    #[test]
    fn indicator_shows_active_stages_without_claiming_an_outcome() {
        use AppState::*;
        assert_eq!(
            progress_stage(Idle, Recording, false),
            Some(Stage::Recording)
        );
        assert_eq!(
            progress_stage(Recording, Transcribing, true),
            Some(Stage::Transcribing)
        );
        assert_eq!(progress_stage(Transcribing, Enhancing, false), None);
        assert_eq!(
            progress_stage(Transcribing, Enhancing, true),
            Some(Stage::Enhancing)
        );
        assert_eq!(progress_stage(Enhancing, Pasting, false), None);
        for old in [Transcribing, Enhancing, Pasting, Error] {
            assert_eq!(progress_stage(old, Idle, true), None);
        }
    }

    #[test]
    fn fallback_notification_only_announces_recording_start_when_enabled() {
        let states = [
            AppState::Idle,
            AppState::Recording,
            AppState::Transcribing,
            AppState::Enhancing,
            AppState::Pasting,
            AppState::Error,
        ];
        for old in states {
            for new in states {
                let expected = match (old, new) {
                    (AppState::Idle, AppState::Recording) => Some("Recording started"),
                    _ => None,
                };
                assert_eq!(
                    state_message(old, new, true),
                    expected,
                    "{old:?} -> {new:?}"
                );
                assert_eq!(state_message(old, new, false), None, "{old:?} -> {new:?}");
            }
        }
    }

    #[test]
    fn delivery_should_report_the_actual_outcome_when_enabled() {
        let cases = [
            (DeliveryOutcome::PasteSent, TITLE, "Done"),
            (DeliveryOutcome::ReviewShown, TITLE, "Done"),
            (DeliveryOutcome::Cancelled, TITLE, "Cancelled"),
        ];
        for (outcome, title, body) in cases {
            let issue = delivery_issue(outcome, None);
            assert_eq!(issue, None);
            assert_eq!(
                result_message(outcome, true, issue.as_ref(), false),
                Some((title, body.to_owned())),
                "{outcome:?}"
            );
            assert_eq!(
                result_message(outcome, false, issue.as_ref(), false),
                None,
                "{outcome:?}"
            );
        }
    }

    #[test]
    fn delivery_should_always_report_manual_paste_and_failures() {
        let manual_paste = if cfg!(target_os = "macos") {
            "Paste with Cmd+V"
        } else {
            "Paste with Ctrl+V"
        };
        let cases = [
            (DeliveryOutcome::ClipboardOnly, TITLE, manual_paste),
            (
                DeliveryOutcome::ResultShown,
                TITLE,
                "Copy from the result window",
            ),
            (
                DeliveryOutcome::ResultFailed,
                ERROR_TITLE,
                "Could not show the result",
            ),
            (
                DeliveryOutcome::RestoreFailed,
                ERROR_TITLE,
                "Check your clipboard",
            ),
            (
                DeliveryOutcome::RestoreAndResultFailed,
                ERROR_TITLE,
                "Could not restore clipboard or show result",
            ),
        ];
        for (outcome, title, body) in cases {
            for show in [true, false] {
                assert_eq!(
                    delivery_message(outcome, show),
                    Some((title, body)),
                    "{outcome:?}, show={show}"
                );
            }
        }
    }
}
