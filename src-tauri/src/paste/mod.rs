#[cfg(windows)]
mod clipboard;
#[cfg(test)]
mod delivery_tests;
#[cfg(windows)]
mod focus;
#[cfg(windows)]
mod input;

use std::sync::Mutex;
#[cfg(any(windows, test))]
use std::time::{Duration, Instant};

#[cfg(any(windows, test))]
const FOCUS_GRACE_MS: u64 = 1000;
#[cfg(any(windows, test))]
const FOCUS_POLL_MS: u64 = 50;

// Короткие паузы для распространения обновления и чтения буфера редактором.
#[cfg(any(windows, test))]
const PRE_PASTE_DELAY_MS: u64 = 150;
#[cfg(any(windows, test))]
const RESTORE_DELAY_MS: u64 = 500;

#[derive(Debug, thiserror::Error)]
#[cfg(any(windows, test))]
pub enum PasteError {
    #[error("clipboard unavailable: {0}")]
    ClipboardUnavailable(String),
    #[error("clipboard write failed: {0}")]
    ClipboardWrite(String),
    #[error("input simulation failed: {0}")]
    InputSimulation(String),
}

#[cfg(any(windows, test))]
pub type Result<T> = std::result::Result<T, PasteError>;

/// До изменения буфера можно безопасно отказаться от автоматической вставки.
/// Внешняя ошибка означает, что восстановление уже потребовалось и не удалось.
#[cfg(any(windows, test))]
pub(super) type WriteOutcome<T> = Result<std::result::Result<T, FallbackReason>>;

#[cfg(any(windows, test))]
type FocusCheck = std::result::Result<(), FallbackReason>;

/// В журнал и окно передаём только категорию. Данные поля и буфера остаются у ОС.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum FallbackReason {
    #[cfg(not(windows))]
    ManualCopy,
    NoTarget,
    FocusTimeout,
    UnsupportedField,
    Password,
    FocusChanged,
    FocusUnavailable,
    ClipboardBusy,
    ClipboardFormat,
    ClipboardChanged,
    ClipboardUnavailable,
    RestoreFailed,
    InputFailed,
}

impl FallbackReason {
    pub(crate) fn message(self) -> &'static str {
        match self {
            #[cfg(not(windows))]
            Self::ManualCopy => "Copy the text and paste it into your editor.",
            Self::NoTarget => "No text field could be identified when recording started.",
            Self::FocusTimeout => "Windows took too long to confirm the text field.",
            Self::UnsupportedField => "Windows could not identify an editable text field.",
            Self::Password => "Automatic paste is disabled for password fields.",
            Self::FocusChanged => "The original text field no longer has focus.",
            Self::FocusUnavailable => "The original text field could not be verified.",
            Self::ClipboardBusy => "Another app is using the clipboard.",
            Self::ClipboardFormat => "The current clipboard format cannot be safely restored.",
            Self::ClipboardChanged => {
                "The clipboard changed or could not be verified before paste."
            }
            Self::ClipboardUnavailable => "The clipboard could not be prepared for paste.",
            Self::RestoreFailed => "The previous clipboard contents could not be restored.",
            Self::InputFailed => "Windows could not send the paste command.",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) enum PasteStatus {
    /// Команда отправлена. Подтверждения от редактора нет.
    Pasted,
    ClipboardOnly,
    ResultWindow(FallbackReason),
    Cancelled,
    RestoreFailed {
        needs_result: bool,
    },
}

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Preparing,
    Cancelled,
    Committed,
}

/// Отмена и начало ввода соревнуются за один переход. Блокировка
/// не удерживается во время работы с ОС, задержек или обновления трея.
#[derive(Default)]
pub(crate) struct DeliveryGate(Mutex<Phase>);

impl DeliveryGate {
    pub(crate) fn cancel(&self) {
        let mut state = self.0.lock().expect("delivery gate poisoned");
        if *state == Phase::Preparing {
            *state = Phase::Cancelled;
        }
    }

    pub(crate) fn can_cancel(&self) -> bool {
        *self.0.lock().expect("delivery gate poisoned") == Phase::Preparing
    }

    pub(crate) fn cancelled(&self) -> bool {
        *self.0.lock().expect("delivery gate poisoned") == Phase::Cancelled
    }

