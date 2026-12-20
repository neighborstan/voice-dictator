//! Pipeline orchestration: hotkey -> recording -> STT -> enhance -> paste.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use tauri::{AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindowBuilder};

use crate::api::ApiError;
use crate::audio::capture_cpal::{AudioCapture, CaptureControl};
use crate::audio::monitor::{Captured, StopReason};
use crate::audio::preprocess::{self, TARGET_SAMPLE_RATE};
use crate::audio::CaptureFormat;
use crate::config::key_check::{KeyCheck, KeyStatus};
use crate::config::schema::AppConfig;
use crate::enhance::{EnhanceProvider, OpenAiEnhancer};
use crate::notifications::{self, DeliveryOutcome, DictationIssue};
use crate::paste::{self, FallbackReason, PasteStatus};
use crate::state::{AppEvent, AppState, SharedAppState};
use crate::stt::{self, OpenAiSttClient};
use crate::tray;

/// Активность записи и обработки принадлежит одной диктовке.
#[derive(Default)]
pub struct PipelineState {
    capture: Mutex<Option<Arc<CaptureControl>>>,
    processing: Mutex<Option<Processing>>,
    // Предупреждение не удерживает автомат в Error и не блокирует хоткей.
    last_issue: Mutex<Option<DictationIssue>>,
    pub(crate) show_notifications: AtomicBool,
    pub(crate) enhance_enabled: AtomicBool,
}

#[derive(Default)]
struct Session {
    cancel: AtomicBool,
    delivery: paste::DeliveryGate,
    key_revision: u64,
}

struct Processing {
    session: Arc<Session>,
    task: tauri::async_runtime::JoinHandle<()>,
    quit_requested: bool,
}

impl PipelineState {
    pub fn new() -> Self {
        Self::default()
    }

    pub(crate) fn last_issue(&self) -> Option<DictationIssue> {
        self.last_issue
            .lock()
            .expect("issue mutex poisoned")
            .clone()
    }

    fn replace_issue(&self, issue: Option<DictationIssue>) -> bool {
        let mut current = self.last_issue.lock().expect("issue mutex poisoned");
        if *current == issue {
            return false;
        }
        *current = issue;
        true
    }

    fn begin_capture(&self, control: CaptureControl, config: &AppConfig) -> Arc<CaptureControl> {
        self.cancel();
        let recording = Arc::new(control);
        self.show_notifications
            .store(config.show_notifications, Ordering::Relaxed);
        self.enhance_enabled
            .store(config.enhance_enabled, Ordering::Relaxed);
        *self.capture.lock().expect("capture mutex poisoned") = Some(recording.clone());
        recording
    }

    // Запоздалое завершение не должно забрать микрофон новой диктовки.
    fn finish_capture(&self, recording: &Arc<CaptureControl>) -> bool {
        self.capture
            .lock()
            .expect("capture mutex poisoned")
            .take_if(|active| Arc::ptr_eq(active, recording))
            .is_some()
    }

    fn is_current(&self, session: &Arc<Session>) -> bool {
        self.processing
            .lock()
            .expect("processing mutex poisoned")
            .as_ref()
            .is_some_and(|active| Arc::ptr_eq(&active.session, session))
    }

    fn finish_processing(&self) -> bool {
        self.processing
            .lock()
            .expect("processing mutex poisoned")
            .take()
            .is_some_and(|active| active.quit_requested)
    }

    /// Quit во время вставки сначала даёт исполнителю вернуть буфер.
    pub(crate) fn quit_after_delivery(&self) -> bool {
        let mut active = self.processing.lock().expect("processing mutex poisoned");
        let Some(active) = active.as_mut() else {
            return false;
        };
        active.quit_requested = true;
        active.session.delivery.cancel();
        true
    }

    /// Во время вставки нельзя прерывать задачу с временной записью в буфере.
    pub(crate) fn cancel_delivery(&self) {
        if let Some(active) = self
            .processing
            .lock()
            .expect("processing mutex poisoned")
            .as_ref()
        {
            active.session.delivery.cancel();
        }
    }

    pub(crate) fn can_cancel_delivery(&self) -> bool {
        self.processing
            .lock()
            .expect("processing mutex poisoned")
            .as_ref()
            .is_some_and(|active| active.session.delivery.can_cancel())
    }

    fn cancel(&self) {
        if let Some(recording) = self.capture.lock().expect("capture mutex poisoned").take() {
            recording.stop();
        }
        if let Some(processing) = self
            .processing
            .lock()
            .expect("processing mutex poisoned")
            .take()
        {
            processing.session.cancel.store(true, Ordering::Release);
            processing.session.delivery.cancel();
            processing.task.abort();
        }
    }
}

/// Обновляем открытые настройки без смены фокуса и перезагрузки формы.
pub(crate) fn publish_issue<R: Runtime>(app: &AppHandle<R>, issue: Option<DictationIssue>) {
    if app.state::<PipelineState>().replace_issue(issue) {
        crate::feedback_changed(app);
    }
}

/// Текст для ручного копирования при недоступной или небезопасной вставке.
#[derive(Clone, serde::Serialize)]
pub(crate) struct ResultPayload {
    text: String,
    reason: &'static str,
}

