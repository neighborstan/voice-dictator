//! Признаки поля в UI Automation. Значение поля и заголовки не запрашиваем.

use super::{automation_error, FallbackReason, FieldKind, Focus, FocusCheck};
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{
    IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement, IUIAutomationTextPattern,
    IUIAutomationTextPattern2, IUIAutomationValuePattern, UIA_AutomationIdPropertyId,
    UIA_ClassNamePropertyId, UIA_ComboBoxControlTypeId, UIA_ControlTypePropertyId,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_HasKeyboardFocusPropertyId,
    UIA_IsEnabledPropertyId, UIA_IsOffscreenPropertyId, UIA_IsPasswordPropertyId,
    UIA_ProcessIdPropertyId, UIA_TextControlTypeId, UIA_TextPattern2Id, UIA_TextPatternId,
    UIA_ValueIsReadOnlyPropertyId, UIA_ValuePatternId, UIA_WindowControlTypeId, UIA_CONTROLTYPE_ID,
};
use windows::Win32::UI::WindowsAndMessaging::GetClassNameW;

#[cfg(test)]
mod tests;

const CONSOLE: &str = "ConsoleWindowClass";
const WINDOWS_TERMINAL: &str = "CASCADIA_HOSTING_WINDOW_CLASS";

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Identity {
    pub(super) kind: FieldKind,
    provider: u32,
}

pub(super) fn window_class(focus: Focus) -> FocusCheck<String> {
    let mut name = [0; 256];
    // SAFETY: HWND используется только для запроса класса исходного окна.
    let len = unsafe { GetClassNameW(HWND(focus.window as *mut _), &mut name) };
    if len == 0 {
        return Err(FallbackReason::FocusUnavailable);
    }
    Ok(String::from_utf16_lossy(&name[..len as usize]))
}

pub(super) fn cache_request(
    automation: &IUIAutomation2,
) -> windows::core::Result<IUIAutomationCacheRequest> {
    // SAFETY: все запросы выполняются в потоке, владеющем объектом UIA.
    unsafe {
        let cache = automation.CreateCacheRequest()?;
        for property in [
            UIA_ProcessIdPropertyId,
            UIA_ControlTypePropertyId,
            UIA_HasKeyboardFocusPropertyId,
            UIA_IsEnabledPropertyId,
            UIA_IsPasswordPropertyId,
            UIA_IsOffscreenPropertyId,
            UIA_ClassNamePropertyId,
            UIA_AutomationIdPropertyId,
            UIA_ValueIsReadOnlyPropertyId,
        ] {
            cache.AddProperty(property)?;
        }
        cache.AddPattern(UIA_ValuePatternId)?;
        cache.AddPattern(UIA_TextPatternId)?;
        Ok(cache)
    }
}

struct Control<'a> {
    role: UIA_CONTROLTYPE_ID,
    class: &'a str,
    id: &'a str,
    has_text: bool,
    writable: Option<bool>,
    offscreen: bool,
}

impl Control<'_> {
    fn classify(
        &self,
        host: &str,
        same_process: bool,
        console_parent: impl FnOnce() -> FocusCheck<bool>,
        active_caret: impl FnOnce() -> FocusCheck<bool>,
    ) -> FocusCheck<FieldKind> {
        // У классической консоли HWND может принадлежать клиенту, а UIA – conhost.
        // Исключение действует только для текстовой области именно этого HWND.
        if host == CONSOLE && self.role == UIA_DocumentControlTypeId {
            return if self.id == "Text Area"
                && self.has_text
                && !self.offscreen
                && console_parent()?
            {
                Ok(FieldKind::Terminal)
            } else {
                Err(FallbackReason::UnsupportedField)
            };
        }
        if !same_process {
            return Err(FallbackReason::FocusChanged);
        }
        if host == WINDOWS_TERMINAL && self.class == "TermControl" {
            return if self.role == UIA_TextControlTypeId && self.has_text && !self.offscreen {
                Ok(FieldKind::Terminal)
            } else {
                Err(FallbackReason::UnsupportedField)
            };
        }

        // У списка без свободного ввода тоже бывает доступный для записи Value.
        // У редактируемого поиска браузер дополнительно предоставляет Text.
        let editable = if self.role == UIA_ComboBoxControlTypeId {
            self.writable == Some(true) && self.has_text
        } else {
            self.writable != Some(false)
                && (self.role == UIA_EditControlTypeId
                    || (self.role == UIA_DocumentControlTypeId && active_caret()?))
        };
        if !editable {
            return Err(FallbackReason::UnsupportedField);
        }
        // У встроенного xterm.js поле ввода выглядит как обычный HTML-редактор.
        // CSS-класс только ограничивает ввод, сам по себе он ничего не разрешает.
        if self
            .class
            .split_ascii_whitespace()
            .any(|name| name == "xterm-helper-textarea")
        {
            Ok(FieldKind::Terminal)
        } else {
            Ok(FieldKind::Editor)
        }
    }
}

