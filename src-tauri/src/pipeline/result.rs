//! Хранилище ограничено открытыми окнами. Событие обновления не содержит текста.
//! Копируется строка из хранилища, а не произвольное значение от WebView.

use std::sync::Mutex;

use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindowBuilder, WindowEvent};

use super::Session;
use crate::api::ApiError;
use crate::config::settings::Settings;
use crate::paste::FallbackReason;

const MAIN: &str = "settings";
const MANUAL: &str = "result";
const STALE: &str = "Result unavailable";

#[derive(Clone, serde::Serialize)]
pub(crate) struct ResultPayload {
    id: u64,
    elapsed_ms: u64,
    language: String,
    original: String,
    edited: Option<String>,
    pub(super) reason: Option<FallbackReason>,
    warning: Option<&'static str>,
}

impl ResultPayload {
    pub(super) fn new(
        session: &Session,
        language: String,
        original: String,
        edited: Option<String>,
        warning: Option<ApiError>,
    ) -> Self {
        Self {
            id: session.id,
            elapsed_ms: session.elapsed_ms,
            language,
            original,
            edited,
            reason: None,
            warning: warning.map(warning_code),
        }
    }

    pub(super) fn preferred(&self) -> &str {
        self.edited.as_deref().unwrap_or(&self.original)
    }

    fn destination(&self) -> &'static str {
        if self.reason.is_some() {
            MANUAL
        } else {
            MAIN
        }
    }
}

fn warning_code(error: ApiError) -> &'static str {
    match error {
        ApiError::AuthFailed | ApiError::InvalidKey => "key",
        ApiError::CreditBalanceExhausted
        | ApiError::InsufficientQuota
        | ApiError::OrganizationSpendLimit
        | ApiError::OrganizationUsageLimit
        | ApiError::BillingHardLimit
        | ApiError::ApiKeySpendLimit
        | ApiError::ProjectSpendLimit
        | ApiError::RateLimited { .. }
        | ApiError::Http { status: 429 } => "limit",
        ApiError::Network => "network",
        ApiError::Timeout | ApiError::ResponseTimeout { .. } => "timeout",
        ApiError::ModelUnavailable | ApiError::UnsupportedParameter => "model",
        ApiError::InvalidResponse { .. } | ApiError::ResponseRead { .. } => "incomplete",
        _ => "other",
    }
}

/// Два доступных текста и максимум одно ещё не принятое окном обновление.
/// Новое обновление заменяет ожидающее, сохраняя текст, который читают.
#[derive(Default)]
struct WindowResults {
    current: Option<ResultPayload>,
    previous: Option<ResultPayload>,
    pending: Option<ResultPayload>,
}

impl WindowResults {
    fn latest(&mut self, visible_id: Option<u64>) -> Option<ResultPayload> {
        if let Some(new) = self.pending.take() {
            self.previous = self
                .current
                .take()
                .into_iter()
                .chain(self.previous.take())
                .find(|data| visible_id == Some(data.id));
            self.current = Some(new);
        }
        self.current.clone()
    }

    fn selection(&self, id: u64, version: &str, latest_id: u64) -> Option<&str> {
        let current = self.current.as_ref()?;
        if self.pending.is_some() || current.id != latest_id {
            return None;
        }
        let selected = if current.id == id {
            current
        } else {
            self.previous.as_ref().filter(|item| item.id == id)?
        };
        match version {
            "original" => Some(&selected.original),
            "edited" => selected.edited.as_deref(),
            _ => None,
        }
    }
}

#[derive(Default)]
pub(crate) struct ResultText {
    main: Mutex<WindowResults>,
    manual: Mutex<WindowResults>,
    // Под Linux процесс должен сохранить владельца буфера даже после закрытия окна.
    #[cfg(target_os = "linux")]
    clipboard: Mutex<Option<arboard::Clipboard>>,
}

impl ResultText {
    fn window(&self, label: &str) -> Option<&Mutex<WindowResults>> {
        match label {
            MAIN => Some(&self.main),
            MANUAL => Some(&self.manual),
            _ => None,
        }
    }

    fn stage(&self, payload: ResultPayload) {
        let window = self
            .window(payload.destination())
            .expect("result destination");
        window.lock().expect("result mutex poisoned").pending = Some(payload);
    }

    pub(crate) fn latest(&self, label: &str, visible_id: Option<u64>) -> Option<ResultPayload> {
        self.window(label)?
            .lock()
            .expect("result mutex poisoned")
            .latest(visible_id)
    }