#[derive(Default)]
pub struct ResultText {
    pub(crate) latest: Mutex<Option<ResultPayload>>,
    // В Linux приложение обслуживает запросы вставки, пока жив владелец буфера.
    #[cfg(target_os = "linux")]
    clipboard: Mutex<Option<arboard::Clipboard>>,
}

impl ResultText {
    fn replace(&self, text: String, reason: FallbackReason) {
        *self.latest.lock().expect("result mutex poisoned") = Some(ResultPayload {
            text,
            reason: reason.message(),
        });
    }

    pub fn copy(&self, text: String) -> Result<(), String> {
        let mut clipboard =
            arboard::Clipboard::new().map_err(|e| format!("Clipboard unavailable: {e}"))?;
        clipboard
            .set_text(text)
            .map_err(|e| format!("Failed to copy: {e}"))?;
        #[cfg(target_os = "linux")]
        {
            *self.clipboard.lock().expect("clipboard mutex poisoned") = Some(clipboard);
        }
        Ok(())
    }
}

/// Запускает наблюдение за одной записью и фиксирует настройки до её завершения.
pub fn start_recording<R: Runtime>(app: &AppHandle<R>, config: AppConfig) {
    let target = paste::Target::capture();
    let (capture, control) = match AudioCapture::start() {
        Ok(pair) => pair,
        Err(e) => {
            tracing::warn!(error = %e, "could not start recording");
            handle_pipeline_error(
                app,
                DictationIssue::local(
                    "Recording failed",
                    "Check the microphone and microphone permissions.",
                ),
            );
            return;
        }
    };
    let recording = app.state::<PipelineState>().begin_capture(control, &config);
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let captured =
            tauri::async_runtime::spawn_blocking(move || (capture.record(&config), config)).await;
        let app = handle.clone();
        // В той же очереди, что и хоткей. Сначала проверяем принадлежность
        // события записи, затем меняем состояние и запускаем распознавание.
        if let Err(e) = handle.run_on_main_thread(move || {
            let pipeline = app.state::<PipelineState>();
            if !pipeline.finish_capture(&recording) {
                return;
            }
            match captured {
                Ok((Ok(data), config)) => finish_recording(&app, data, config, target),
                Ok((Err(crate::audio::AudioError::NoSpeech), _)) => {
                    handle_pipeline_error(&app, DictationIssue::no_speech());
                }
                Ok((Err(crate::audio::AudioError::Detector(_)), _)) => {
                    handle_pipeline_error(
                        &app,
                        DictationIssue::local(
                            "Silence detection failed",
                            "Recording discarded. Check auto-stop in Settings.",
                        ),
                    );
                }
                Ok((Err(e), _)) => {
                    tracing::warn!(error = %e, "recording discarded");
                    handle_pipeline_error(
                        &app,
                        DictationIssue::local(
                            "Recording failed",
                            "Audio capture stopped. Recording discarded. Check the microphone.",
                        ),
                    );
                }
                Err(_) => handle_pipeline_error(
                    &app,
                    DictationIssue::local(
                        "Recording failed",
                        "Audio capture failed. Recording discarded.",
                    ),
                ),
            }
        }) {
            tracing::error!(error = %e, "failed to dispatch recording result");
        }
    });
}

/// Ручная остановка делит один путь завершения с автостопом и лимитом.
pub fn stop_recording<R: Runtime>(app: &AppHandle<R>) {
    let pipeline = app.state::<PipelineState>();
    let capture = pipeline.capture.lock().expect("capture mutex poisoned");
    if let Some(recording) = capture.as_ref() {
        recording.stop();
    }
}

fn finish_recording<R: Runtime>(
    app: &AppHandle<R>,
    data: Captured,
    config: AppConfig,
    target: paste::Target,
) {
    tracing::info!(reason = ?data.reason, samples = data.samples.len(), "recording stopped");
    let shared = app.state::<SharedAppState>();
    if shared.current_state() == AppState::Recording {
        let event = match data.reason {
            StopReason::Limit => AppEvent::MaxDurationTimeout,
            StopReason::Silence => AppEvent::SilenceTimeout,
            StopReason::Manual => AppEvent::StopRecording,
        };
        dispatch_pipeline_event(app, event);
    }
    if shared.current_state() != AppState::Transcribing {
        return;
    }

    let check = app.state::<KeyCheck>();
    if check.status() == KeyStatus::Rejected {
        handle_pipeline_error(app, DictationIssue::rejected_key());
        return;
    }
    let api_key = match crate::config::secrets::load_api_key() {
        Ok(Some(key)) => key,
        Ok(None) => {
            handle_pipeline_error(
                app,
                DictationIssue::local("API key not configured", "Set an API key in Settings."),
            );
            return;
        }
        Err(_) => {
            handle_pipeline_error(
                app,
                DictationIssue::local(
                    "Could not load API key",
                    "Check access to the system key store.",
                ),
            );
            return;
        }
    };

    let session = Arc::new(Session {
        key_revision: check.revision(),
        ..Session::default()
    });
    let task = tauri::async_runtime::spawn(run_pipeline(
        app.clone(),
        data,
        config,
        api_key,
        target,
        Arc::clone(&session),
    ));
    *app.state::<PipelineState>()
        .processing
        .lock()
        .expect("processing mutex poisoned") = Some(Processing {
        session,
        task,
        quit_requested: false,
    });
}