fn check_access(password: bool, enabled: bool, focused: bool) -> FocusCheck {
    if password {
        Err(FallbackReason::Password)
    } else if !enabled {
        Err(FallbackReason::UnsupportedField)
    } else if !focused {
        Err(FallbackReason::FocusChanged)
    } else {
        Ok(())
    }
}

pub(super) fn identify(
    automation: &IUIAutomation2,
    focus: Focus,
    host: &str,
    field: &IUIAutomationElement,
) -> FocusCheck<Identity> {
    // SAFETY: поле и кэш созданы в этой же MTA, указатели не покидают поток.
    unsafe {
        let provider = field.CachedProcessId().map_err(automation_error)? as u32;
        check_access(
            field
                .CachedIsPassword()
                .map_err(automation_error)?
                .as_bool(),
            field.CachedIsEnabled().map_err(automation_error)?.as_bool(),
            provider != 0
                && field
                    .CachedHasKeyboardFocus()
                    .map_err(automation_error)?
                    .as_bool(),
        )?;
        let writable =
            match field.GetCachedPatternAs::<IUIAutomationValuePattern>(UIA_ValuePatternId) {
                Ok(value) => Some(
                    !value
                        .CachedIsReadOnly()
                        .map_err(automation_error)?
                        .as_bool(),
                ),
                // UIA возвращает S_OK и пустой указатель при отсутствии шаблона.
                Err(error) if error.code().is_ok() => None,
                Err(error) => return Err(automation_error(error)),
            };
        let control = Control {
            role: field.CachedControlType().map_err(automation_error)?,
            class: &field
                .CachedClassName()
                .map_err(automation_error)?
                .to_string(),
            id: &field
                .CachedAutomationId()
                .map_err(automation_error)?
                .to_string(),
            has_text: field
                .GetCachedPatternAs::<IUIAutomationTextPattern>(UIA_TextPatternId)
                .is_ok(),
            writable,
            offscreen: field
                .CachedIsOffscreen()
                .map_err(automation_error)?
                .as_bool(),
        };
        let kind = control.classify(
            host,
            provider == focus.process,
            || {
                let parent = automation
                    .RawViewWalker()
                    .and_then(|walker| walker.GetParentElement(field))
                    .map_err(automation_error)?;
                Ok(parent
                    .CurrentNativeWindowHandle()
                    .map_err(automation_error)?
                    .0 as usize
                    == focus.window
                    && parent.CurrentControlType().map_err(automation_error)?
                        == UIA_WindowControlTypeId
                    && parent.CurrentAutomationId().map_err(automation_error)? == "Console Window")
            },
            || {
                let text = field
                    .GetCurrentPatternAs::<IUIAutomationTextPattern2>(UIA_TextPattern2Id)
                    .map_err(automation_error)?;
                let mut active = Default::default();
                text.GetCaretRange(&mut active).map_err(automation_error)?;
                Ok(active.as_bool())
            },
        )?;
        Ok(Identity { kind, provider })
    }
}
