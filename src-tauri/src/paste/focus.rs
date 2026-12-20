//! Проверка получателя без чтения содержимого поля и без смены фокуса.

use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender, TrySendError};
use std::time::Duration;

use super::FallbackReason;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationTextPattern2, UIA_ControlTypePropertyId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_HasKeyboardFocusPropertyId,
    UIA_IsEnabledPropertyId, UIA_IsPasswordPropertyId, UIA_ProcessIdPropertyId, UIA_TextPattern2Id,
    UIA_CONTROLTYPE_ID, UIA_E_NOTSUPPORTED, UIA_E_TIMEOUT,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GA_ROOT,
    GUITHREADINFO, GUI_CARETBLINKING,
};

// Первый запрос включает запуск потока, COM и подключение к редактору.
// Микрофон не должен ждать дольше этого срока. При работе с буфером и
// нажатом Ctrl ограничиваем ожидание отдельно.
const CAPTURE_TIMEOUT_MS: u32 = 180;
const CHECK_TIMEOUT_MS: u32 = 50;

type Check = Result<(), FallbackReason>;
type Reply = SyncSender<Check>;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Focus {
    window: usize,
    control: usize,
    process: u32,
    thread: u32,
}

impl Focus {
    fn read() -> Option<Self> {
        let mut info = GUITHREADINFO {
            cbSize: size_of::<GUITHREADINFO>() as u32,
            ..Default::default()
        };
        let mut process = 0;
        // SAFETY: указатели ведут в локальные переменные. HWND используются только
        // при опросе Windows, для дальнейшего сравнения сохраняем их числовые значения.
        unsafe {
            let window = GetForegroundWindow();
            GetGUIThreadInfo(0, &mut info).ok()?;
            if window.is_invalid()
                || info.hwndActive != window
                || info.hwndFocus.is_invalid()
                || GetAncestor(info.hwndFocus, GA_ROOT) != window
                || info.flags.0 & !GUI_CARETBLINKING.0 != 0
            {
                return None;
            }
            let thread = GetWindowThreadProcessId(info.hwndFocus, Some(&mut process));
            if thread == 0 || process == 0 || process == std::process::id() {
                return None;
            }
            Some(Self {
                window: window.0 as usize,
                control: info.hwndFocus.0 as usize,
                process,
                thread,
            })
        }
    }

    fn verify(
        self,
        mut read: impl FnMut() -> Option<Self>,
        same_field: impl FnOnce() -> Check,
    ) -> Check {
        let mut check_window = || match read() {
            Some(current) if current == self => Ok(()),
            Some(_) => Err(FallbackReason::FocusChanged),
            None => Err(FallbackReason::FocusUnavailable),
        };
        check_window()?;
        same_field()?;
        check_window()
    }
}

#[derive(Clone)]
pub(super) struct Target {
    focus: Focus,
    checks: SyncSender<Reply>,
}

impl Target {
    pub(super) fn capture() -> Result<Self, FallbackReason> {
        let focus = Focus::read().ok_or(FallbackReason::NoTarget)?;
        let (checks, requests) = sync_channel(1);
        std::thread::Builder::new()
            .name("dictation-focus".into())
            .spawn(move || {
                // SAFETY: отдельный поток без окон. Все COM-объекты освобождаются
                // внутри answer_checks до парного CoUninitialize в том же потоке.
                if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok() {
                    answer_checks(requests, bind_field(focus.process));
                    unsafe { CoUninitialize() };
                }
            })
            .map_err(|_| FallbackReason::FocusUnavailable)?;
        let target = Self { focus, checks };
        target.verify(CAPTURE_TIMEOUT_MS)?;
        Ok(target)
    }

    pub(super) fn is_current(&self) -> Check {
        self.verify(CHECK_TIMEOUT_MS)
    }

    fn verify(&self, timeout_ms: u32) -> Check {
        self.focus.verify(Focus::read, || {
            // Отдельный ответ для каждой попытки. Позднее подтверждение
            // предыдущей проверки не может разрешить отправку клавиш.
            let (reply, result) = sync_channel(1);
            self.checks.try_send(reply).map_err(|err| match err {
                TrySendError::Full(_) => FallbackReason::FocusTimeout,
                TrySendError::Disconnected(_) => FallbackReason::FocusUnavailable,
            })?;
            result
                .recv_timeout(Duration::from_millis(timeout_ms.into()))
                .map_err(|err| match err {
                    RecvTimeoutError::Timeout => FallbackReason::FocusTimeout,
                    RecvTimeoutError::Disconnected => FallbackReason::FocusUnavailable,
                })?
        })
    }
}

fn answer_checks(
    requests: Receiver<Reply>,
    mut bound: Result<impl FnMut() -> Check, FallbackReason>,
) {
    // Привязка однократная. Даже после смены поля или истечения срока
    // ожидания следующая проверка сравнит получателя с исходным полем.
    for reply in requests {
        let result = match &mut bound {
            Ok(check) => check(),
            Err(reason) => Err(*reason),
        };
        let _ = reply.send(result);
    }
}

fn automation_error(error: windows::core::Error) -> FallbackReason {
    match error.code().0 as u32 {
        UIA_E_TIMEOUT => FallbackReason::FocusTimeout,
        UIA_E_NOTSUPPORTED => FallbackReason::UnsupportedField,
        _ => FallbackReason::FocusUnavailable,
    }
}

fn check_control(
    kind: UIA_CONTROLTYPE_ID,
    password: bool,
    active_caret: impl FnOnce() -> Result<bool, FallbackReason>,
) -> Check {
    if password {
        return Err(FallbackReason::Password);
    }
    // Document может быть и обычной страницей. Требуем активную каретку.
    if kind == UIA_EditControlTypeId || (kind == UIA_DocumentControlTypeId && active_caret()?) {
        return Ok(());
    }
    Err(FallbackReason::UnsupportedField)
}

