#[cfg(windows)]
mod clipboard;
#[cfg(test)]
mod delivery_tests;
#[cfg(windows)]
mod focus;
#[cfg(windows)]
mod input;

#[cfg(any(windows, test))]
use std::borrow::Cow;
use std::sync::Mutex;
#[cfg(any(windows, test))]
use std::time::{Duration, Instant};

#[cfg(any(windows, test))]
const FOCUS_GRACE_MS: u64 = 1000;
#[cfg(any(windows, test))]
const FOCUS_POLL_MS: u64 = 50;

// Пауза между публикацией текста и отправкой сочетания вставки.
#[cfg(any(windows, test))]
const PRE_PASTE_DELAY_MS: u64 = 150;

#[derive(Debug, thiserror::Error)]
#[cfg(any(windows, test))]
pub enum PasteError {
    #[error("input simulation failed: {0}")]
    InputSimulation(String),
}

#[cfg(any(windows, test))]
pub type Result<T> = std::result::Result<T, PasteError>;

#[cfg(any(windows, test))]
type WriteOutcome<T> = std::result::Result<T, FallbackReason>;

#[cfg(any(windows, test))]
type FocusCheck<T = ()> = std::result::Result<T, FallbackReason>;

#[cfg(any(windows, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FieldKind {
    Editor,
    Terminal,
}

#[cfg(any(windows, test))]
impl FieldKind {
    fn prepare_text(self, text: &str) -> FocusCheck<Cow<'_, str>> {
        const BREAKS: [char; 5] = ['\r', '\n', '\u{85}', '\u{2028}', '\u{2029}'];
        if self == Self::Editor {
            return Ok(Cow::Borrowed(text));
        }
        // Проверяем до trim, иначе табуляция в отступе останется незамеченной.
        if text.chars().any(|c| c.is_control() && !BREAKS.contains(&c)) {
            return Err(FallbackReason::TerminalReview);
        }
        if !text.contains(BREAKS) {
            return Ok(Cow::Borrowed(text));
        }
        let lines: Vec<_> = text
            .split(BREAKS)
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .collect();
        Ok(Cow::Owned(lines.join(" ")))
    }
}

/// В журнал и окно передаём только категорию. Данные поля и буфера остаются у ОС.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum FallbackReason {
    #[cfg(not(windows))]
    ManualCopy,
    NoTarget,
    FocusTimeout,
    UnsupportedField,
    Password,
    TerminalReview,
    FocusChanged,
    FocusUnavailable,
    ClipboardBusy,
    ClipboardChanged,
    ClipboardUnavailable,
    InputFailed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(any(windows, test)), allow(dead_code))]
pub(crate) enum PasteStatus {
    /// Команда отправлена. Подтверждения от редактора нет.
    Pasted,
    ClipboardOnly,
    ResultWindow(FallbackReason),
    Cancelled,
}

#[derive(Default, PartialEq, Eq)]
enum Phase {
    #[default]
    Preparing,
    Cancelled,
    Committed,
}

/// Отмена и начало замены буфера соревнуются за один переход. Блокировка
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

    // Необратимый этап начинается с замены буфера или показа Result.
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
    on_commit: impl FnOnce(),
) -> PasteStatus {
    #[cfg(windows)]
    match &target.field {
        Ok(field) => deliver(text, field, gate, on_commit),
        Err(reason) => fallback(gate, *reason),
    }
    #[cfg(not(windows))]
    {
        let _ = (text, target, on_commit);
        fallback(gate, FallbackReason::ManualCopy)
    }
}

fn fallback(gate: &DeliveryGate, reason: FallbackReason) -> PasteStatus {
    if gate.cancelled() {
        PasteStatus::Cancelled
    } else {
        tracing::info!(?reason, "manual paste required");
        PasteStatus::ResultWindow(reason)
    }
}

#[cfg(any(windows, test))]
trait Desktop {
    type Lease;
    fn focused(&self) -> FocusCheck<FieldKind>;
    fn write(
        &self,
        text: &str,
        begin_write: impl FnOnce() -> FocusCheck,
    ) -> WriteOutcome<Self::Lease>;
    fn owns(&self, lease: &Self::Lease) -> bool;
    fn send(&self, still_safe: impl Fn() -> bool) -> Result<bool>;
    fn wait(&self, duration: Duration);
}

#[cfg(windows)]
impl Desktop for focus::Target {
    type Lease = clipboard::ClipboardLease;

    fn focused(&self) -> FocusCheck<FieldKind> {
        self.is_current()
    }

    fn write(
        &self,
        text: &str,
        begin_write: impl FnOnce() -> FocusCheck,
    ) -> WriteOutcome<Self::Lease> {
        Self::Lease::try_write(text, begin_write)
    }

    fn owns(&self, lease: &Self::Lease) -> bool {
        lease.is_current()
    }

    fn send(&self, still_safe: impl Fn() -> bool) -> Result<bool> {
        input::simulate_paste(still_safe)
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
    on_commit: impl FnOnce(),
) -> PasteStatus {
    // Возврат в то же поле возможен только до захвата буфера. Получатель
    // зафиксирован при старте и никогда не заменяется текущим полем.
    let deadline = Instant::now() + Duration::from_millis(FOCUS_GRACE_MS);
    let mut retries = FOCUS_GRACE_MS / FOCUS_POLL_MS;
    let kind = loop {
        if gate.cancelled() {
            return PasteStatus::Cancelled;
        }
        match desktop.focused() {
            Ok(kind) => break kind,
            Err(reason)
                if reason == FallbackReason::Password
                    || retries == 0
                    || Instant::now() >= deadline =>
            {
                return fallback(gate, reason);
            }
            Err(_) => {
                retries -= 1;
                desktop.wait(Duration::from_millis(FOCUS_POLL_MS));
            }
        }
    };
    let prepared = match kind.prepare_text(text) {
        Ok(value) => value,
        Err(reason) => return fallback(gate, reason),
    };
    let begin_write = || {
        desktop.focused()?;
        // После очистки вернуть предыдущее содержимое уже нельзя.
        gate.commit()
            .then_some(())
            .ok_or(FallbackReason::FocusChanged)
    };
    let lease = match desktop.write(&prepared, begin_write) {
        Ok(lease) => lease,
        Err(reason) => return fallback(gate, reason),
    };
    // Уведомляем интерфейс только после закрытия буфера.
    on_commit();
    desktop.wait(Duration::from_millis(PRE_PASTE_DELAY_MS));

    let refusal = std::cell::Cell::new(FallbackReason::InputFailed);
    let still_safe = || {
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
    match desktop.send(still_safe) {
        Ok(true) => PasteStatus::Pasted,
        Ok(false) => fallback(gate, refusal.get()),
        // Предлагать Ctrl+V можно, только пока там полный исходный текст.
        // Если для терминала убрали абзацы, оставляем обе версии в Result.
        Err(_) if prepared.as_ref() == text && desktop.owns(&lease) => PasteStatus::ClipboardOnly,
        Err(_) => fallback(gate, FallbackReason::InputFailed),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