    /// Меню трея запрашивает доступность просмотра без получения текста.
    pub(crate) fn has_review(&self) -> bool {
        let review = self.main.lock().expect("result mutex poisoned");
        review.current.is_some() || review.pending.is_some()
    }

    fn clear_manual(&self) {
        let mut manual = self.manual.lock().expect("result mutex poisoned");
        // Между подготовкой следующего результата и показом окна может
        // завершиться закрытие прежнего. Новая выдача ему ещё не принадлежит.
        manual.current = None;
        manual.previous = None;
    }

    pub(crate) fn copy(
        &self,
        label: &str,
        id: u64,
        version: &str,
        latest_id: u64,
    ) -> Result<(), String> {
        self.copy_with(label, id, version, latest_id, |text| {
            let mut clipboard = arboard::Clipboard::new().map_err(|_| "Clipboard unavailable")?;
            clipboard.set_text(text).map_err(|_| "Copy failed")?;
            #[cfg(target_os = "linux")]
            {
                *self.clipboard.lock().expect("clipboard mutex poisoned") = Some(clipboard);
            }
            Ok(())
        })
    }

    fn copy_with(
        &self,
        label: &str,
        id: u64,
        version: &str,
        latest_id: u64,
        write: impl FnOnce(&str) -> Result<(), String>,
    ) -> Result<(), String> {
        // Проверка версии и запись атомарны относительно нового результата этого окна.
        let window = self
            .window(label)
            .ok_or(STALE)?
            .try_lock()
            .map_err(|_| STALE)?;
        let text = window.selection(id, version, latest_id).ok_or(STALE)?;
        write(text)
    }
}

/// Выполняется на рабочем потоке. На холодном запуске окно забирает
/// результат при первой подписке, на повторном — по событию.
pub(super) fn show<R: Runtime>(app: &AppHandle<R>, payload: ResultPayload) -> bool {
    let label = payload.destination();
    app.state::<ResultText>().stage(payload);
    let shown = match label {
        MAIN => crate::show_main(app, "home"),
        _ => show_manual(app).map_err(|error| error.to_string()),
    };
    if let Err(error) = shown {
        tracing::error!(%error, label, "result window unavailable");
        return false;
    }
    if app.emit_to(label, "result-updated", ()).is_err() {
        tracing::warn!(label, "could not notify the result window");
        return false;
    }
    true
}

