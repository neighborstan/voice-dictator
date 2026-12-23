use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::config::schema::RecordingMode;

const LATE_STOP_WINDOW: Duration = Duration::from_secs(2);

/// Состояния конечного автомата приложения.
///
/// Определяет жизненный цикл диктовки: от ожидания до вставки текста.
/// Переходы управляются функцией `transition`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[allow(dead_code)]
pub enum AppState {
    Idle,
    Recording,
    Transcribing,
    Enhancing,
    Pasting,
    Error,
}

/// События, вызывающие переходы между состояниями.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(dead_code)]
pub enum AppEvent {
    /// Явная команда запуска, допустимая только в ожидании.
    StartRecording,
    /// Остановка без отмены обработки, если запись уже завершилась.
    StopRecording,
    /// Toggle: начать/остановить запись
    HotkeyPressed,
    /// PTT: клавиша нажата
    HotkeyDown,
    /// PTT: клавиша отпущена
    HotkeyUp,
    /// VAD: тишина превысила порог (только toggle)
    SilenceTimeout,
    /// Достигнут лимит длительности записи
    MaxDurationTimeout,
    /// STT вернул результат
    TranscriptionDone,
    /// Улучшение текста завершено
    EnhancementDone,
    /// Вставка текста завершена
    PasteDone,
    /// Явная отмена из окна, меню или во время обработки по сочетанию
    Cancel,
    /// Ошибка в любом модуле
    Failed(String),
    /// Пользователь подтвердил ошибку
    ErrorAcknowledged,
}

/// Чистая функция перехода состояний.
///
/// При невалидном переходе возвращает текущее состояние без изменений.
#[allow(dead_code)]
pub fn transition(state: AppState, event: &AppEvent, mode: &RecordingMode) -> AppState {
    if let AppEvent::Failed(reason) = event {
        tracing::warn!(state = ?state, reason = %reason, "transition to Error");
        return AppState::Error;
    }

    let new_state = match (state, event) {
        (AppState::Idle, AppEvent::StartRecording) => AppState::Recording,
        (AppState::Recording, AppEvent::StopRecording) => AppState::Transcribing,
        (AppState::Recording, AppEvent::Cancel) => AppState::Idle,

        // Toggle: начать запись
        (AppState::Idle, AppEvent::HotkeyPressed) if *mode == RecordingMode::Toggle => {
            AppState::Recording
        }
        // Toggle: остановить запись
        (AppState::Recording, AppEvent::HotkeyPressed) if *mode == RecordingMode::Toggle => {
            AppState::Transcribing
        }

        // PTT: нажатие - начать запись
        (AppState::Idle, AppEvent::HotkeyDown) if *mode == RecordingMode::PushToTalk => {
            AppState::Recording
        }
        // PTT: отпускание - остановить запись
        (AppState::Recording, AppEvent::HotkeyUp) if *mode == RecordingMode::PushToTalk => {
            AppState::Transcribing
        }

        // VAD авто-стоп по тишине (только toggle)
        (AppState::Recording, AppEvent::SilenceTimeout) if *mode == RecordingMode::Toggle => {
            AppState::Transcribing
        }
        // Safety timeout (оба режима)
        (AppState::Recording, AppEvent::MaxDurationTimeout) => AppState::Transcribing,

        // Pipeline: последовательная обработка
        (AppState::Transcribing, AppEvent::TranscriptionDone) => AppState::Enhancing,
        (AppState::Enhancing, AppEvent::EnhancementDone) => AppState::Pasting,
        (AppState::Pasting, AppEvent::PasteDone) => AppState::Idle,

        // Отмену в Pasting обрабатывает исполнитель доставки и сообщает итог через PasteDone.
        (
            AppState::Transcribing | AppState::Enhancing,
            AppEvent::HotkeyPressed | AppEvent::Cancel,
        ) => AppState::Idle,

        // Error recovery
        (AppState::Error, AppEvent::ErrorAcknowledged) => AppState::Idle,

        // Невалидный переход - остаемся в текущем состоянии
        _ => {
            tracing::debug!(
                state = ?state,
                event = ?event,
                mode = ?mode,
                "ignored state transition, staying in current state"
            );
            return state;
        }
    };

    new_state
}

