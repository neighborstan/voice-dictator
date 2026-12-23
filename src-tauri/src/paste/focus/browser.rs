//! При первом запросе к Chromium фокус может ещё принадлежать контейнеру
//! страницы. Ищем только элемент с клавиатурным фокусом в исходном окне.

use super::{automation_error, FallbackReason, Focus, FocusCheck};
use std::time::Duration;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::Accessibility::{
    IUIAutomation2, IUIAutomationCacheRequest, IUIAutomationElement, TreeScope_Descendants,
    UIA_DocumentControlTypeId, UIA_HasKeyboardFocusPropertyId, UIA_PaneControlTypeId,
    UIA_WindowControlTypeId,
};

fn container(field: &IUIAutomationElement) -> FocusCheck<bool> {
    // У обычного редактора с ролью Document сохраняем проверку каретки.
    // SAFETY: читаются только свойства из кэша текущего запроса.
    unsafe {
        let role = field.CachedControlType().map_err(automation_error)?;
        Ok(role == UIA_PaneControlTypeId
            || role == UIA_WindowControlTypeId
            || (role == UIA_DocumentControlTypeId
                && field.CachedAutomationId().map_err(automation_error)? == "RootWebArea"))
    }
}

// Повторы возможны только до первой привязки и входят в общий лимит capture.
// Отказ в доступе, другое окно или неоднозначный фокус сразу прекращают поиск.
pub(super) fn initial_field<T>(
    mut read: impl FnMut() -> FocusCheck<Option<T>>,
    mut same_window: impl FnMut() -> bool,
    mut wait: impl FnMut(Duration),
) -> FocusCheck<T> {
    for attempt in 0..=4 {
        if attempt != 0 {
            wait(Duration::from_millis(15));
            if !same_window() {
                return Err(FallbackReason::FocusChanged);
            }
        }
        if let Some(field) = read()? {
            if attempt != 0 {
                tracing::info!(attempt, "initial field became available");
            }
            return Ok(field);
        }
    }
    tracing::info!("browser did not report a focused field");
    Err(FallbackReason::FocusUnavailable)
}

pub(super) fn focused(
    automation: &IUIAutomation2,
    focus: Focus,
    cache: &IUIAutomationCacheRequest,
) -> FocusCheck<Option<IUIAutomationElement>> {
    // SAFETY: запросы и полученные элементы принадлежат одному потоку UIA.
    unsafe {
        let field = match automation.GetFocusedElementBuildCache(cache) {
            Ok(field) => field,
            // При отсутствии узла UIA может вернуть успех с пустым указателем.
            Err(error) if error.code().is_ok() => return in_window(automation, focus, cache),
            Err(error) => return Err(automation_error(error)),
        };
        if field.CachedProcessId().map_err(automation_error)? as u32 != focus.process {
            tracing::info!("focus check rejected: browser process mismatch");
            return Err(FallbackReason::FocusChanged);
        }
        if field
            .CachedIsPassword()
            .map_err(automation_error)?
            .as_bool()
        {
            return Err(FallbackReason::Password);
        }
        if !field.CachedIsEnabled().map_err(automation_error)?.as_bool() {
            return Err(FallbackReason::UnsupportedField);
        }
        let is_container = container(&field)?;
        if !is_container
            && field
                .CachedHasKeyboardFocus()
                .map_err(automation_error)?
                .as_bool()
        {
            return Ok(Some(field));
        }

        // В новой вкладке общий запрос иногда возвращает RootWebArea,
        // хотя в дереве окна уже появился активный поиск.
        let candidate = in_window(automation, focus, cache)?;
        if is_container {
            return Ok(candidate);
        }
        // Если общий запрос уже указал конкретный элемент, не выбираем
        // другой даже в пределах одного окна и при следующей попытке.
        let current = candidate.ok_or(FallbackReason::FocusChanged)?;
        if !automation
            .CompareElements(&field, &current)
            .map_err(automation_error)?
            .as_bool()
        {
            tracing::info!("focus check rejected: conflicting browser controls");
            return Err(FallbackReason::FocusChanged);
        }
        Ok(Some(current))
    }
}

fn in_window(
    automation: &IUIAutomation2,
    focus: Focus,
    cache: &IUIAutomationCacheRequest,
) -> FocusCheck<Option<IUIAutomationElement>> {
    // SAFETY: поиск ограничен деревом сохранённого HWND. Условие запрашивает
    // только элементы с фокусом, без чтения текста, адреса или имени.
    unsafe {
        let root = automation
            .ElementFromHandle(HWND(focus.window as *mut _))
            .map_err(automation_error)?;
        let condition = automation
            .CreatePropertyCondition(UIA_HasKeyboardFocusPropertyId, &true.into())
            .map_err(automation_error)?;
        let matches = root
            .FindAllBuildCache(TreeScope_Descendants, &condition, cache)
            .map_err(automation_error)?;
        let mut candidate = None;
        for index in 0..matches.Length().map_err(automation_error)? {
            let item = matches.GetElement(index).map_err(automation_error)?;
            if item.CachedIsPassword().map_err(automation_error)?.as_bool() {
                return Err(FallbackReason::Password);
            }
            if item.CachedProcessId().map_err(automation_error)? as u32 != focus.process {
                return Err(FallbackReason::FocusChanged);
            }
            if !item
                .CachedHasKeyboardFocus()
                .map_err(automation_error)?
                .as_bool()
                || container(&item)?
            {
                continue;
            }
            if candidate.replace(item).is_some() {
                tracing::info!("focus check rejected: multiple focused browser controls");
                return Err(FallbackReason::FocusChanged);
            }
        }
        Ok(candidate)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_page_can_expose_its_field_late_but_cannot_replace_it() {
        let mut snapshots = [Ok(None), Ok(None), Ok(Some(12)), Ok(Some(13))].into_iter();
        let mut elapsed = Duration::ZERO;
        let bound = initial_field(
            || snapshots.next().unwrap(),
            || true,
            |pause| elapsed += pause,
        );
        assert_eq!(bound, Ok(12));
        assert_eq!(snapshots.len(), 1);
        assert!(elapsed > Duration::ZERO);
        assert!(elapsed < Duration::from_millis(super::super::CAPTURE_TIMEOUT_MS.into()));
    }

    #[test]
    fn no_retry_after_a_rejection_or_switching_windows() {
        for reason in [
            FallbackReason::Password,
            FallbackReason::FocusChanged,
            FallbackReason::UnsupportedField,
            FallbackReason::FocusTimeout,
        ] {
            assert_eq!(
                initial_field::<u32>(|| Err(reason), || true, |_| panic!("unexpected retry")),
                Err(reason)
            );
        }
        let mut snapshots = [Ok(None), Ok(Some(42))].into_iter();
        assert_eq!(
            initial_field(|| snapshots.next().unwrap(), || false, |_| {}),
            Err(FallbackReason::FocusChanged)
        );
        assert_eq!(snapshots.len(), 1);
    }

    #[test]
    fn never_use_the_window_itself_as_a_field() {
        let mut waited = Duration::ZERO;
        assert_eq!(
            initial_field::<u32>(|| Ok(None), || true, |d| waited += d),
            Err(FallbackReason::FocusUnavailable)
        );
        assert!(waited < Duration::from_millis(super::super::CAPTURE_TIMEOUT_MS.into()));
    }
}
