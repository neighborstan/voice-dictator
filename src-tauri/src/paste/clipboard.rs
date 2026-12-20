//! Временная запись в буфер Windows. Все операции одной вставки идут на одном потоке.

use std::num::NonZeroU32;
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::core::w;
use windows_sys::Win32::Foundation::{
    GetLastError, GlobalFree, SetLastError, ERROR_SUCCESS, HGLOBAL, HWND,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, EnumClipboardFormats, GetClipboardData,
    GetClipboardFormatNameW, GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalSize, GlobalUnlock, GHND};
use windows_sys::Win32::System::Ole::{
    CF_BITMAP, CF_DIB, CF_DIBV5, CF_LOCALE, CF_OEMTEXT, CF_TEXT, CF_UNICODETEXT,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};

use super::{FallbackReason, FocusCheck, PasteError, WriteOutcome};

// Суммарно для всех представлений, включая два DIB и PNG одного снимка экрана.
const SNAPSHOT_LIMIT: usize = 128 * 1024 * 1024;
const REGISTERED_FORMATS: &[&str] = &["PNG", "image/png", "HTML Format", "Rich Text Format"];

/// Восстановление только по явной команде. При ручной вставке результат остаётся в буфере.
pub(super) struct ClipboardLease {
    owner: OwnerWindow,
    version: NonZeroU32,
    saved: Vec<Block>,
}

impl ClipboardLease {
    pub(super) fn try_write(
        text: &str,
        can_write: impl FnOnce() -> FocusCheck,
    ) -> WriteOutcome<Self> {
        let Some(text) = Block::unicode(text) else {
            return Ok(Err(FallbackReason::ClipboardUnavailable));
        };
        let Some(owner) = OwnerWindow::new() else {
            return Ok(Err(FallbackReason::ClipboardUnavailable));
        };
        let saved = {
            let Some(before) = NonZeroU32::new(unsafe { GetClipboardSequenceNumber() }) else {
                return Ok(Err(FallbackReason::ClipboardUnavailable));
            };
            let Some(mut locked) = owner.open_with_retry() else {
                return Ok(Err(FallbackReason::ClipboardBusy));
            };
            // Стороннее копирование во время ожидания имеет приоритет.
            if locked.version() != Some(before) {
                return Ok(Err(FallbackReason::ClipboardChanged));
            }
            match write_locked(&mut locked, text, can_write)? {
                Ok(saved) => saved,
                Err(reason) => return Ok(Err(reason)),
            }
        };
        // При CloseClipboard Windows добавляет синтезируемые форматы. Берём
        // итоговую версию только при сохранении уникального владельца вставки.
        let version = NonZeroU32::new(unsafe { GetClipboardSequenceNumber() });
        if unsafe { GetClipboardOwner() } != owner.0 {
            return Ok(Err(FallbackReason::ClipboardChanged));
        }
        Ok(Ok(Self {
            owner,
            version: version.ok_or_else(|| {
                PasteError::ClipboardUnavailable("cannot verify clipboard version".into())
            })?,
            saved,
        }))
    }

    pub(super) fn had_contents(&self) -> bool {
        !self.saved.is_empty()
    }

    pub(super) fn is_current(&self) -> bool {
        self.owner
            .open()
            .is_some_and(|locked| locked.owns_data() && locked.version() == Some(self.version))
    }

    pub(super) fn restore(&mut self) -> super::Result<bool> {
        // Получатель мог ещё не закрыть буфер после Ctrl+V.
        let mut locked = self
            .owner
            .open_with_retry()
            .ok_or_else(|| PasteError::ClipboardUnavailable("clipboard is busy".into()))?;
        restore_locked(&mut locked, self.version, &mut self.saved)
    }
}

/// Снимок и замена выполняются за одно открытие буфера. В тестах вместо Win32
/// используется буфер в памяти с управляемыми отказами.
trait LockedClipboard {
    type Data;

    fn version(&self) -> Option<NonZeroU32>;
    fn owns_data(&self) -> bool;
    fn next_format(&self, after: u16) -> Option<u16>;
    fn registered_name(&self, format: u16) -> Option<String>;
    fn duplicate(&self, format: u16, remaining: &mut usize) -> Option<Self::Data>;
    fn clear(&mut self) -> bool;
    fn publish(&mut self, data: &mut Self::Data) -> bool;
}