/// Отменяет текущую диктовку, не переиспользуя её флаг в следующей.
pub fn cancel_pipeline<R: Runtime>(app: &AppHandle<R>) {
    app.state::<PipelineState>().cancel();
}

// --- Pipeline core ---

/// Результат обработки аудио-pipeline (до вставки/доставки).
#[cfg_attr(test, derive(Debug))]
pub(crate) enum ProcessingOutcome {
    /// Текст готов к вставке или показу в окне результата.
    Text {
        text: String,
        warning: Option<ApiError>,
    },
    /// Запись слишком короткая после обрезки тишины.
    TooShort { duration_ms: u32 },
    /// STT вернул пустой текст (речь не обнаружена).
    NoSpeech,
    /// Обработка отменена пользователем.
    Cancelled,
    /// Неустранимая ошибка в процессе обработки.
    Error(DictationIssue),
}

/// Основная обработка аудио: препроцессинг -> обрезка -> STT -> enhance.
///
/// Без зависимостей от Tauri. Вызывает `on_transcription_done` после STT,
/// чтобы вызывающий код мог обновить UI-состояние (Transcribing -> Enhancing).
pub(crate) async fn process_audio(
    audio: &[f32],
    format: &CaptureFormat,
    config: &AppConfig,
    api_key: &str,
    cancel: &AtomicBool,
    on_transcription_done: impl FnOnce() + Send,
) -> ProcessingOutcome {
    let pipeline_start = Instant::now();
    let is_cancelled = || cancel.load(Ordering::SeqCst);

    tracing::info!(
        samples = audio.len(),
        sample_rate = format.sample_rate,
        channels = format.channels,
        "pipeline processing started"
    );

    // Шаг 1: Препроцессинг (моно 16кГц)
    let step = Instant::now();
    let processed = preprocess::preprocess(audio, format.channels, format.sample_rate);
    tracing::info!(
        ms = step.elapsed().as_millis() as u64,
        samples = processed.len(),
        "preprocess complete"
    );

    // Шаг 2: Обрезка тишины (если включено)
    let trimmed = if config.vad_trim_silence {
        let step = Instant::now();
        let result = preprocess::trim_silence(&processed, TARGET_SAMPLE_RATE);
        tracing::info!(
            ms = step.elapsed().as_millis() as u64,
            before = processed.len(),
            after = result.len(),
            "trim silence complete"
        );
        result.to_vec()
    } else {
        processed
    };

    // Шаг 3: Проверка минимальной длительности
    let duration_ms = (trimmed.len() as u64 * 1000 / TARGET_SAMPLE_RATE as u64) as u32;
    if duration_ms < config.min_recording_duration_ms {
        tracing::info!(
            duration_ms,
            min_ms = config.min_recording_duration_ms,
            "recording too short"
        );
        return ProcessingOutcome::TooShort { duration_ms };
    }

    if is_cancelled() {
        tracing::info!("pipeline cancelled before STT");
        return ProcessingOutcome::Cancelled;
    }

    // Шаг 4: STT
    let step = Instant::now();
    let language = match config.language.as_str() {
        "auto" => None,
        lang => Some(lang),
    };

    let stt_client = match OpenAiSttClient::from_config(config, api_key) {
        Ok(c) => c,
        Err(e) => {
            return ProcessingOutcome::Error(DictationIssue::transcription(e));
        }
    };

    let raw_text = match stt::transcribe_audio(
        Arc::new(stt_client),
        &trimmed,
        TARGET_SAMPLE_RATE,
        language,
        None,
        None,
    )
    .await
    {
        Ok(text) => text,
        Err(e) => {
            return ProcessingOutcome::Error(DictationIssue::transcription(e));
        }
    };

    tracing::info!(
        ms = step.elapsed().as_millis() as u64,
        chars = raw_text.chars().count(),
        "STT complete"
    );

    if raw_text.trim().is_empty() {
        tracing::info!("STT returned empty text");
        return ProcessingOutcome::NoSpeech;
    }

    if is_cancelled() {
        tracing::info!("pipeline cancelled after STT");
        return ProcessingOutcome::Cancelled;
    }

    // Уведомляем вызывающий код о завершении STT (для перехода состояния UI)
    on_transcription_done();
    if is_cancelled() {
        return ProcessingOutcome::Cancelled;
    }

    // Шаг 5: Enhance (если включено)
    let (text, warning) = if config.enhance_enabled {
        let step = Instant::now();
        match enhance_text(config, api_key, &raw_text, language).await {
            Ok(enhanced) => {
                tracing::info!(
                    ms = step.elapsed().as_millis() as u64,
                    raw_chars = raw_text.chars().count(),
                    enhanced_chars = enhanced.chars().count(),
                    "enhance complete"
                );
                (enhanced, None)
            }
            Err(e) => {
                tracing::warn!(error = %e, "Enhance request failed, returning raw text");
                (raw_text, Some(e))
            }
        }
    } else {
        tracing::debug!("enhance disabled, using raw text");
        (raw_text, None)
    };

    if is_cancelled() {
        tracing::info!("pipeline cancelled after enhance");
        return ProcessingOutcome::Cancelled;
    }

    tracing::info!(
        total_ms = pipeline_start.elapsed().as_millis() as u64,
        chars = text.chars().count(),
        "pipeline processing completed"
    );

    ProcessingOutcome::Text { text, warning }
}