fn show_manual<R: Runtime>(app: &AppHandle<R>) -> tauri::Result<()> {
    if let Some(window) = app.get_webview_window(MANUAL) {
        window.unminimize()?;
        window.show()?;
        if let Err(e) = window.set_focus() {
            tracing::warn!(error = %e, "result window focus declined");
        }
    } else {
        let config = app.state::<Settings>().current();
        let title = if config.ui_language == "ru" {
            "Voice Dictator — Результат"
        } else {
            "Voice Dictator — Result"
        };
        let size = crate::workspace::sizing::RESULT.for_app(app);
        let window = WebviewWindowBuilder::new(app, MANUAL, WebviewUrl::App("/result".into()))
            .title(title)
            .background_color(crate::workspace::background(&config.theme))
            .inner_size(size.initial.width, size.initial.height)
            .min_inner_size(size.minimum.width, size.minimum.height)
            .always_on_top(true)
            .decorations(false)
            .center()
            .resizable(true)
            .build()?;
        let handle = app.clone();
        window.on_window_event(move |event| {
            if matches!(event, WindowEvent::Destroyed) {
                handle.state::<ResultText>().clear_manual();
            }
        });
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example(id: u64, reason: Option<FallbackReason>) -> ResultPayload {
        let session = Session {
            id,
            elapsed_ms: 12_345,
            ..Default::default()
        };
        let mut data = ResultPayload::new(
            &session,
            "ru".into(),
            format!("текст {id}"),
            Some(format!("Текст {id}.")),
            None,
        );
        data.reason = reason;
        data
    }

    fn assert_refused(results: &ResultText, label: &str, id: u64, version: &str, latest_id: u64) {
        assert!(results
            .copy_with(label, id, version, latest_id, |_| panic!(
                "unexpected write"
            ))
            .is_err());
    }

    #[test]
    fn text_reasons_and_duration_are_scoped_to_the_intended_window() {
        let results = ResultText::default();
        results.stage(example(2, Some(FallbackReason::FocusChanged)));
        assert!(!results.has_review());
        results.stage(example(1, None));
        assert!(results.has_review());
        for label in ["tray", "indicator", "other"] {
            assert!(results.latest(label, None).is_none());
            assert_refused(&results, label, 1, "original", 1);
        }
        let main = results.latest(MAIN, None).unwrap();
        assert!(results.has_review());
        assert_eq!(main.original, "текст 1");
        assert!(main.reason.is_none());
        let manual = results.latest(MANUAL, None).unwrap();
        assert_eq!(manual.original, "текст 2");
        assert_eq!(manual.reason, Some(FallbackReason::FocusChanged));
        assert_eq!(manual.elapsed_ms, 12_345);
        assert_eq!(manual.language, "ru");
        assert_refused(&results, MANUAL, 1, "edited", 2);
        assert_refused(&results, MAIN, 2, "original", 1);

        results.stage(example(3, Some(FallbackReason::ClipboardBusy)));
        let manual = results.latest(MANUAL, Some(2)).unwrap();
        assert_eq!(manual.original, "текст 3");
        assert_eq!(manual.reason, Some(FallbackReason::ClipboardBusy));
        results.clear_manual();
        assert!(results.latest(MANUAL, None).is_none());
        assert_refused(&results, MANUAL, 2, "edited", 3);
        assert_eq!(results.latest(MAIN, None).unwrap().original, "текст 1");
    }

    #[test]
    fn closing_a_previous_manual_window_does_not_consume_a_new_delivery() {
        let results = ResultText::default();
        results.stage(example(1, Some(FallbackReason::NoTarget)));
        assert_eq!(results.latest(MANUAL, None).unwrap().id, 1);
        results.stage(example(2, Some(FallbackReason::FocusTimeout)));
        results.clear_manual();
        let new = results.latest(MANUAL, Some(1)).unwrap();
        assert_eq!(new.id, 2);
        assert_refused(&results, MANUAL, 1, "original", 2);
    }

    #[test]
    fn copy_checks_the_known_revision_and_keeps_only_the_displayed_predecessor() {
        let results = ResultText::default();
        results.stage(example(1, None));
        assert_eq!(results.latest(MAIN, None).unwrap().id, 1);
        for id in [2, 3, 4] {
            results.stage(example(id, None));
            assert_refused(&results, MAIN, 1, "original", id - 1);
            assert_eq!(results.latest(MAIN, Some(1)).unwrap().id, id);
            assert_refused(&results, MAIN, 1, "original", id - 1);
            assert_refused(&results, MAIN, id, "unknown", id);
            if id > 2 {
                assert_refused(&results, MAIN, id - 1, "edited", id);
            }
            results
                .copy_with(MAIN, 1, "original", id, |value| {
                    assert_eq!(value, "текст 1");
                    assert_refused(&results, MAIN, 1, "original", id);
                    Ok(())
                })
                .unwrap();
            results
                .copy_with(MAIN, id, "edited", id, |value| {
                    assert_eq!(value, format!("Текст {id}."));
                    Ok(())
                })
                .unwrap();
        }
        results.stage(example(5, None));
        assert_eq!(results.latest(MAIN, Some(4)).unwrap().id, 5);
        assert_refused(&results, MAIN, 1, "original", 5);
        results.copy_with(MAIN, 4, "edited", 5, |_| Ok(())).unwrap();
    }

    #[test]
    fn copy_failure_preserves_the_original_and_both_causes() {
        let session = Session {
            id: 8,
            ..Default::default()
        };
        let mut data = ResultPayload::new(
            &session,
            "auto".into(),
            "α\nβ".repeat(4_000),
            None,
            Some(ApiError::InvalidResponse { status: 200 }),
        );
        data.reason = Some(FallbackReason::ClipboardChanged);
        assert_eq!(data.preferred(), data.original);
        let results = ResultText::default();
        results.stage(data);
        let json = serde_json::to_value(results.latest(MANUAL, None).unwrap()).unwrap();
        assert_eq!(json["reason"], "clipboard_changed");
        assert_eq!(json["warning"], "incomplete");
        assert!(json["edited"].is_null());
        assert_refused(&results, MANUAL, 8, "edited", 8);
        assert!(results
            .copy_with(MANUAL, 8, "original", 8, |_| Err("busy".into()))
            .is_err());
        results
            .copy_with(MANUAL, 8, "original", 8, |contents| {
                assert_eq!(contents, "α\nβ".repeat(4_000));
                Ok(())
            })
            .unwrap();
    }
}
