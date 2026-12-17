use std::sync::atomic::Ordering;

use tauri::{AppHandle, Manager, Runtime};

use crate::pipeline::PipelineState;
use crate::state::AppState;

const TITLE: &str = "VoiceDictator";
const ERROR_TITLE: &str = "VoiceDictator - Error";

#[cfg(target_os = "macos")]
const MANUAL_PASTE: &str = "Text is on the clipboard. Press Cmd+V to paste.";
#[cfg(not(target_os = "macos"))]
const MANUAL_PASTE: &str = "Text is on the clipboard. Press Ctrl+V to paste.";

/// Итог диктовки без текста записи или данных системного буфера.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeliveryOutcome {
    PasteSent,
    ClipboardOnly,
    ResultShown,
    ResultFailed,
    Cancelled,
    RestoreFailed,
    RestoreAndResultFailed,
}

/// Сообщает только о начале записи. Переход в Idle не определяет исход диктовки.
pub fn notify_state_change<R: Runtime>(app: &AppHandle<R>, old: AppState, new: AppState) {
    if let Some(body) = state_message(old, new, notifications_enabled(app)) {
        send_notification(app, TITLE, body);
    }
}

/// Сообщает об ошибке независимо от настройки обычных уведомлений.
pub fn notify_error<R: Runtime>(app: &AppHandle<R>, message: &str) {
    send_notification(app, ERROR_TITLE, message);
}

pub(crate) fn notify_address_restored<R: Runtime>(app: &AppHandle<R>) {
    send_notification(
        app,
        TITLE,
        "The configured API address was not allowed. Restored https://api.openai.com.",
    );
}

pub(crate) fn notify_settings_warning<R: Runtime>(app: &AppHandle<R>, message: &str) {
    send_notification(app, TITLE, message);
}

/// Выбирает одно уведомление по фактическому исходу доставки.
pub(crate) fn notify_delivery<R: Runtime>(app: &AppHandle<R>, outcome: DeliveryOutcome) {
    if let Some((title, body)) = delivery_message(outcome, notifications_enabled(app)) {
        send_notification(app, title, body);
    }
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
        DeliveryOutcome::PasteSent => show.then_some((TITLE, "Paste command sent")),
        DeliveryOutcome::ClipboardOnly => Some((TITLE, MANUAL_PASTE)),
        DeliveryOutcome::ResultShown => {
            show.then_some((TITLE, "Copy your text from the Result window."))
        }
        DeliveryOutcome::ResultFailed => Some((ERROR_TITLE, "Could not show the Result window.")),
        DeliveryOutcome::Cancelled => show.then_some((TITLE, "Processing cancelled")),
        DeliveryOutcome::RestoreFailed => Some((
            ERROR_TITLE,
            "Could not restore the previous clipboard contents.",
        )),
        DeliveryOutcome::RestoreAndResultFailed => Some((
            ERROR_TITLE,
            "Could not restore the clipboard or show the Result window.",
        )),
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
    fn state_changes_should_only_announce_recording_start_when_enabled() {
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
            (DeliveryOutcome::PasteSent, TITLE, "Paste command sent"),
            (
                DeliveryOutcome::ResultShown,
                TITLE,
                "Copy your text from the Result window.",
            ),
            (DeliveryOutcome::Cancelled, TITLE, "Processing cancelled"),
        ];
        for (outcome, title, body) in cases {
            assert_eq!(
                delivery_message(outcome, true),
                Some((title, body)),
                "{outcome:?}"
            );
            assert_eq!(delivery_message(outcome, false), None, "{outcome:?}");
        }
    }

    #[test]
    fn delivery_should_always_report_manual_paste_and_failures() {
        let manual_paste = if cfg!(target_os = "macos") {
            "Text is on the clipboard. Press Cmd+V to paste."
        } else {
            "Text is on the clipboard. Press Ctrl+V to paste."
        };
        let cases = [
            (DeliveryOutcome::ClipboardOnly, TITLE, manual_paste),
            (
                DeliveryOutcome::ResultFailed,
                ERROR_TITLE,
                "Could not show the Result window.",
            ),
            (
                DeliveryOutcome::RestoreFailed,
                ERROR_TITLE,
                "Could not restore the previous clipboard contents.",
            ),
            (
                DeliveryOutcome::RestoreAndResultFailed,
                ERROR_TITLE,
                "Could not restore the clipboard or show the Result window.",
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