fn bind_field(process: u32) -> Result<impl Fn() -> Check, FallbackReason> {
    // SAFETY: MTA и все интерфейсы UIA живут только в этом потоке. Снаружи
    // передаётся только ответ сравнения. Последний Target закрывает канал.
    unsafe {
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)
                .map_err(automation_error)?;
        automation
            .SetConnectionTimeout(CAPTURE_TIMEOUT_MS)
            .map_err(automation_error)?;
        automation
            .SetTransactionTimeout(CAPTURE_TIMEOUT_MS)
            .map_err(automation_error)?;
        let cache = automation.CreateCacheRequest().map_err(automation_error)?;
        for property in [
            UIA_ProcessIdPropertyId,
            UIA_ControlTypePropertyId,
            UIA_HasKeyboardFocusPropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsPasswordPropertyId,
        ] {
            cache.AddProperty(property).map_err(automation_error)?;
        }
        let focused = move |automation: &IUIAutomation2| {
            let field = automation
                .GetFocusedElementBuildCache(&cache)
                .map_err(automation_error)?;
            if field.CachedProcessId().map_err(automation_error)? as u32 != process
                || !field
                    .CachedHasKeyboardFocus()
                    .map_err(automation_error)?
                    .as_bool()
            {
                return Err(FallbackReason::FocusChanged);
            }
            if !field.CachedIsEnabled().map_err(automation_error)?.as_bool() {
                return Err(FallbackReason::UnsupportedField);
            }
            let kind = field.CachedControlType().map_err(automation_error)?;
            let password = field
                .CachedIsPassword()
                .map_err(automation_error)?
                .as_bool();
            check_control(kind, password, || {
                let text = field
                    .GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id)
                    .map_err(automation_error)?;
                let mut active = Default::default();
                text.GetCaretRange(&mut active).map_err(automation_error)?;
                Ok(active.as_bool())
            })?;
            Ok(field)
        };
        let original = focused(&automation)?;
        Ok(move || {
            let current = focused(&automation)?;
            // CompareElements сравнивает RuntimeId, в том числе у полей с общим HWND.
            if !automation
                .CompareElements(&original, &current)
                .map_err(automation_error)?
                .as_bool()
                || !original
                    .CurrentHasKeyboardFocus()
                    .map_err(automation_error)?
                    .as_bool()
            {
                return Err(FallbackReason::FocusChanged);
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INITIAL: Focus = Focus {
        window: 10,
        control: 11,
        process: 12,
        thread: 13,
    };

    #[test]
    fn focus_should_require_same_field_even_with_shared_window_handle() {
        assert_eq!(INITIAL.verify(|| Some(INITIAL), || Ok(())), Ok(()));
        for reason in [FallbackReason::FocusChanged, FallbackReason::FocusTimeout] {
            assert_eq!(
                INITIAL.verify(|| Some(INITIAL), || Err(reason)),
                Err(reason)
            );
        }
    }

    #[test]
    fn focus_should_reject_changes_during_automation_query() {
        for after in [
            None,
            Some(Focus {
                window: 20,
                ..INITIAL
            }),
            Some(Focus {
                control: 21,
                ..INITIAL
            }),
            Some(Focus {
                process: 22,
                ..INITIAL
            }),
            Some(Focus {
                thread: 23,
                ..INITIAL
            }),
        ] {
            let mut snapshots = [Some(INITIAL), after].into_iter();
            assert_eq!(
                INITIAL.verify(|| snapshots.next().unwrap(), || Ok(())),
                Err(if after.is_some() {
                    FallbackReason::FocusChanged
                } else {
                    FallbackReason::FocusUnavailable
                })
            );
        }
    }

    #[test]
    fn a_late_reply_and_another_field_do_not_disable_checks_of_the_original() {
        let (send, requests) = sync_channel(4);
        let (late, receiver) = sync_channel(1);
        send.send(late).unwrap();
        drop(receiver);
        let replies = [(); 3].map(|_| {
            let (reply, result) = sync_channel(1);
            send.send(reply).unwrap();
            result
        });
        drop(send);

        let mut fields = [Some(1), Some(2), None, Some(1)].into_iter();
        answer_checks(
            requests,
            Ok(|| match fields.next().unwrap() {
                Some(1) => Ok(()),
                Some(_) => Err(FallbackReason::FocusChanged),
                None => Err(FallbackReason::FocusUnavailable),
            }),
        );
        assert_eq!(
            replies.map(|reply| reply.try_recv().unwrap()),
            [
                Err(FallbackReason::FocusChanged),
                Err(FallbackReason::FocusUnavailable),
                Ok(()),
            ]
        );
    }

    #[test]
    fn only_a_non_password_edit_or_document_with_active_caret_is_eligible() {
        assert_eq!(
            check_control(UIA_EditControlTypeId, false, || unreachable!()),
            Ok(())
        );
        for kind in [UIA_EditControlTypeId, UIA_DocumentControlTypeId] {
            assert_eq!(
                check_control(kind, true, || unreachable!()),
                Err(FallbackReason::Password)
            );
        }
        assert_eq!(
            check_control(UIA_DocumentControlTypeId, false, || Ok(true)),
            Ok(())
        );
        assert_eq!(
            check_control(UIA_DocumentControlTypeId, false, || Ok(false)),
            Err(FallbackReason::UnsupportedField)
        );
        assert_eq!(
            check_control(UIA_DocumentControlTypeId, false, || Err(
                FallbackReason::FocusTimeout
            )),
            Err(FallbackReason::FocusTimeout)
        );
    }
}