fn reserve_bytes(remaining: &mut usize, size: usize) -> Option<()> {
    if size == 0 {
        return None;
    }
    *remaining = remaining.checked_sub(size)?;
    Some(())
}

fn snapshot<C: LockedClipboard>(
    clipboard: &C,
) -> Result<(NonZeroU32, Vec<C::Data>), FallbackReason> {
    let before = clipboard
        .version()
        .ok_or(FallbackReason::ClipboardUnavailable)?;
    let mut formats = Vec::new();
    let mut format = 0;
    loop {
        format = clipboard
            .next_format(format)
            .ok_or(FallbackReason::ClipboardUnavailable)?;
        if format == 0 {
            break;
        }
        // EnumClipboardFormats перечисляет исходный DIB перед синтезируемым
        // CF_BITMAP. Сам HBITMAP не является HGLOBAL, передавать его в GlobalLock нельзя.
        let supported = match format {
            CF_UNICODETEXT | CF_TEXT | CF_OEMTEXT | CF_LOCALE | CF_DIB | CF_DIBV5 => true,
            CF_BITMAP => formats.contains(&CF_DIB) || formats.contains(&CF_DIBV5),
            0xc000.. => clipboard.registered_name(format).is_some_and(|name| {
                REGISTERED_FORMATS
                    .iter()
                    .any(|known| known.eq_ignore_ascii_case(&name))
            }),
            _ => false,
        };
        if !supported || formats.contains(&format) {
            return Err(FallbackReason::ClipboardFormat);
        }
        formats.push(format);
    }
    if formats == [CF_LOCALE] {
        return Err(FallbackReason::ClipboardFormat);
    }

    // Сохраняем исходный порядок. Windows снова синтезирует CF_BITMAP из DIB.
    let mut remaining = SNAPSHOT_LIMIT;
    let saved = formats
        .into_iter()
        .filter(|&format| format != CF_BITMAP)
        .map(|format| clipboard.duplicate(format, &mut remaining))
        .collect::<Option<Vec<_>>>()
        .ok_or(FallbackReason::ClipboardUnavailable)?;
    Ok((before, saved))
}

// Внутренний Err означает безопасный отказ от записи. Внешний Err означает,
// что исходный буфер уже был очищен и вернуть его полностью не удалось.
fn write_locked<C: LockedClipboard>(
    clipboard: &mut C,
    mut text: C::Data,
    can_write: impl FnOnce() -> FocusCheck,
) -> WriteOutcome<Vec<C::Data>> {
    let (before, mut saved) = match snapshot(clipboard) {
        Ok(snapshot) => snapshot,
        Err(reason) => return Ok(Err(reason)),
    };
    if let Err(reason) = can_write() {
        return Ok(Err(reason));
    }
    if clipboard.version() != Some(before) {
        return Ok(Err(FallbackReason::ClipboardChanged));
    }
    if !clipboard.clear() {
        return Ok(Err(FallbackReason::ClipboardUnavailable));
    }
    if !clipboard.publish(&mut text) {
        publish_saved(clipboard, &mut saved)?;
        return Ok(Err(FallbackReason::ClipboardUnavailable));
    }
    Ok(Ok(saved))
}

fn restore_locked<C: LockedClipboard>(
    clipboard: &mut C,
    expected: NonZeroU32,
    saved: &mut [C::Data],
) -> super::Result<bool> {
    let current = clipboard.version().ok_or_else(|| {
        PasteError::ClipboardUnavailable("cannot verify clipboard version".into())
    })?;
    if current != expected || !clipboard.owns_data() {
        return Ok(false);
    }
    if !clipboard.clear() {
        return Err(PasteError::ClipboardWrite("cannot clear clipboard".into()));
    }
    publish_saved(clipboard, saved)?;
    Ok(true)
}

fn publish_saved<C: LockedClipboard>(
    clipboard: &mut C,
    saved: &mut [C::Data],
) -> super::Result<()> {
    // При отказе SetClipboardData дескриптор остаётся у нас. Повторяем
    // передачу один раз и в любом случае пытаемся вернуть остальные форматы.
    let mut failed = false;
    for data in saved {
        if !(0..2).any(|_| clipboard.publish(data)) {
            failed = true;
        }
    }
    if failed {
        Err(PasteError::ClipboardWrite(
            "cannot restore clipboard data".into(),
        ))
    } else {
        Ok(())
    }
}