// Все изменения состояния и уведомления проходят через ту же очередь, что и
// хоткей. В очереди после отмены может остаться ответ прежней диктовки.
fn post_if_current<R: Runtime>(
    app: &AppHandle<R>,
    session: &Arc<Session>,
    action: impl FnOnce(&AppHandle<R>) + Send + 'static,
) -> tokio::sync::oneshot::Receiver<()> {
    let (sent, received) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    let session = Arc::clone(session);
    if let Err(e) = app.run_on_main_thread(move || {
        if handle.state::<PipelineState>().is_current(&session) {
            action(&handle);
            let _ = sent.send(());
        }
    }) {
        tracing::error!(error = %e, "failed to dispatch session event");
    }
    received
}

async fn run_pipeline<R: Runtime>(
    app: AppHandle<R>,
    data: Captured,
    config: AppConfig,
    api_key: String,
    target: paste::Target,
    session: Arc<Session>,
) {
    let started = Instant::now();
    let outcome = process_audio(
        &data.samples,
        &data.format,
        &config,
        &api_key,
        &session.cancel,
        || {
            drop(post_if_current(&app, &session, |app| {
                dispatch_pipeline_event(app, AppEvent::TranscriptionDone);
            }));
        },
    )
    .await;
    drop(data);
    drop(api_key);
    let key_revision = session.key_revision;

    if let ProcessingOutcome::Text { text, warning } = outcome {
        // До подтверждения перехода в Pasting задачу можно прервать целиком.
        // После него за отмену и очистку отвечает сам исполнитель вставки.
        if post_if_current(&app, &session, |app| {
            dispatch_pipeline_event(app, AppEvent::EnhancementDone);
        })
        .await
        .is_err()
        {
            return;
        }
        let worker_app = app.clone();
        let worker_session = Arc::clone(&session);
        let step = Instant::now();
        let delivery = tokio::task::spawn_blocking(move || {
            let committed = || {
                drop(post_if_current(&worker_app, &worker_session, |app| {
                    tray::update_tray(app, AppState::Pasting);
                }));
            };
            let gate = &worker_session.delivery;
            let status = paste::paste_text(&text, &target, gate, committed);
            tracing::info!(
                ms = step.elapsed().as_millis() as u64,
                ?status,
                "paste complete"
            );
            delivery_outcome(status, gate, |reason| {
                committed();
                show_result_window(&worker_app, text, reason)
            })
        })
        .await
        .unwrap_or(DeliveryOutcome::ResultFailed);
        drop(post_if_current(&app, &session, move |app| {
            let quit = app.state::<PipelineState>().finish_processing();
            let issue = notifications::delivery_issue(delivery, warning);
            if delivery != DeliveryOutcome::Cancelled {
                if matches!(warning, Some(ApiError::AuthFailed | ApiError::InvalidKey))
                    && app.state::<KeyCheck>().reject(key_revision)
                {
                    crate::feedback_changed(app);
                }
                publish_issue(app, issue.clone());
            }
            dispatch_pipeline_event(app, AppEvent::PasteDone);
            notifications::notify_delivery(app, delivery, issue.as_ref());
            if quit {
                app.exit(0);
            }
        }));
    } else {
        drop(post_if_current(&app, &session, move |app| {
            app.state::<PipelineState>().finish_processing();
            match outcome {
                ProcessingOutcome::TooShort { duration_ms } => {
                    tracing::info!(duration_ms, "recording too short");
                    report_issue(
                        app,
                        DictationIssue::local(
                            "Recording too short",
                            "Try recording a longer phrase.",
                        ),
                    );
                    abort_pipeline(app);
                }
                ProcessingOutcome::NoSpeech => {
                    report_issue(app, DictationIssue::no_speech());
                    abort_pipeline(app);
                }
                ProcessingOutcome::Error(issue) => {
                    if issue.rejected_key && app.state::<KeyCheck>().reject(key_revision) {
                        crate::feedback_changed(app);
                    }
                    handle_pipeline_error(app, issue)
                }
                ProcessingOutcome::Cancelled => abort_pipeline(app),
                ProcessingOutcome::Text { .. } => unreachable!(),
            }
        }));
    }
    tracing::info!(
        total_ms = started.elapsed().as_millis() as u64,
        "pipeline completed"
    );
}

