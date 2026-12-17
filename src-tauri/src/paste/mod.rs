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
use std::time::Duration;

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

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) enum PasteStatus {
    /// Команда отправлена. Подтверждения от редактора нет.
    Pasted,
    ClipboardOnly,
    ResultWindow,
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
    field: Option<focus::Target>,
}

impl Target {
    pub(crate) fn capture() -> Self {
        Self {
            #[cfg(windows)]
            field: focus::Target::capture(),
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
    if let Some(field) = &target.field {
        return deliver(text, field, gate, on_input);
    }
    #[cfg(not(windows))]
    let _ = (text, target, on_input);
    fallback(gate)
}

fn fallback(gate: &DeliveryGate) -> PasteStatus {
    if gate.cancelled() {
        PasteStatus::Cancelled
    } else {
        PasteStatus::ResultWindow
    }
}

#[cfg(any(windows, test))]
trait Desktop {
    type Lease;
    fn focused(&self) -> bool;
    fn write(&self, text: &str, can_write: impl FnOnce() -> bool) -> Result<Option<Self::Lease>>;
    fn owns(&self, lease: &Self::Lease) -> bool;
    fn restore(&self, lease: &mut Self::Lease) -> Result<bool>;
    fn send(&self, begin: impl FnOnce() -> bool, still_safe: impl FnOnce() -> bool)
        -> Result<bool>;
    fn wait(&self, duration: Duration);
}

#[cfg(windows)]
impl Desktop for focus::Target {
    type Lease = clipboard::ClipboardLease;

    fn focused(&self) -> bool {
        self.is_current()
    }

    fn write(&self, text: &str, can_write: impl FnOnce() -> bool) -> Result<Option<Self::Lease>> {
        Self::Lease::try_write(text, can_write)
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
    if !gate.can_cancel() || !desktop.focused() {
        return fallback(gate);
    }
    let mut lease = match desktop.write(text, || desktop.focused() && gate.can_cancel()) {
        Ok(Some(lease)) => lease,
        Ok(None) => return fallback(gate),
        Err(_) => return PasteStatus::RestoreFailed { needs_result: true },
    };

    desktop.wait(Duration::from_millis(PRE_PASTE_DELAY_MS));
    let safe = || desktop.focused() && desktop.owns(&lease);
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
            Ok(false) => fallback(gate),
            // При отказе имитации текст доступен для ручной вставки, только
            // если пользователь не успел скопировать что-то другое.
            Err(_) if desktop.owns(&lease) && gate.commit() => return PasteStatus::ClipboardOnly,
            Err(_) => fallback(gate),
        }
    };

    // Проверка версии и возврат старого содержимого выполняются за одно
    // открытие буфера. Новое копирование, включая ту же строку, приоритетно.
    if desktop.restore(&mut lease).is_err() {
        return PasteStatus::RestoreFailed {
            needs_result: status == PasteStatus::ResultWindow,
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
        assert_eq!(PasteStatus::ResultWindow, PasteStatus::ResultWindow);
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