/// Отдельное невидимое окно на каждую вставку. С NULL в OpenClipboard
/// после EmptyClipboard нет владельца для SetClipboardData.
struct OwnerWindow(HWND);

impl OwnerWindow {
    fn new() -> Option<Self> {
        // SAFETY: системный класс, строка завершается нулём, окно только для сообщений.
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                null_mut(),
                null(),
            )
        };
        if hwnd.is_null() {
            None
        } else {
            Some(Self(hwnd))
        }
    }

    fn open(&self) -> Option<Open<'_>> {
        // SAFETY: заимствование удерживает окно до закрытия буфера.
        if unsafe { OpenClipboard(self.0) } == 0 {
            None
        } else {
            Some(Open { owner: self })
        }
    }

    fn open_with_retry(&self) -> Option<Open<'_>> {
        for delay_ms in [0, 10, 20, 40] {
            if delay_ms != 0 {
                std::thread::sleep(Duration::from_millis(delay_ms));
            }
            if let Some(locked) = self.open() {
                return Some(locked);
            }
        }
        None
    }
}

impl Drop for OwnerWindow {
    fn drop(&mut self) {
        // SAFETY: HWND принадлежит нам, тип не Send и остаётся на создавшем его потоке.
        unsafe { DestroyWindow(self.0) };
    }
}

struct Open<'a> {
    owner: &'a OwnerWindow,
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        // SAFETY: создаётся только после успешного OpenClipboard.
        unsafe { CloseClipboard() };
    }
}

impl LockedClipboard for Open<'_> {
    type Data = Block;

    fn version(&self) -> Option<NonZeroU32> {
        NonZeroU32::new(unsafe { GetClipboardSequenceNumber() })
    }

    fn owns_data(&self) -> bool {
        unsafe { GetClipboardOwner() == self.owner.0 }
    }

    fn next_format(&self, after: u16) -> Option<u16> {
        // SAFETY: буфер открыт. Ноль означает конец списка только при ERROR_SUCCESS.
        unsafe {
            SetLastError(ERROR_SUCCESS);
            let format = EnumClipboardFormats(after.into());
            if format == 0 && GetLastError() != ERROR_SUCCESS {
                return None;
            }
            u16::try_from(format).ok()
        }
    }

    fn registered_name(&self, format: u16) -> Option<String> {
        let mut name = [0u16; 64];
        // SAFETY: длина указана в элементах UTF-16. Усечённое имя заведомо
        // длиннее любого из разрешённых и не пройдёт точное сравнение.
        let len =
            unsafe { GetClipboardFormatNameW(format.into(), name.as_mut_ptr(), name.len() as i32) };
        if len <= 0 {
            return None;
        }
        String::from_utf16(&name[..len as usize]).ok()
    }

    fn duplicate(&self, format: u16, remaining: &mut usize) -> Option<Block> {
        // SAFETY: только проверенные форматы HGLOBAL. Чужой дескриптор
        // действителен до очистки/закрытия буфера. Храним только собственную копию.
        unsafe {
            let source = GetClipboardData(format.into());
            if source.is_null() {
                return None;
            }
            let size = GlobalSize(source);
            reserve_bytes(remaining, size)?;
            let bytes = GlobalLock(source).cast::<u8>();
            if bytes.is_null() {
                return None;
            }
            let copy = Block::copy(format, bytes, size);
            SetLastError(ERROR_SUCCESS);
            if GlobalUnlock(source) == 0 && GetLastError() != ERROR_SUCCESS {
                return None;
            }
            copy
        }
    }

    fn clear(&mut self) -> bool {
        unsafe { EmptyClipboard() != 0 }
    }

    fn publish(&mut self, data: &mut Block) -> bool {
        // SAFETY: память перемещаемая и не заблокирована. Только успешный вызов
        // передаёт владение системе. NULL означал бы отложенный рендеринг.
        if data.handle.is_null()
            || unsafe { SetClipboardData(data.format.into(), data.handle) }.is_null()
        {
            return false;
        }
        data.handle = null_mut();
        true
    }
}

struct Block {
    format: u16,
    handle: HGLOBAL,
}