fn delivery_outcome(
    status: PasteStatus,
    gate: &paste::DeliveryGate,
    show: impl FnOnce(FallbackReason) -> bool,
) -> DeliveryOutcome {
    match status {
        PasteStatus::Pasted => DeliveryOutcome::PasteSent,
        PasteStatus::ClipboardOnly => DeliveryOutcome::ClipboardOnly,
        PasteStatus::Cancelled => DeliveryOutcome::Cancelled,
        PasteStatus::RestoreFailed { needs_result } => {
            if needs_result && gate.commit() && !show(FallbackReason::RestoreFailed) {
                DeliveryOutcome::RestoreAndResultFailed
            } else {
                DeliveryOutcome::RestoreFailed
            }
        }
        PasteStatus::ResultWindow(reason) => {
            if !gate.commit() {
                DeliveryOutcome::Cancelled
            } else if show(reason) {
                DeliveryOutcome::ResultShown
            } else {
                DeliveryOutcome::ResultFailed
            }
        }
    }
}

// --- Helpers ---

/// Улучшает текст через OpenAI Responses API.
async fn enhance_text(
    config: &AppConfig,
    api_key: &str,
    raw_text: &str,
    language: Option<&str>,
) -> std::result::Result<String, ApiError> {
    OpenAiEnhancer::from_config(config, api_key)?
        .enhance(raw_text, language)
        .await
}

/// Отправляет событие pipeline: переход состояния + трей + уведомление.
fn dispatch_pipeline_event<R: Runtime>(app: &AppHandle<R>, event: AppEvent) {
    let shared = app.state::<SharedAppState>();
    let (old, new) = shared.dispatch_with_old(&event);
    if old != new {
        tray::update_tray(app, new);
        notifications::notify_state_change(app, old, new);
    }
}

fn report_issue<R: Runtime>(app: &AppHandle<R>, issue: DictationIssue) {
    notifications::notify_issue(app, &issue);
    publish_issue(app, Some(issue));
}

/// Состояние возвращается в Idle, но пользователь по-прежнему видит причину.
fn handle_pipeline_error<R: Runtime>(app: &AppHandle<R>, issue: DictationIssue) {
    let message = issue.message();
    tracing::error!("pipeline error: {message}");
    report_issue(app, issue);

    let shared = app.state::<SharedAppState>();
    shared.dispatch_with_old(&AppEvent::Failed(message));
    let (_, idle_state) = shared.dispatch_with_old(&AppEvent::ErrorAcknowledged);
    tray::update_tray(app, idle_state);
}

/// Прерывает pipeline штатно -> Idle (слишком короткая запись, нет речи и т.д.).
fn abort_pipeline<R: Runtime>(app: &AppHandle<R>) {
    let shared = app.state::<SharedAppState>();
    let (old, new) = shared.dispatch_with_old(&AppEvent::Cancel);
    if old != new {
        tray::update_tray(app, new);
    }
}