#[derive(PartialEq, Eq)]
enum HotkeyState {
    Released,
    Held,
    // Только отпускание, связанное с текущей записью Push-to-talk, может её остановить.
    StopOnRelease,
}

struct Controls {
    state: AppState,
    mode: RecordingMode,
    pending_mode: Option<RecordingMode>,
    hotkey: HotkeyState,
    late_stop_until: Option<Instant>,
}

/// Состояние диктовки и клавиш меняется под общей блокировкой.
pub struct SharedAppState {
    controls: Mutex<Controls>,
}

impl SharedAppState {
    /// Создает SharedAppState с начальным состоянием Idle.
    pub fn new(mode: RecordingMode) -> Self {
        Self {
            controls: Mutex::new(Controls {
                state: AppState::Idle,
                mode,
                pending_mode: None,
                hotkey: HotkeyState::Released,
                late_stop_until: None,
            }),
        }
    }

    fn lock(&self) -> MutexGuard<'_, Controls> {
        self.controls.lock().expect("state mutex poisoned")
    }

    /// Возвращает текущее состояние.
    pub fn current_state(&self) -> AppState {
        self.lock().state
    }

    /// Применяет событие и возвращает новое состояние.
    #[allow(dead_code)]
    pub fn dispatch(&self, event: &AppEvent) -> AppState {
        self.dispatch_with_old(event).1
    }

    /// Применяет событие и возвращает (old, new) атомарно.
    pub fn dispatch_with_old(&self, event: &AppEvent) -> (AppState, AppState) {
        self.dispatch_at(event, Instant::now())
    }

    fn dispatch_at(&self, event: &AppEvent, now: Instant) -> (AppState, AppState) {
        let mut controls = self.lock();
        let old = controls.state;
        let new = transition(old, event, &controls.mode);
        if old == new {
            return (old, new);
        }

        controls.state = new;
        if new == AppState::Idle {
            controls.late_stop_until = None;
            if let Some(mode) = controls.pending_mode.take() {
                controls.mode = mode;
            }
        } else if controls.mode == RecordingMode::Toggle
            && matches!(
                event,
                AppEvent::SilenceTimeout | AppEvent::MaxDurationTimeout
            )
        {
            controls.late_stop_until = Some(now + LATE_STOP_WINDOW);
        }
        if old == AppState::Recording && controls.hotkey == HotkeyState::StopOnRelease {
            // Таймер или трей уже завершил запись. Ждём отпускания даже в следующей сессии.
            controls.hotkey = HotkeyState::Held;
        }
        if new == AppState::Recording
            && matches!(event, AppEvent::HotkeyDown)
            && controls.hotkey == HotkeyState::Held
        {
            controls.hotkey = HotkeyState::StopOnRelease;
        }
        tracing::info!(from = ?old, to = ?new, event = ?event, "state transition");
        (old, new)
    }

    /// Возвращает режим текущей диктовки либо режим следующей записи в Idle.
    #[allow(dead_code)]
    pub fn recording_mode(&self) -> RecordingMode {
        self.lock().mode.clone()
    }

    /// Смена режима в занятом состоянии вступает в силу при возврате в Idle.
    pub fn set_recording_mode(&self, mode: RecordingMode) {
        let mut controls = self.lock();
        if controls.state == AppState::Idle {
            controls.mode = mode;
        } else {
            controls.pending_mode = Some(mode);
        }
    }

    /// Проверяет, можно ли заменить действующее сочетание клавиш.
    pub fn ensure_hotkey_change_allowed(&self) -> Result<(), String> {
        let controls = self.lock();
        if controls.state != AppState::Idle {
            return Err(
                "Cannot change the hotkey during dictation. Try again after dictation finishes."
                    .to_string(),
            );
        }
        if controls.hotkey != HotkeyState::Released {
            return Err("Release the current hotkey before changing it.".to_string());
        }
        Ok(())
    }

    /// Преобразует физическое нажатие или отпускание в одну команду без автоповтора.
    pub(crate) fn hotkey_event(&self, pressed: bool) -> Option<AppEvent> {
        self.hotkey_event_at(pressed, Instant::now())
    }

    fn hotkey_event_at(&self, pressed: bool, now: Instant) -> Option<AppEvent> {
        let mut controls = self.lock();
        if !pressed {
            let stop = controls.hotkey == HotkeyState::StopOnRelease;
            controls.hotkey = HotkeyState::Released;
            return stop.then_some(AppEvent::HotkeyUp);
        }
        if controls.hotkey != HotkeyState::Released {
            return None;
        }
        controls.hotkey = HotkeyState::Held;
        match (controls.state, &controls.mode) {
            (AppState::Idle, RecordingMode::Toggle) => Some(AppEvent::StartRecording),
            (AppState::Idle, RecordingMode::PushToTalk) => Some(AppEvent::HotkeyDown),
            (AppState::Recording, RecordingMode::Toggle) => Some(AppEvent::StopRecording),
            (AppState::Recording, RecordingMode::PushToTalk) => {
                // Запись начата из трея. Теперь её можно остановить отпусканием хоткея.
                controls.hotkey = HotkeyState::StopOnRelease;
                None
            }
            (AppState::Transcribing | AppState::Enhancing | AppState::Pasting, _) => {
                // После автостопа первое отдельное нажатие может быть запоздалой остановкой.
                if controls
                    .late_stop_until
                    .take()
                    .is_some_and(|until| now <= until)
                {
                    tracing::info!("ignored late stop hotkey after automatic recording stop");
                    return None;
                }
                Some(AppEvent::Cancel)
            }
            (AppState::Error, _) => None,
        }
    }
}