impl Block {
    fn unicode(text: &str) -> Option<Self> {
        if text.contains('\0') {
            return None;
        }
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        // SAFETY: вектор жив до окончания копирования, включая завершающий ноль.
        unsafe {
            Self::copy(
                CF_UNICODETEXT,
                units.as_ptr().cast(),
                std::mem::size_of_val(units.as_slice()),
            )
        }
    }

    /// SAFETY: src должен быть доступен для копирования size байт.
    unsafe fn copy(format: u16, src: *const u8, size: usize) -> Option<Self> {
        // GHND выделяет перемещаемую обнулённую память. Копируем байты
        // без интерпретации чужих данных и без поиска нуля за границами блока.
        unsafe {
            let handle = GlobalAlloc(GHND, size);
            if handle.is_null() {
                return None;
            }
            let block = Self { format, handle };
            let dst = GlobalLock(handle).cast::<u8>();
            if dst.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(src, dst, size);
            SetLastError(ERROR_SUCCESS);
            // У выделенного нами блока была ровно одна блокировка.
            if GlobalUnlock(handle) != 0 || GetLastError() != ERROR_SUCCESS {
                return None;
            }
            Some(block)
        }
    }
}

impl Drop for Block {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            // SAFETY: остались только блоки, которые не перешли во владение Windows.
            unsafe { GlobalFree(self.handle) };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use windows_sys::Win32::System::Ole::{CF_HDROP, CF_PALETTE};