    // Необратимый этап может начаться с первого нажатия или показа Result.
    pub(crate) fn commit(&self) -> bool {
        let mut state = self.0.lock().expect("delivery gate poisoned");
        if *state == Phase::Cancelled {
            return false;
        }
        *state = Phase::Committed;
        true
    }
}

/// Снимок получателя на момент запуска. При отсутствии надёжного
/// адаптера на платформе показываем текст только в собственном окне.
pub(crate) struct Target {
    #[cfg(windows)]
    field: std::result::Result<focus::Target, FallbackReason>,
}

impl Target {
    pub(crate) fn capture() -> Self {
        #[cfg(windows)]
        let field = focus::Target::capture().inspect_err(|reason| {
            tracing::info!(?reason, "could not capture initial text field");
        });
        Self {
            #[cfg(windows)]
            field,
        }
    }
}

pub(crate) fn paste_text(
    text: &str,
    target: &Target,
    gate: &DeliveryGate,
    on_input: impl FnOnce(),
) -> PasteStatus {
    #[cfg(windows)]
    match &target.field {
        Ok(field) => deliver(text, field, gate, on_input),
        Err(reason) => fallback(gate, *reason),
    }
    #[cfg(not(windows))]
    {
        let _ = (text, target, on_input);
        fallback(gate, FallbackReason::ManualCopy)
    }
}

fn fallback(gate: &DeliveryGate, reason: FallbackReason) -> PasteStatus {
    if gate.cancelled() {
        PasteStatus::Cancelled
    } else {
        PasteStatus::ResultWindow(reason)
    }
}

#[cfg(any(windows, test))]
trait Desktop {
    type Lease;
    fn focused(&self) -> FocusCheck;
    fn write(
        &self,
        text: &str,
        can_write: impl FnOnce() -> FocusCheck,
    ) -> WriteOutcome<Self::Lease>;
    fn had_contents(&self, lease: &Self::Lease) -> bool;
    fn owns(&self, lease: &Self::Lease) -> bool;
    fn restore(&self, lease: &mut Self::Lease) -> Result<bool>;
    fn send(&self, begin: impl FnOnce() -> bool, still_safe: impl FnOnce() -> bool)
        -> Result<bool>;
    fn wait(&self, duration: Duration);
}

#[cfg(windows)]
impl Desktop for focus::Target {
    type Lease = clipboard::ClipboardLease;

    fn focused(&self) -> FocusCheck {
        self.is_current()
    }

    fn write(
        &self,
        text: &str,
        can_write: impl FnOnce() -> FocusCheck,
    ) -> WriteOutcome<Self::Lease> {
        Self::Lease::try_write(text, can_write)
    }

    fn had_contents(&self, lease: &Self::Lease) -> bool {
        lease.had_contents()
    }

    fn owns(&self, lease: &Self::Lease) -> bool {
        lease.is_current()
    }

    fn restore(&self, lease: &mut Self::Lease) -> Result<bool> {
        lease.restore()
    }

    fn send(
        &self,
        begin: impl FnOnce() -> bool,
        still_safe: impl FnOnce() -> bool,
    ) -> Result<bool> {
        input::simulate_paste(begin, still_safe)
    }

    fn wait(&self, duration: Duration) {
        std::thread::sleep(duration);
    }
}

