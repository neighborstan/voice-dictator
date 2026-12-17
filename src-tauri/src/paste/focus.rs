//! Проверка получателя без чтения содержимого поля и без смены фокуса.

use std::sync::mpsc::{sync_channel, Receiver, SyncSender};
use std::time::Duration;

use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationTextPattern2, UIA_ControlTypePropertyId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_HasKeyboardFocusPropertyId,
    UIA_IsEnabledPropertyId, UIA_IsPasswordPropertyId, UIA_ProcessIdPropertyId, UIA_TextPattern2Id,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetAncestor, GetForegroundWindow, GetGUIThreadInfo, GetWindowThreadProcessId, GA_ROOT,
    GUITHREADINFO, GUI_CARETBLINKING,
};

// Ограничиваем ожидание даже при зависании стороннего провайдера UI Automation.
const TIMEOUT_MS: u32 = 50;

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

    fn matches(
        self,
        mut read: impl FnMut() -> Option<Self>,
        same_field: impl FnOnce() -> Option<bool>,
    ) -> bool {
        read() == Some(self) && same_field() == Some(true) && read() == Some(self)
    }
}

#[derive(Clone)]
pub(super) struct Target {
    focus: Focus,
    checks: SyncSender<SyncSender<bool>>,
}

impl Target {
    pub(super) fn capture() -> Option<Self> {
        let focus = Focus::read()?;
        let (checks, requests) = sync_channel(1);
        std::thread::Builder::new()
            .name("dictation-focus".into())
            .spawn(move || {
                // SAFETY: отдельный поток без окон. Все COM-объекты освобождаются
                // внутри watch_field до парного CoUninitialize в том же потоке.
                if unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok() {
                    let _ = watch_field(focus.process, requests);
                    unsafe { CoUninitialize() };
                }
            })
            .ok()?;
        let target = Self { focus, checks };
        target.is_current().then_some(target)
    }

    pub(super) fn is_current(&self) -> bool {
        self.focus.matches(Focus::read, || {
            let (reply, result) = sync_channel(1);
            self.checks.try_send(reply).ok()?;
            result
                .recv_timeout(Duration::from_millis(TIMEOUT_MS.into()))
                .ok()
        })
    }
}

fn watch_field(process: u32, requests: Receiver<SyncSender<bool>>) -> Option<()> {
    // SAFETY: MTA и все интерфейсы UIA живут только в этом потоке. Снаружи
    // передаётся только ответ сравнения. Последний Target закрывает канал.
    unsafe {
        let automation: IUIAutomation2 =
            CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER).ok()?;
        automation.SetConnectionTimeout(TIMEOUT_MS).ok()?;
        automation.SetTransactionTimeout(TIMEOUT_MS).ok()?;
        let cache = automation.CreateCacheRequest().ok()?;
        for property in [
            UIA_ProcessIdPropertyId,
            UIA_ControlTypePropertyId,
            UIA_HasKeyboardFocusPropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsPasswordPropertyId,
        ] {
            cache.AddProperty(property).ok()?;
        }
        let focused = || {
            let field = automation.GetFocusedElementBuildCache(&cache).ok()?;
            if field.CachedProcessId().ok()? as u32 != process
                || !field.CachedHasKeyboardFocus().ok()?.as_bool()
                || !field.CachedIsEnabled().ok()?.as_bool()
                || field.CachedIsPassword().ok()?.as_bool()
            {
                return None;
            }
            let kind = field.CachedControlType().ok()?;
            if kind == UIA_DocumentControlTypeId {
                // Документ может быть и обычной страницей. Требуем активную каретку.
                let text = field
                    .GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id)
                    .ok()?;
                let mut active = Default::default();
                text.GetCaretRange(&mut active).ok()?;
                if !active.as_bool() {
                    return None;
                }
            } else if kind != UIA_EditControlTypeId {
                return None;
            }
            Some(field)
        };
        let original = focused()?;
        for reply in requests {
            let current = focused()?;
            // CompareElements сравнивает RuntimeId, в том числе у полей с общим HWND.
            let same = automation
                .CompareElements(&original, &current)
                .ok()?
                .as_bool()
                && original.CurrentHasKeyboardFocus().ok()?.as_bool();
            reply.send(same).ok()?;
            if !same {
                break;
            }
        }
    }
    Some(())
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
        assert!(INITIAL.matches(|| Some(INITIAL), || Some(true)));
        assert!(!INITIAL.matches(|| Some(INITIAL), || Some(false)));
        assert!(!INITIAL.matches(|| Some(INITIAL), || None));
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
            assert!(!INITIAL.matches(|| snapshots.next().unwrap(), || Some(true)));
        }
    }
}