    type Entry = (u16, &'static str);
    const ORIGINAL: Entry = (CF_UNICODETEXT, "Пример");
    const DICTATION: Entry = (CF_UNICODETEXT, "Диктовка");
    const HTML: u16 = 0xc001;
    const RTF: u16 = 0xc002;
    const PNG: u16 = 0xc003;
    const MIME_PNG: u16 = 0xc004;

    #[derive(Default)]
    struct Fake {
        entries: Vec<Entry>,
        sequence: Cell<u32>,
        owned: bool,
        enumeration_failed: bool,
        unreadable: Option<u16>,
        size_override: Option<usize>,
        change_on_read: bool,
        clear_failed: bool,
        failed_writes: usize,
    }

    impl Fake {
        fn new(entries: Vec<Entry>) -> Self {
            Self {
                entries,
                sequence: Cell::new(1),
                ..Self::default()
            }
        }
    }

    impl LockedClipboard for Fake {
        type Data = Entry;

        fn version(&self) -> Option<NonZeroU32> {
            NonZeroU32::new(self.sequence.get())
        }

        fn owns_data(&self) -> bool {
            self.owned
        }

        fn next_format(&self, after: u16) -> Option<u16> {
            if self.enumeration_failed {
                return None;
            }
            let index = if after == 0 {
                0
            } else {
                self.entries.iter().position(|&(id, _)| id == after)? + 1
            };
            Some(self.entries.get(index).map_or(0, |entry| entry.0))
        }

        fn registered_name(&self, format: u16) -> Option<String> {
            Some(
                match format {
                    HTML => "HTML Format",
                    RTF => "Rich Text Format",
                    PNG => "png",
                    MIME_PNG => "image/png",
                    0xc005 => "HTML Format Extra",
                    _ => return None,
                }
                .to_owned(),
            )
        }

        fn duplicate(&self, format: u16, remaining: &mut usize) -> Option<Entry> {
            assert_ne!(format, CF_BITMAP);
            if self.unreadable == Some(format) {
                return None;
            }
            if self.change_on_read {
                self.sequence.set(self.sequence.get() + 1);
            }
            let entry = self.entries.iter().copied().find(|&(id, _)| id == format)?;
            reserve_bytes(remaining, self.size_override.unwrap_or(entry.1.len()))?;
            Some(entry)
        }

        fn clear(&mut self) -> bool {
            if self.clear_failed {
                return false;
            }
            *self.sequence.get_mut() += 1;
            self.owned = true;
            self.entries.clear();
            true
        }

        fn publish(&mut self, data: &mut Entry) -> bool {
            if self.failed_writes != 0 {
                self.failed_writes -= 1;
                return false;
            }
            *self.sequence.get_mut() += 1;
            self.entries.push(*data);
            true
        }
    }

    #[test]
    fn restore_should_preserve_all_supported_blocks_in_order() {
        for original in [
            vec![],
            vec![ORIGINAL],
            vec![
                ORIGINAL,
                (CF_TEXT, "ansi"),
                (CF_OEMTEXT, "oem"),
                (CF_LOCALE, "ru"),
            ],
            vec![(HTML, "<b>Пример</b>"), (RTF, "formatted"), ORIGINAL],
            vec![(PNG, "png"), (CF_DIBV5, "dib5"), (CF_DIB, "dib")],
            vec![(MIME_PNG, "png")],
        ] {
            let mut clipboard = Fake::new(original.clone());
            let mut saved = write_locked(&mut clipboard, DICTATION, || Ok(()))
                .unwrap()
                .unwrap();
            assert_eq!(clipboard.entries, [DICTATION]);
            let version = clipboard.version().unwrap();
            assert!(restore_locked(&mut clipboard, version, &mut saved).unwrap());
            assert_eq!(clipboard.entries, original);
            assert!(!restore_locked(&mut clipboard, version, &mut saved).unwrap());
        }
    }

    #[test]
    fn snapshot_should_leave_bitmap_synthesis_to_windows_when_dib_is_present() {
        for dib in [CF_DIB, CF_DIBV5] {
            let mut clipboard = Fake::new(vec![(dib, "pixels"), (CF_BITMAP, "synthesized")]);
            let mut saved = write_locked(&mut clipboard, DICTATION, || Ok(()))
                .unwrap()
                .unwrap();
            let version = clipboard.version().unwrap();
            assert!(restore_locked(&mut clipboard, version, &mut saved).unwrap());
            assert_eq!(clipboard.entries, [(dib, "pixels")]);
        }
    }

    #[test]
    fn snapshot_should_reject_oversized_or_empty_blocks_without_clearing() {
        let entries = vec![(PNG, "png"), (CF_DIB, "dib")];
        for size in [0, SNAPSHOT_LIMIT / 2 + 1, usize::MAX] {
            let mut clipboard = Fake::new(entries.clone());
            clipboard.size_override = Some(size);
            assert_eq!(
                write_locked(&mut clipboard, DICTATION, || Ok(())).unwrap(),
                Err(FallbackReason::ClipboardUnavailable)
            );
            assert_eq!(clipboard.entries, entries);
            assert_eq!(clipboard.sequence.get(), 1);
        }
    }

    #[test]
    fn write_should_preserve_changed_clipboard_during_snapshot() {
        let mut clipboard = Fake::new(vec![ORIGINAL]);
        clipboard.change_on_read = true;
        assert_eq!(
            write_locked(&mut clipboard, DICTATION, || Ok(())).unwrap(),
            Err(FallbackReason::ClipboardChanged)
        );
        assert_eq!(clipboard.entries, [ORIGINAL]);
        assert!(!clipboard.owned);
    }

    #[test]
    fn refuses_unsupported_and_mixed_formats_before_mutation() {
        for entries in [
            vec![(CF_BITMAP, "bitmap")],
            vec![(CF_BITMAP, "bitmap"), (CF_DIB, "dib")],
            vec![(CF_DIBV5, "dib5"), (CF_PALETTE, "palette")],
            vec![(CF_HDROP, "files")],
            vec![ORIGINAL, (0xc005, "not html")],
            vec![(PNG, "png"), (0xffff, "unregistered")],
            vec![ORIGINAL, ORIGINAL],
            vec![(CF_LOCALE, "locale only")],
        ] {
            let mut clipboard = Fake::new(entries.clone());
            assert_eq!(
                write_locked(&mut clipboard, DICTATION, || Ok(())).unwrap(),
                Err(FallbackReason::ClipboardFormat)
            );
            assert_eq!(clipboard.entries, entries);
            assert_eq!(clipboard.sequence.get(), 1);
        }
    }

    #[test]
    fn enumeration_failure_is_not_an_empty_clipboard() {
        let mut clipboard = Fake::new(vec![ORIGINAL]);
        clipboard.enumeration_failed = true;
        assert_eq!(
            write_locked(&mut clipboard, DICTATION, || Ok(())).unwrap(),
            Err(FallbackReason::ClipboardUnavailable)
        );
        assert_eq!(clipboard.entries, [ORIGINAL]);
    }

    #[test]
    fn incomplete_snapshot_cannot_be_overwritten() {
        let entries = vec![ORIGINAL, (HTML, "html")];
        let mut clipboard = Fake::new(entries.clone());
        clipboard.unreadable = Some(HTML);
        assert_eq!(
            write_locked(&mut clipboard, DICTATION, || Ok(())).unwrap(),
            Err(FallbackReason::ClipboardUnavailable)
        );
        assert_eq!(clipboard.entries, entries);
        assert_eq!(clipboard.sequence.get(), 1);
    }

    #[test]
    fn cancellation_and_clear_error_leave_the_original_untouched() {
        let mut clipboard = Fake::new(vec![ORIGINAL]);
        assert_eq!(
            write_locked(&mut clipboard, DICTATION, || Err(
                FallbackReason::FocusChanged
            ))
            .unwrap(),
            Err(FallbackReason::FocusChanged)
        );
        clipboard.clear_failed = true;
        assert_eq!(
            write_locked(&mut clipboard, DICTATION, || Ok(())).unwrap(),
            Err(FallbackReason::ClipboardUnavailable)
        );
        assert_eq!(clipboard.entries, [ORIGINAL]);
        assert_eq!(clipboard.sequence.get(), 1);
    }

    #[test]
    fn failed_write_after_clear_rolls_back_the_snapshot() {
        let entries = vec![(PNG, "png"), (CF_DIBV5, "dib5")];
        let mut clipboard = Fake::new(entries.clone());
        clipboard.failed_writes = 1;
        assert_eq!(
            write_locked(&mut clipboard, DICTATION, || Ok(())).unwrap(),
            Err(FallbackReason::ClipboardUnavailable)
        );
        assert_eq!(clipboard.entries, entries);
        assert_eq!(clipboard.failed_writes, 0);
    }

    #[test]
    fn failed_write_and_failed_rollback_should_report_the_loss() {
        let mut clipboard = Fake::new(vec![ORIGINAL]);
        clipboard.failed_writes = 3;
        assert!(write_locked(&mut clipboard, DICTATION, || Ok(())).is_err());
        assert_eq!(clipboard.failed_writes, 0);
    }

    #[test]
    fn unknown_version_allows_neither_write_nor_restore() {
        let mut clipboard = Fake::new(vec![ORIGINAL]);
        clipboard.sequence.set(0);
        assert_eq!(
            write_locked(&mut clipboard, DICTATION, || Ok(())).unwrap(),
            Err(FallbackReason::ClipboardUnavailable)
        );
        assert_eq!(clipboard.entries, [ORIGINAL]);
        clipboard.sequence.set(1);
        let mut saved = write_locked(&mut clipboard, DICTATION, || Ok(()))
            .unwrap()
            .unwrap();
        let version = clipboard.version().unwrap();
        clipboard.sequence.set(0);
        assert!(restore_locked(&mut clipboard, version, &mut saved).is_err());
        assert_eq!(clipboard.entries, [DICTATION]);
    }

    #[test]
    fn changed_owner_or_sequence_protects_even_an_identical_copy() {
        for (same_owner, changed, entry) in [
            (false, false, DICTATION),
            (true, true, DICTATION),
            (false, true, (CF_HDROP, "new files")),
        ] {
            let mut clipboard = Fake::new(vec![(HTML, "formatted"), ORIGINAL]);
            let mut saved = write_locked(&mut clipboard, DICTATION, || Ok(()))
                .unwrap()
                .unwrap();
            let version = clipboard.version().unwrap();
            clipboard.entries = vec![entry];
            clipboard.owned = same_owner;
            *clipboard.sequence.get_mut() += u32::from(changed);
            assert!(!restore_locked(&mut clipboard, version, &mut saved).unwrap());
            assert_eq!(clipboard.entries, [entry]);
        }
    }

    #[test]
    fn failure_to_restore_is_reported_and_other_formats_are_attempted() {
        let mut clipboard = Fake::new(vec![ORIGINAL, (CF_TEXT, "ansi")]);
        let mut saved = write_locked(&mut clipboard, DICTATION, || Ok(()))
            .unwrap()
            .unwrap();
        let version = clipboard.version().unwrap();
        clipboard.failed_writes = 2;
        assert!(restore_locked(&mut clipboard, version, &mut saved).is_err());
        assert_eq!(clipboard.entries, [(CF_TEXT, "ansi")]);
    }
}