#[cfg(any(windows, test))]
fn deliver(
    text: &str,
    desktop: &impl Desktop,
    gate: &DeliveryGate,
    on_input: impl FnOnce(),
) -> PasteStatus {
    // Возврат в то же поле возможен только до захвата буфера. Получатель
    // зафиксирован при старте и никогда не заменяется текущим полем.
    let deadline = Instant::now() + Duration::from_millis(FOCUS_GRACE_MS);
    let retries = FOCUS_GRACE_MS / FOCUS_POLL_MS;
    for attempt in 0..=retries {
        if gate.cancelled() {
            return PasteStatus::Cancelled;
        }
        match desktop.focused() {
            Ok(()) => break,
            Err(reason)
                if reason == FallbackReason::Password
                    || attempt == retries
                    || Instant::now() >= deadline =>
            {
                return fallback(gate, reason);
            }
            Err(_) => desktop.wait(Duration::from_millis(FOCUS_POLL_MS)),
        }
    }
    let can_write = || {
        desktop.focused()?;
        gate.can_cancel()
            .then_some(())
            .ok_or(FallbackReason::FocusChanged)
    };
    let mut lease = match desktop.write(text, can_write) {
        Ok(Ok(lease)) => lease,
        Ok(Err(reason)) => return fallback(gate, reason),
        Err(_) => return PasteStatus::RestoreFailed { needs_result: true },
    };

    desktop.wait(Duration::from_millis(PRE_PASTE_DELAY_MS));
    let refusal = std::cell::Cell::new(FallbackReason::InputFailed);
    let safe = || {
        if let Err(reason) = desktop.focused() {
            refusal.set(reason);
            return false;
        }
        if !desktop.owns(&lease) {
            refusal.set(FallbackReason::ClipboardChanged);
            return false;
        }
        true
    };
    let status = if gate.cancelled() {
        PasteStatus::Cancelled
    } else {
        let sent = desktop.send(
            || {
                if !safe() || !gate.commit() {
                    return false;
                }
                on_input();
                true
            },
            safe,
        );
        match sent {
            Ok(true) => {
                desktop.wait(Duration::from_millis(RESTORE_DELAY_MS));
                PasteStatus::Pasted
            }
            Ok(false) => fallback(gate, refusal.get()),
            // Ручной Ctrl+V не должен стоить пользователю предыдущей копии.
            Err(_) if !desktop.had_contents(&lease) && desktop.owns(&lease) && gate.commit() => {
                return PasteStatus::ClipboardOnly;
            }
            Err(_) => fallback(gate, FallbackReason::InputFailed),
        }
    };

    // Проверка версии и возврат старого содержимого выполняются за одно
    // открытие буфера. Новое копирование, включая ту же строку, приоритетно.
    if desktop.restore(&mut lease).is_err() {
        return PasteStatus::RestoreFailed {
            needs_result: matches!(status, PasteStatus::ResultWindow(_)),
        };
    }
    status
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_error_should_display_clipboard_unavailable() {
        // Given
        let error = PasteError::ClipboardUnavailable("access denied".to_string());

        // When
        let msg = error.to_string();

        // Then
        assert_eq!(msg, "clipboard unavailable: access denied");
    }

    #[test]
    fn paste_error_should_display_clipboard_write() {
        // Given
        let error = PasteError::ClipboardWrite("write failed".to_string());

        // When
        let msg = error.to_string();

        // Then
        assert_eq!(msg, "clipboard write failed: write failed");
    }

    #[test]
    fn paste_error_should_display_input_simulation() {
        // Given
        let error = PasteError::InputSimulation("enigo init failed".to_string());

        // When
        let msg = error.to_string();

        // Then
        assert_eq!(msg, "input simulation failed: enigo init failed");
    }

    #[test]
    fn paste_status_should_support_equality() {
        // Given / When / Then
        assert_eq!(PasteStatus::Pasted, PasteStatus::Pasted);
        assert_eq!(PasteStatus::ClipboardOnly, PasteStatus::ClipboardOnly);
        assert_ne!(
            PasteStatus::ResultWindow(FallbackReason::NoTarget),
            PasteStatus::ResultWindow(FallbackReason::Password)
        );
        assert_ne!(PasteStatus::Pasted, PasteStatus::ClipboardOnly);
    }

    #[test]
    fn paste_status_should_support_debug() {
        // Given / When
        let debug = format!("{:?}", PasteStatus::Pasted);

        // Then
        assert_eq!(debug, "Pasted");
    }

    #[test]
    fn paste_status_should_be_cloneable() {
        // Given
        let status = PasteStatus::ClipboardOnly;

        // When
        let cloned = status.clone();

        // Then
        assert_eq!(status, cloned);
    }

    #[test]
    fn pre_paste_delay_should_be_sufficient_for_clipboard_propagation() {
        // Guard-тест: PRE_PASTE_DELAY_MS >= 100ms - Windows должен успеть
        // распространить изменения clipboard до симуляции Ctrl+V.
        // Слишком малое значение -> случайные ошибки вставки (вставляется старое содержимое).
        const { assert!(PRE_PASTE_DELAY_MS >= 100) };
    }

    #[test]
    fn restore_delay_should_be_sufficient_for_target_app() {
        // Guard-тест: RESTORE_DELAY_MS >= 200ms - целевое приложение должно
        // успеть обработать Ctrl+V до того, как мы перезапишем clipboard.
        const { assert!(RESTORE_DELAY_MS >= 200) };
    }
}