impl Default for SharedAppState {
    fn default() -> Self {
        Self::new(RecordingMode::default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- Toggle mode ---

    #[test]
    fn idle_should_start_recording_when_hotkey_pressed_in_toggle() {
        // Given
        let state = AppState::Idle;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::HotkeyPressed, &mode);

        // Then
        assert_eq!(new, AppState::Recording);
    }

    #[test]
    fn recording_should_start_transcribing_when_hotkey_pressed_in_toggle() {
        // Given
        let state = AppState::Recording;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::HotkeyPressed, &mode);

        // Then
        assert_eq!(new, AppState::Transcribing);
    }

    #[test]
    fn recording_should_start_transcribing_when_silence_timeout_in_toggle() {
        // Given
        let state = AppState::Recording;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::SilenceTimeout, &mode);

        // Then
        assert_eq!(new, AppState::Transcribing);
    }

    #[test]
    fn recording_should_start_transcribing_when_max_duration_timeout() {
        // Given
        let state = AppState::Recording;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::MaxDurationTimeout, &mode);

        // Then
        assert_eq!(new, AppState::Transcribing);
    }

    // --- PTT mode ---

    #[test]
    fn idle_should_start_recording_when_hotkey_down_in_ptt() {
        // Given
        let state = AppState::Idle;
        let mode = RecordingMode::PushToTalk;

        // When
        let new = transition(state, &AppEvent::HotkeyDown, &mode);

        // Then
        assert_eq!(new, AppState::Recording);
    }

    #[test]
    fn recording_should_start_transcribing_when_hotkey_up_in_ptt() {
        // Given
        let state = AppState::Recording;
        let mode = RecordingMode::PushToTalk;

        // When
        let new = transition(state, &AppEvent::HotkeyUp, &mode);

        // Then
        assert_eq!(new, AppState::Transcribing);
    }

    #[test]
    fn recording_should_start_transcribing_when_max_duration_timeout_in_ptt() {
        // Given
        let state = AppState::Recording;
        let mode = RecordingMode::PushToTalk;

        // When
        let new = transition(state, &AppEvent::MaxDurationTimeout, &mode);

        // Then
        assert_eq!(new, AppState::Transcribing);
    }

    // --- Pipeline progression ---

    #[test]
    fn transcribing_should_move_to_enhancing_when_done() {
        // Given
        let state = AppState::Transcribing;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::TranscriptionDone, &mode);

        // Then
        assert_eq!(new, AppState::Enhancing);
    }

    #[test]
    fn enhancing_should_move_to_pasting_when_done() {
        // Given
        let state = AppState::Enhancing;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::EnhancementDone, &mode);

        // Then
        assert_eq!(new, AppState::Pasting);
    }

    #[test]
    fn pasting_should_move_to_idle_when_done() {
        // Given
        let state = AppState::Pasting;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::PasteDone, &mode);

        // Then
        assert_eq!(new, AppState::Idle);
    }

    // --- Cancel ---

    #[test]
    fn recording_cancel_should_discard_audio_and_ignore_the_late_release() {
        for mode in [RecordingMode::Toggle, RecordingMode::PushToTalk] {
            let shared = SharedAppState::new(mode);
            assert_eq!(press_hotkey(&shared), AppState::Recording);
            assert_eq!(shared.dispatch(&AppEvent::Cancel), AppState::Idle);
            assert_eq!(shared.hotkey_event(true), None);
            assert_eq!(
                shared.dispatch(&AppEvent::StartRecording),
                AppState::Recording
            );
            assert_eq!(shared.hotkey_event(false), None);
            assert_eq!(shared.current_state(), AppState::Recording);
            assert_eq!(shared.dispatch(&AppEvent::Cancel), AppState::Idle);
            assert_eq!(shared.dispatch(&AppEvent::StopRecording), AppState::Idle);
        }
    }

    #[test]
    fn transcribing_should_cancel_on_hotkey_press() {
        // Given
        let state = AppState::Transcribing;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::HotkeyPressed, &mode);

        // Then
        assert_eq!(new, AppState::Idle);
    }

    #[test]
    fn enhancing_should_cancel_on_hotkey_press() {
        // Given
        let state = AppState::Enhancing;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::HotkeyPressed, &mode);

        // Then
        assert_eq!(new, AppState::Idle);
    }

    #[test]
    fn pasting_should_wait_for_paste_done_on_hotkey_press() {
        // Given
        let state = AppState::Pasting;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::HotkeyPressed, &mode);

        // Then
        assert_eq!(new, AppState::Pasting);
        assert_eq!(transition(new, &AppEvent::PasteDone, &mode), AppState::Idle);
    }

    #[test]
    fn transcribing_should_cancel_on_cancel_event() {
        // Given
        let state = AppState::Transcribing;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::Cancel, &mode);

        // Then
        assert_eq!(new, AppState::Idle);
    }

    #[test]
    fn enhancing_should_cancel_on_cancel_event() {
        // Given
        let state = AppState::Enhancing;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::Cancel, &mode);

        // Then
        assert_eq!(new, AppState::Idle);
    }

    #[test]
    fn pasting_should_wait_for_paste_done_on_cancel_event() {
        // Given
        let state = AppState::Pasting;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::Cancel, &mode);

        // Then
        assert_eq!(new, AppState::Pasting);
        assert_eq!(transition(new, &AppEvent::PasteDone, &mode), AppState::Idle);
    }

    // --- Error ---

    #[test]
    fn any_state_should_move_to_error_on_failure() {
        // Given
        let states = [
            AppState::Idle,
            AppState::Recording,
            AppState::Transcribing,
            AppState::Enhancing,
            AppState::Pasting,
        ];
        let mode = RecordingMode::Toggle;
        let event = AppEvent::Failed("test error".to_string());

        for state in states {
            // When
            let new = transition(state, &event, &mode);

            // Then
            assert_eq!(
                new,
                AppState::Error,
                "state {:?} should move to Error",
                state
            );
        }
    }

    #[test]
    fn error_should_move_to_idle_on_acknowledge() {
        // Given
        let state = AppState::Error;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::ErrorAcknowledged, &mode);

        // Then
        assert_eq!(new, AppState::Idle);
    }

    // --- Invalid transitions ---

    #[test]
    fn idle_should_ignore_hotkey_up_in_toggle() {
        // Given
        let state = AppState::Idle;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::HotkeyUp, &mode);

        // Then
        assert_eq!(new, AppState::Idle);
    }

    #[test]
    fn recording_should_ignore_hotkey_down_in_toggle() {
        // Given
        let state = AppState::Recording;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::HotkeyDown, &mode);

        // Then
        assert_eq!(new, AppState::Recording);
    }

    #[test]
    fn idle_should_ignore_hotkey_pressed_in_ptt() {
        // Given
        let state = AppState::Idle;
        let mode = RecordingMode::PushToTalk;

        // When
        let new = transition(state, &AppEvent::HotkeyPressed, &mode);

        // Then
        assert_eq!(new, AppState::Idle);
    }

    #[test]
    fn recording_should_ignore_silence_timeout_in_ptt() {
        // Given
        let state = AppState::Recording;
        let mode = RecordingMode::PushToTalk;

        // When
        let new = transition(state, &AppEvent::SilenceTimeout, &mode);

        // Then
        assert_eq!(new, AppState::Recording);
    }

    #[test]
    fn idle_should_ignore_transcription_done() {
        // Given
        let state = AppState::Idle;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::TranscriptionDone, &mode);

        // Then
        assert_eq!(new, AppState::Idle);
    }

    #[test]
    fn error_should_ignore_hotkey_pressed() {
        // Given
        let state = AppState::Error;
        let mode = RecordingMode::Toggle;

        // When
        let new = transition(state, &AppEvent::HotkeyPressed, &mode);

        // Then
        assert_eq!(new, AppState::Error);
    }

    // --- SharedAppState ---

    #[test]
    fn shared_state_should_start_idle() {
        // Given / When
        let shared = SharedAppState::default();

        // Then
        assert_eq!(shared.current_state(), AppState::Idle);
    }

    #[test]
    fn shared_state_dispatch_should_transition_correctly() {
        // Given
        let shared = SharedAppState::default();

        // When
        let new = shared.dispatch(&AppEvent::HotkeyPressed);

        // Then
        assert_eq!(new, AppState::Recording);
        assert_eq!(shared.current_state(), AppState::Recording);
    }

    #[test]
    fn shared_state_should_handle_full_pipeline() {
        // Given
        let shared = SharedAppState::default();

        // When / Then
        assert_eq!(
            shared.dispatch(&AppEvent::HotkeyPressed),
            AppState::Recording
        );
        assert_eq!(
            shared.dispatch(&AppEvent::HotkeyPressed),
            AppState::Transcribing
        );
        assert_eq!(
            shared.dispatch(&AppEvent::TranscriptionDone),
            AppState::Enhancing
        );
        assert_eq!(
            shared.dispatch(&AppEvent::EnhancementDone),
            AppState::Pasting
        );
        assert_eq!(shared.dispatch(&AppEvent::PasteDone), AppState::Idle);
    }

    #[test]
    fn shared_state_should_switch_recording_mode() {
        // Given
        let shared = SharedAppState::default();

        // When
        shared.set_recording_mode(RecordingMode::PushToTalk);
        let result = shared.dispatch(&AppEvent::HotkeyDown);

        // Then
        assert_eq!(result, AppState::Recording);
    }

    fn press_hotkey(shared: &SharedAppState) -> AppState {
        let command = shared.hotkey_event(true).expect("expected a fresh press");
        shared.dispatch(&command)
    }

    #[test]
    fn mode_change_should_apply_only_after_push_to_talk_finishes() {
        let shared = SharedAppState::new(RecordingMode::PushToTalk);
        assert_eq!(press_hotkey(&shared), AppState::Recording);

        shared.set_recording_mode(RecordingMode::Toggle);
        assert_eq!(shared.recording_mode(), RecordingMode::PushToTalk);
        let release = shared.hotkey_event(false).unwrap();
        assert_eq!(shared.dispatch(&release), AppState::Transcribing);
        assert_eq!(shared.recording_mode(), RecordingMode::PushToTalk);
        shared.dispatch(&AppEvent::TranscriptionDone);
        shared.dispatch(&AppEvent::EnhancementDone);
        assert_eq!(shared.recording_mode(), RecordingMode::PushToTalk);

        assert_eq!(shared.dispatch(&AppEvent::PasteDone), AppState::Idle);
        assert_eq!(shared.recording_mode(), RecordingMode::Toggle);
        assert_eq!(press_hotkey(&shared), AppState::Recording);
        assert_eq!(shared.hotkey_event(false), None);
    }

    #[test]
    fn latest_saved_mode_should_apply_after_cancel_or_error() {
        let shared = SharedAppState::default();
        shared.dispatch(&AppEvent::StartRecording);
        shared.set_recording_mode(RecordingMode::PushToTalk);
        assert_eq!(
            shared.dispatch(&AppEvent::SilenceTimeout),
            AppState::Transcribing
        );
        shared.set_recording_mode(RecordingMode::Toggle);
        shared.dispatch(&AppEvent::Cancel);
        assert_eq!(shared.recording_mode(), RecordingMode::Toggle);

        shared.dispatch(&AppEvent::StartRecording);
        shared.set_recording_mode(RecordingMode::PushToTalk);
        shared.dispatch(&AppEvent::Failed("stream interrupted".into()));
        assert_eq!(shared.recording_mode(), RecordingMode::Toggle);
        shared.dispatch(&AppEvent::ErrorAcknowledged);
        assert_eq!(shared.recording_mode(), RecordingMode::PushToTalk);
    }

    #[test]
    fn toggle_should_ignore_repeats_until_each_release() {
        let shared = SharedAppState::default();
        assert_eq!(press_hotkey(&shared), AppState::Recording);
        assert_eq!(shared.hotkey_event(true), None);
        assert_eq!(shared.hotkey_event(false), None);
        assert_eq!(press_hotkey(&shared), AppState::Transcribing);
        assert_eq!(shared.hotkey_event(true), None);
        assert_eq!(shared.hotkey_event(false), None);
        assert_eq!(press_hotkey(&shared), AppState::Idle);
        assert_eq!(shared.hotkey_event(true), None);
        assert_eq!(shared.hotkey_event(false), None);
        assert_eq!(press_hotkey(&shared), AppState::Recording);
    }

    #[test]
    fn toggle_auto_stop_should_ignore_only_the_first_fresh_press() {
        for reason in [AppEvent::MaxDurationTimeout, AppEvent::SilenceTimeout] {
            let shared = SharedAppState::default();
            assert_eq!(press_hotkey(&shared), AppState::Recording);
            let stop = Instant::now();
            let at = |ms| stop + Duration::from_millis(ms);
            shared.dispatch_at(&reason, stop);

            // Повтор ещё удерживаемого сочетания не расходует защиту.
            assert_eq!(shared.hotkey_event_at(true, at(10)), None);
            assert_eq!(shared.hotkey_event_at(false, at(20)), None);
            assert_eq!(shared.hotkey_event_at(true, at(966)), None);
            assert_eq!(shared.current_state(), AppState::Transcribing);
            assert_eq!(shared.hotkey_event_at(true, at(980)), None);
            assert_eq!(shared.hotkey_event_at(false, at(990)), None);

            shared.dispatch_at(&AppEvent::TranscriptionDone, at(1000));
            let command = shared.hotkey_event_at(true, at(1100)).unwrap();
            assert_eq!(command, AppEvent::Cancel);
            assert_eq!(shared.dispatch(&command), AppState::Idle);
        }
    }

    #[test]
    fn late_stop_window_should_cover_processing_stages_without_restarting() {
        for (elapsed_ms, expected) in [
            (0, None),
            (1999, None),
            (2000, None),
            (2001, Some(AppEvent::Cancel)),
        ] {
            for stage in [
                AppState::Transcribing,
                AppState::Enhancing,
                AppState::Pasting,
            ] {
                let shared = SharedAppState::default();
                shared.dispatch(&AppEvent::StartRecording);
                let stop = Instant::now();
                let press = stop + Duration::from_millis(elapsed_ms);
                shared.dispatch_at(&AppEvent::MaxDurationTimeout, stop);
                if stage != AppState::Transcribing {
                    shared.dispatch_at(&AppEvent::TranscriptionDone, press);
                }
                if stage == AppState::Pasting {
                    shared.dispatch_at(&AppEvent::EnhancementDone, press);
                }
                assert_eq!(shared.current_state(), stage);
                assert_eq!(shared.hotkey_event_at(true, press), expected);
            }
        }
    }

    #[test]
    fn tray_cancel_and_next_manual_recording_should_bypass_late_stop_window() {
        let shared = SharedAppState::default();
        shared.dispatch(&AppEvent::StartRecording);
        let stop = Instant::now();
        shared.dispatch_at(&AppEvent::SilenceTimeout, stop);
        assert_eq!(shared.dispatch(&AppEvent::Cancel), AppState::Idle);

        assert_eq!(press_hotkey(&shared), AppState::Recording);
        assert_eq!(shared.hotkey_event(false), None);
        assert_eq!(press_hotkey(&shared), AppState::Transcribing);
        assert_eq!(shared.hotkey_event(false), None);
        assert_eq!(
            shared.hotkey_event_at(true, stop + Duration::from_millis(100)),
            Some(AppEvent::Cancel)
        );
    }

    #[test]
    fn held_hotkey_should_ignore_repeats_across_timeout_and_idle() {
        for mode in [RecordingMode::PushToTalk, RecordingMode::Toggle] {
            let shared = SharedAppState::new(mode);
            assert_eq!(press_hotkey(&shared), AppState::Recording);
            shared.dispatch(&AppEvent::MaxDurationTimeout);
            assert_eq!(shared.hotkey_event(true), None);
            shared.dispatch(&AppEvent::TranscriptionDone);
            shared.dispatch(&AppEvent::EnhancementDone);
            assert_eq!(shared.dispatch(&AppEvent::PasteDone), AppState::Idle);
            assert_eq!(shared.hotkey_event(true), None);
            assert_eq!(shared.hotkey_event(false), None);
            assert_eq!(press_hotkey(&shared), AppState::Recording);
        }
    }

    #[test]
    fn push_to_talk_should_allow_a_new_press_to_cancel_after_timeout() {
        let shared = SharedAppState::new(RecordingMode::PushToTalk);
        press_hotkey(&shared);
        let stop = Instant::now();
        shared.dispatch_at(&AppEvent::MaxDurationTimeout, stop);
        assert_eq!(shared.hotkey_event(false), None);
        let command = shared
            .hotkey_event_at(true, stop + Duration::from_millis(966))
            .unwrap();
        assert_eq!(command, AppEvent::Cancel);
        assert_eq!(shared.dispatch(&command), AppState::Idle);
        assert_eq!(shared.hotkey_event(true), None);
        assert_eq!(shared.hotkey_event(false), None);
        assert_eq!(press_hotkey(&shared), AppState::Recording);
    }

    #[test]
    fn tray_recording_should_ignore_release_from_previous_push_to_talk() {
        let shared = SharedAppState::new(RecordingMode::PushToTalk);
        press_hotkey(&shared);
        shared.dispatch(&AppEvent::StopRecording);
        shared.dispatch(&AppEvent::Cancel);
        assert_eq!(
            shared.dispatch(&AppEvent::StartRecording),
            AppState::Recording
        );
        assert_eq!(shared.hotkey_event(true), None);
        assert_eq!(shared.hotkey_event(false), None);
        assert_eq!(shared.current_state(), AppState::Recording);

        // Новое удержание уже относится к записи, запущенной из трея.
        assert_eq!(shared.hotkey_event(true), None);
        let release = shared.hotkey_event(false).unwrap();
        assert_eq!(shared.dispatch(&release), AppState::Transcribing);
    }

    #[test]
    fn late_stop_should_not_cancel_processing_or_start_another_recording() {
        for mode in [RecordingMode::Toggle, RecordingMode::PushToTalk] {
            let shared = SharedAppState::new(mode);
            assert_eq!(
                shared.dispatch(&AppEvent::StartRecording),
                AppState::Recording
            );
            assert_eq!(
                shared.dispatch(&AppEvent::StartRecording),
                AppState::Recording
            );
            shared.dispatch(&AppEvent::MaxDurationTimeout);
            assert_eq!(
                shared.dispatch(&AppEvent::StopRecording),
                AppState::Transcribing
            );
            shared.dispatch(&AppEvent::Cancel);
            assert_eq!(shared.dispatch(&AppEvent::StopRecording), AppState::Idle);
        }
    }

    #[test]
    fn hotkey_should_remain_registered_until_release_even_after_the_time_limit() {
        let shared = SharedAppState::new(RecordingMode::PushToTalk);
        assert_eq!(press_hotkey(&shared), AppState::Recording);
        shared.dispatch(&AppEvent::MaxDurationTimeout);
        shared.dispatch(&AppEvent::Cancel);
        assert_eq!(shared.current_state(), AppState::Idle);
        assert!(shared.ensure_hotkey_change_allowed().is_err());
        assert_eq!(shared.hotkey_event(false), None);
        assert!(shared.ensure_hotkey_change_allowed().is_ok());
    }

    #[test]
    fn hotkey_changes_should_be_allowed_only_when_idle() {
        let shared = SharedAppState::default();
        assert!(shared.ensure_hotkey_change_allowed().is_ok());
        for event in [
            AppEvent::StartRecording,
            AppEvent::StopRecording,
            AppEvent::TranscriptionDone,
            AppEvent::EnhancementDone,
            AppEvent::Failed("test error".into()),
        ] {
            shared.dispatch(&event);
            let message = shared.ensure_hotkey_change_allowed().unwrap_err();
            assert!(message.contains("Try again after dictation finishes"));
        }
        shared.dispatch(&AppEvent::ErrorAcknowledged);
        assert!(shared.ensure_hotkey_change_allowed().is_ok());
    }

    #[test]
    fn shared_state_should_handle_cancel_during_processing() {
        // Given
        let shared = SharedAppState::default();
        shared.dispatch(&AppEvent::HotkeyPressed); // -> Recording
        shared.dispatch(&AppEvent::HotkeyPressed); // -> Transcribing

        // When
        let new = shared.dispatch(&AppEvent::Cancel);

        // Then
        assert_eq!(new, AppState::Idle);
    }

    #[test]
    fn shared_state_should_handle_error_and_recovery() {
        // Given
        let shared = SharedAppState::default();
        shared.dispatch(&AppEvent::HotkeyPressed); // -> Recording

        // When
        shared.dispatch(&AppEvent::Failed("mic disconnected".to_string()));
        assert_eq!(shared.current_state(), AppState::Error);

        let new = shared.dispatch(&AppEvent::ErrorAcknowledged);

        // Then
        assert_eq!(new, AppState::Idle);
    }
}