/// Открывает или обновляет Result на рабочем потоке. Успех требует
/// и показа окна, и передачи ему события с новым результатом.
fn show_result_window<R: Runtime>(
    app: &AppHandle<R>,
    text: String,
    reason: FallbackReason,
) -> bool {
    let result = app.state::<ResultText>();
    result.replace(text, reason);
    let shown = if let Some(window) = app.get_webview_window("result") {
        app.emit_to("result", "result-text-updated", ())
            .and_then(|_| window.unminimize())
            .and_then(|_| window.show())
            .map(|_| {
                if let Err(e) = window.set_focus() {
                    tracing::warn!(error = %e, "result window focus declined");
                }
            })
    } else {
        WebviewWindowBuilder::new(app, "result", WebviewUrl::App("/result".into()))
            .title("VoiceDictator - Result")
            .inner_size(420.0, 340.0)
            .always_on_top(true)
            .center()
            .resizable(true)
            .build()
            .map(|_| ())
    };
    if let Err(error) = shown {
        tracing::error!(%error, "result window unavailable");
        return false;
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_issue_should_survive_cancellation_until_cleared_or_replaced() {
        let state = PipelineState::new();
        let issue = DictationIssue::transcription(ApiError::CreditBalanceExhausted.into());
        assert_eq!(state.last_issue(), None);
        assert!(state.replace_issue(Some(issue.clone())));
        state.cancel();
        assert_eq!(state.last_issue(), Some(issue.clone()));
        assert!(!state.replace_issue(Some(issue)));
        assert!(state.replace_issue(Some(DictationIssue::no_speech())));
        assert_eq!(state.last_issue(), Some(DictationIssue::no_speech()));
        assert!(state.replace_issue(None));
        assert_eq!(state.last_issue(), None);
    }

    #[test]
    fn cancelled_session_cannot_open_result_or_deliver_late_events() {
        let state = PipelineState::new();
        let start = || {
            let session = Arc::new(Session::default());
            *state.processing.lock().unwrap() = Some(Processing {
                session: Arc::clone(&session),
                task: tauri::async_runtime::spawn(async {}),
                quit_requested: false,
            });
            session
        };
        let first = start();
        state.cancel();
        let next = start();
        assert!(first.cancel.load(Ordering::Acquire));
        assert!(!state.is_current(&first));
        assert!(state.is_current(&next));
        assert_eq!(
            delivery_outcome(
                PasteStatus::ResultWindow(FallbackReason::FocusChanged),
                &first.delivery,
                |_| panic!("stale result")
            ),
            DeliveryOutcome::Cancelled
        );
        assert!(state.can_cancel_delivery());
        state.cancel_delivery();
        assert!(!state.can_cancel_delivery());
        assert!(next.delivery.cancelled());
        assert!(state.is_current(&next), "keep the session until cleanup");
        assert!(!state.finish_processing());
        assert!(!state.is_current(&next));
    }

    #[test]
    fn quit_during_paste_should_wait_for_cleanup_even_after_input_started() {
        let state = PipelineState::new();
        assert!(!state.quit_after_delivery());
        for committed in [false, true] {
            let session = Arc::new(Session::default());
            if committed {
                assert!(session.delivery.commit());
            }
            *state.processing.lock().unwrap() = Some(Processing {
                session: Arc::clone(&session),
                task: tauri::async_runtime::spawn(async {}),
                quit_requested: false,
            });
            assert!(state.quit_after_delivery());
            assert!(state.is_current(&session));
            assert_eq!(session.delivery.cancelled(), !committed);
            assert!(state.finish_processing());
            assert!(!state.finish_processing());
        }
    }

    #[test]
    fn failed_restore_should_offer_result_unless_cancelled() {
        let status = PasteStatus::RestoreFailed { needs_result: true };
        for shown in [true, false] {
            let gate = paste::DeliveryGate::default();
            let outcome = delivery_outcome(status.clone(), &gate, |reason| {
                assert_eq!(reason, FallbackReason::RestoreFailed);
                shown
            });
            assert_eq!(
                outcome,
                if shown {
                    DeliveryOutcome::RestoreFailed
                } else {
                    DeliveryOutcome::RestoreAndResultFailed
                }
            );
            assert!(!gate.can_cancel());
        }
        let gate = paste::DeliveryGate::default();
        gate.cancel();
        assert_eq!(
            delivery_outcome(status, &gate, |_| panic!("cancelled")),
            DeliveryOutcome::RestoreFailed
        );
    }

    #[test]
    fn delivery_should_report_what_happened_even_if_cancellation_is_too_late() {
        for (shown, expected) in [
            (true, DeliveryOutcome::ResultShown),
            (false, DeliveryOutcome::ResultFailed),
        ] {
            let gate = paste::DeliveryGate::default();
            let result = delivery_outcome(
                PasteStatus::ResultWindow(FallbackReason::FocusTimeout),
                &gate,
                |reason| {
                    assert_eq!(reason, FallbackReason::FocusTimeout);
                    gate.cancel();
                    assert!(!gate.cancelled());
                    shown
                },
            );
            assert_eq!(result, expected);
        }
        for (status, expected) in [
            (PasteStatus::Pasted, DeliveryOutcome::PasteSent),
            (PasteStatus::ClipboardOnly, DeliveryOutcome::ClipboardOnly),
            (
                PasteStatus::RestoreFailed {
                    needs_result: false,
                },
                DeliveryOutcome::RestoreFailed,
            ),
            (PasteStatus::Cancelled, DeliveryOutcome::Cancelled),
        ] {
            assert_eq!(
                delivery_outcome(status, &paste::DeliveryGate::default(), |_| panic!(
                    "unexpected window"
                )),
                expected
            );
        }
    }

    #[test]
    fn capture_should_accept_only_one_completion_for_the_current_session() {
        let state = PipelineState::new();
        let control = CaptureControl::for_test();
        let old = state.begin_capture(control, &AppConfig::default());
        state.cancel();

        let control = CaptureControl::for_test();
        let active = state.begin_capture(control, &AppConfig::default());
        assert!(!state.finish_capture(&old));
        assert!(state.finish_capture(&active));
        assert!(!state.finish_capture(&active));
    }

    #[test]
    fn capture_should_keep_notifications_until_next_recording() {
        let state = PipelineState::new();
        let control = CaptureControl::for_test();
        let mut settings = AppConfig::default();
        let active = state.begin_capture(control, &settings);
        settings.show_notifications = false;
        assert!(state.finish_capture(&active));
        assert!(state.show_notifications.load(Ordering::Relaxed));

        let control = CaptureControl::for_test();
        state.begin_capture(control, &settings);
        assert!(!state.show_notifications.load(Ordering::Relaxed));
    }

    #[test]
    fn result_text_and_reason_are_replaced_together() {
        let result = ResultText::default();
        assert!(result.latest.lock().unwrap().is_none());
        for (text, reason) in [
            ("First", FallbackReason::FocusChanged),
            ("Second", FallbackReason::ClipboardFormat),
        ] {
            result.replace(text.to_owned(), reason);
            let payload = result.latest.lock().unwrap().clone().unwrap();
            assert_eq!(payload.text, text);
            assert_eq!(payload.reason, reason.message());
        }
    }
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::audio::CaptureFormat;
    use crate::config::schema::AppConfig;
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    /// Генерирует синусоидальный тон 440Гц с заданной частотой дискретизации.
    fn generate_tone(sample_rate: u32, duration_ms: u32, amplitude: f32) -> Vec<f32> {
        let num_samples = (sample_rate * duration_ms / 1000) as usize;
        (0..num_samples)
            .map(|i| {
                let t = i as f32 / sample_rate as f32;
                amplitude * (2.0 * std::f32::consts::PI * 440.0 * t).sin()
            })
            .collect()
    }

    fn make_test_config(base_url: &str) -> AppConfig {
        AppConfig {
            api_base_url: base_url.to_string(),
            min_recording_duration_ms: 300,
            vad_trim_silence: false,
            enhance_enabled: true,
            connect_timeout_sec: 5,
            read_timeout_stt_sec: 10,
            read_timeout_enhance_sec: 10,
            retry_count: 0,
            language: "auto".to_string(),
            ..Default::default()
        }
    }

    fn make_test_format() -> CaptureFormat {
        CaptureFormat {
            sample_rate: 16000,
            channels: 1,
        }
    }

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

    #[tokio::test]
    async fn exhausted_credits_should_stop_transcription_or_keep_original_on_enhancement_failure() {
        let audio = generate_tone(16000, 1000, 0.3);
        let raw = "TEST-PRIVATE original transcript";
        for fail_stt in [true, false] {
            let server = MockServer::start().await;
            let mut config = make_test_config(&server.uri());
            config.language = "ru".to_owned();
            config.retry_count = 2;
            let refused = || {
                ResponseTemplate::new(429)
                    .append_header("Retry-After", "1")
                    .set_body_json(serde_json::json!({"error": {
                        "type": "insufficient_quota", "code": "credit_balance_exhausted",
                        "message": raw
                    }}))
            };
            Mock::given(path("/v1/audio/transcriptions"))
                .respond_with(if fail_stt {
                    refused()
                } else {
                    ResponseTemplate::new(200).set_body_json(serde_json::json!({"text":raw}))
                })
                .expect(1)
                .mount(&server)
                .await;
            Mock::given(path("/v1/responses"))
                .respond_with(refused())
                .expect(if fail_stt { 0 } else { 1 })
                .mount(&server)
                .await;
            let result = process_audio(
                &audio,
                &make_test_format(),
                &config,
                "TEST-PRIVATE-KEY",
                &AtomicBool::new(false),
                || assert!(!fail_stt),
            )
            .await;
            let issue = match result {
                ProcessingOutcome::Error(issue) if fail_stt => {
                    assert_eq!(issue.title, "Transcription failed");
                    issue
                }
                ProcessingOutcome::Text { text, warning } if !fail_stt => {
                    assert_eq!(text, raw);
                    assert_eq!(warning, Some(ApiError::CreditBalanceExhausted));
                    notifications::delivery_issue(DeliveryOutcome::PasteSent, warning).unwrap()
                }
                _ => panic!("unexpected outcome for exhausted credits"),
            };
            assert!(issue.detail.contains("credits exhausted"));
            assert!(!issue.rejected_key);
            assert!(!issue.message().contains("TEST-PRIVATE"));
            server.verify().await;
        }
    }

    #[tokio::test]
    async fn pipeline_should_complete_happy_path_with_mock_stt_and_enhance() {
        // Given: mock STT возвращает сырой текст, mock enhance - улучшенный.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "text": "hello world" })),
            )
            .mount(&server)
            .await;

        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(make_responses_json("Hello, world!")),
            )
            .mount(&server)
            .await;

        let audio = generate_tone(16000, 1000, 0.3);
        let config = make_test_config(&server.uri());
        let cancel = AtomicBool::new(false);

        // When
        let outcome = process_audio(
            &audio,
            &make_test_format(),
            &config,
            "test-key",
            &cancel,
            || {},
        )
        .await;

        // Then
        match outcome {
            ProcessingOutcome::Text {
                text,
                warning: None,
            } => {
                assert_eq!(text, "Hello, world!");
            }
            other => panic!("ожидался Text, получено: {other:?}"),
        }
    }

    #[tokio::test]
    async fn pipeline_should_extract_text_when_enhance_returns_mixed_output_with_reasoning() {
        // Given: STT возвращает текст; enhance - смешанный вывод с reasoning-
        // элементами (пустые content) и message-элементами.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "text": "test transcription result" })),
            )
            .mount(&server)
            .await;

        // Responses API: reasoning-элемент (без content) + message-элемент (с текстом)
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                "id": "resp_mixed",
                "output": [
                    {
                        "type": "reasoning",
                        "content": []
                    },
                    {
                        "type": "message",
                        "content": [{
                            "type": "output_text",
                            "text": "Test transcription result."
                        }]
                    }
                ]
            })))
            .mount(&server)
            .await;

        let audio = generate_tone(16000, 1000, 0.3);
        let config = make_test_config(&server.uri());
        let cancel = AtomicBool::new(false);

        // When
        let outcome = process_audio(
            &audio,
            &make_test_format(),
            &config,
            "test-key",
            &cancel,
            || {},
        )
        .await;

        // Then: текст извлечен из message-элемента, reasoning-элемент пропущен
        match outcome {
            ProcessingOutcome::Text {
                text,
                warning: None,
            } => {
                assert_eq!(
                    text, "Test transcription result.",
                    "текст должен быть извлечен из message-элемента enhance-ответа"
                );
            }
            other => panic!("ожидался Text, получено: {other:?}"),
        }
    }

    #[tokio::test]
    async fn pipeline_should_abort_before_stt_when_trimmed_audio_is_too_short() {
        // Given: аудио всего 100ms, но min_recording_duration_ms = 500ms.
        // STT endpoint НЕ должен вызываться.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0) // не должен вызываться
            .mount(&server)
            .await;

        let audio = generate_tone(16000, 100, 0.3);
        let mut config = make_test_config(&server.uri());
        config.min_recording_duration_ms = 500;
        let cancel = AtomicBool::new(false);

        // When
        let outcome = process_audio(
            &audio,
            &make_test_format(),
            &config,
            "test-key",
            &cancel,
            || {},
        )
        .await;

        // Then
        assert!(
            matches!(outcome, ProcessingOutcome::TooShort { .. }),
            "ожидался TooShort, получено: {outcome:?}"
        );
    }

    #[tokio::test]
    async fn pipeline_should_cancel_to_idle_when_cancel_requested_before_stt() {
        // Given: флаг отмены установлен до начала обработки.
        // STT endpoint НЕ должен вызываться.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(ResponseTemplate::new(200))
            .expect(0)
            .mount(&server)
            .await;

        let audio = generate_tone(16000, 1000, 0.3);
        let config = make_test_config(&server.uri());
        let cancel = AtomicBool::new(true); // установлен заранее

        // When
        let outcome = process_audio(
            &audio,
            &make_test_format(),
            &config,
            "test-key",
            &cancel,
            || {},
        )
        .await;

        // Then
        assert!(
            matches!(outcome, ProcessingOutcome::Cancelled),
            "ожидался Cancelled, получено: {outcome:?}"
        );
    }

    #[tokio::test]
    async fn pipeline_should_use_raw_text_when_enhance_disabled() {
        // Given: enhance_enabled = false, нужен только mock STT.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "text": "raw dictation text" })),
            )
            .mount(&server)
            .await;

        // Enhance endpoint НЕ должен вызываться
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(ResponseTemplate::new(500))
            .expect(0)
            .mount(&server)
            .await;

        let audio = generate_tone(16000, 1000, 0.3);
        let mut config = make_test_config(&server.uri());
        config.enhance_enabled = false;
        let cancel = AtomicBool::new(false);

        // When
        let outcome = process_audio(
            &audio,
            &make_test_format(),
            &config,
            "test-key",
            &cancel,
            || {},
        )
        .await;

        // Then
        match outcome {
            ProcessingOutcome::Text {
                text,
                warning: None,
            } => {
                assert_eq!(text, "raw dictation text");
            }
            other => panic!("ожидался Text, получено: {other:?}"),
        }
    }

    #[tokio::test]
    async fn pipeline_should_call_on_transcription_done_after_stt() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .set_body_json(serde_json::json!({ "text": "test text" })),
            )
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/responses"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(make_responses_json("Test text.")),
            )
            .mount(&server)
            .await;

        let audio = generate_tone(16000, 1000, 0.3);
        let config = make_test_config(&server.uri());
        let cancel = AtomicBool::new(false);
        let callback_called = Arc::new(AtomicBool::new(false));
        let callback_flag = Arc::clone(&callback_called);

        // When
        let _outcome = process_audio(
            &audio,
            &make_test_format(),
            &config,
            "test-key",
            &cancel,
            move || {
                callback_flag.store(true, Ordering::SeqCst);
            },
        )
        .await;

        // Then
        assert!(
            callback_called.load(Ordering::SeqCst),
            "callback on_transcription_done должен быть вызван после успешного STT"
        );
    }

    #[tokio::test]
    async fn pipeline_should_return_no_speech_when_stt_returns_empty_text() {
        // Given: STT возвращает пустой/только пробелы текст.
        // Pipeline интерпретирует пустой текст как отсутствие речи.
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(serde_json::json!({ "text": "   " })),
            )
            .mount(&server)
            .await;

        let audio = generate_tone(16000, 1000, 0.3);
        let config = make_test_config(&server.uri());
        let cancel = AtomicBool::new(false);

        // When
        let outcome = process_audio(
            &audio,
            &make_test_format(),
            &config,
            "test-key",
            &cancel,
            || {},
        )
        .await;

        // Then: пустой текст от STT = NoSpeech
        assert!(
            matches!(outcome, ProcessingOutcome::NoSpeech),
            "ожидался NoSpeech для пустого результата STT, получено: {outcome:?}"
        );
    }

    #[tokio::test]
    async fn pipeline_should_return_error_when_stt_fails_with_401() {
        // Given
        let server = MockServer::start().await;
        Mock::given(method("POST"))
            .and(path("/v1/audio/transcriptions"))
            .respond_with(ResponseTemplate::new(401))
            .mount(&server)
            .await;

        let audio = generate_tone(16000, 1000, 0.3);
        let mut config = make_test_config(&server.uri());
        config.retry_count = 0;
        let cancel = AtomicBool::new(false);

        // When
        let outcome = process_audio(
            &audio,
            &make_test_format(),
            &config,
            "test-key",
            &cancel,
            || {},
        )
        .await;

        // Then
        match outcome {
            ProcessingOutcome::Error(issue) => {
                assert_eq!(issue.title, "Transcription failed");
                assert!(issue.detail.contains("HTTP 401"));
            }
            other => panic!("expected Error, got: {other:?}"),
        }
    }
}
