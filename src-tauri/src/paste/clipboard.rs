//! Обычное копирование Unicode-текста. Историей и синтезом форматов управляет Windows.

use std::num::NonZeroU32;
use std::ptr::{null, null_mut};
use std::time::Duration;

use windows_sys::core::w;
use windows_sys::Win32::Foundation::{
    GetLastError, GlobalFree, SetLastError, ERROR_SUCCESS, HGLOBAL, HWND,
};
use windows_sys::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardOwner, GetClipboardSequenceNumber, OpenClipboard,
    SetClipboardData,
};
use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GHND};
use windows_sys::Win32::System::Ole::CF_UNICODETEXT;
use windows_sys::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, HWND_MESSAGE};

use super::{FallbackReason, FocusCheck, WriteOutcome};

/// До отправки V удерживаем окно-владельца, чтобы отличить свою запись от последующей.
pub(super) struct ClipboardLease {
    owner: OwnerWindow,
    version: NonZeroU32,
}

fn version() -> Option<NonZeroU32> {
    // SAFETY: функция не получает указателей и не требует открытия буфера.
    NonZeroU32::new(unsafe { GetClipboardSequenceNumber() })
}

impl ClipboardLease {
    pub(super) fn try_write(
        text: &str,
        begin_write: impl FnOnce() -> FocusCheck,
    ) -> WriteOutcome<Self> {
        let before = version().ok_or(FallbackReason::ClipboardUnavailable)?;
        let text = Block::unicode(text).ok_or(FallbackReason::ClipboardUnavailable)?;
        let owner = OwnerWindow::new().ok_or(FallbackReason::ClipboardUnavailable)?;
        {
            let mut locked = owner
                .open_with_retry()
                .ok_or(FallbackReason::ClipboardBusy)?;
            write_locked(&mut locked, before, text, begin_write)?;
        }
        // CloseClipboard может изменить номер при добавлении синтезированных форматов.
        let version = version().ok_or(FallbackReason::ClipboardUnavailable)?;
        // SAFETY: owner по-прежнему жив и принадлежит только этой вставке.
        if unsafe { GetClipboardOwner() } != owner.0 {
            return Err(FallbackReason::ClipboardChanged);
        }
        Ok(Self { owner, version })
    }

    pub(super) fn is_current(&self) -> bool {
        self.owner
            .open()
            .is_some_and(|locked| locked.owns_data() && locked.version() == Some(self.version))
    }
}

/// Доступ к прежним данным и перечисление форматов для записи не нужны.
trait LockedClipboard {
    type Data;

    fn version(&self) -> Option<NonZeroU32>;
    fn owns_data(&self) -> bool;
    fn clear(&mut self) -> bool;
    fn publish(&mut self, data: &mut Self::Data) -> bool;
}

fn write_locked<C: LockedClipboard>(
    clipboard: &mut C,
    before: NonZeroU32,
    mut text: C::Data,
    begin_write: impl FnOnce() -> FocusCheck,
) -> WriteOutcome<()> {
    // Более новое копирование во время подготовки или ожидания имеет приоритет.
    if clipboard.version() != Some(before) {
        return Err(FallbackReason::ClipboardChanged);
    }
    begin_write()?;
    if !clipboard.clear() {
        return Err(FallbackReason::ClipboardUnavailable);
    }
    // До передачи владения блок остаётся у нас. При отказе пробуем ещё раз
    // под той же блокировкой, без повторного вызова EmptyClipboard.
    for _ in 0..2 {
        if clipboard.publish(&mut text) {
            return Ok(());
        }
    }
    Err(FallbackReason::ClipboardUnavailable)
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
        version()
    }

    fn owns_data(&self) -> bool {
        unsafe { GetClipboardOwner() == self.owner.0 }
    }

    fn clear(&mut self) -> bool {
        // SAFETY: Open удерживает буфер открытым с собственным окном.
        unsafe { EmptyClipboard() != 0 }
    }

    fn publish(&mut self, data: &mut Block) -> bool {
        // SAFETY: публикуем готовый HGLOBAL без отложенного рендеринга.
        // Только успешный вызов передаёт владение памятью системе.
        if data.handle.is_null()
            || unsafe { SetClipboardData(CF_UNICODETEXT.into(), data.handle) }.is_null()
        {
            return false;
        }
        data.handle = null_mut();
        true
    }
}

struct Block {
    handle: HGLOBAL,
}

impl Block {
    fn unicode(text: &str) -> Option<Self> {
        if text.contains('\0') {
            return None;
        }
        let units: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let size = std::mem::size_of_val(units.as_slice());
        // SAFETY: выделяем подвижный блок полного размера до изменения буфера.
        unsafe {
            let handle = GlobalAlloc(GHND, size);
            if handle.is_null() {
                return None;
            }
            let block = Self { handle };
            let dst = GlobalLock(handle).cast::<u16>();
            if dst.is_null() {
                return None;
            }
            std::ptr::copy_nonoverlapping(units.as_ptr(), dst, units.len());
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
    use windows_sys::Win32::System::Ole::{CF_DIB, CF_HDROP, CF_TEXT};

    type Entry = (u16, &'static str);
    const DICTATION: Entry = (CF_UNICODETEXT, "Пример № 1 \u{1f600}");

    struct Fake {
        entries: Vec<Entry>,
        sequence: u32,
        clear_failed: bool,
        failed_writes: usize,
        writes: usize,
    }

    impl Fake {
        fn new(entries: Vec<Entry>) -> Self {
            Self {
                entries,
                sequence: 1,
                clear_failed: false,
                failed_writes: 0,
                writes: 0,
            }
        }

        fn write(&mut self) -> WriteOutcome<()> {
            write_locked(self, NonZeroU32::MIN, DICTATION, || Ok(()))
        }
    }

    impl LockedClipboard for Fake {
        type Data = Entry;

        fn version(&self) -> Option<NonZeroU32> {
            NonZeroU32::new(self.sequence)
        }

        fn owns_data(&self) -> bool {
            self.writes > 0
        }

        fn clear(&mut self) -> bool {
            if self.clear_failed {
                return false;
            }
            self.sequence += 1;
            self.entries.clear();
            true
        }

        fn publish(&mut self, data: &mut Entry) -> bool {
            if self.failed_writes > 0 {
                self.failed_writes -= 1;
                return false;
            }
            self.entries.push(*data);
            self.sequence += 1;
            self.writes += 1;
            true
        }
    }

    #[test]
    fn one_unicode_copy_replaces_any_previous_contents() {
        for entries in [
            vec![],
            vec![(CF_TEXT, "old")],
            vec![(CF_DIB, "bitmap")],
            vec![(CF_HDROP, "files")],
            vec![
                (0xc001, "private"),
                (CF_HDROP, "files"),
                (0xc002, "metadata"),
            ],
            vec![(CF_UNICODETEXT, "plain"), (0xc003, "html")],
            vec![DICTATION],
        ] {
            let mut clipboard = Fake::new(entries);
            clipboard.write().unwrap();
            assert_eq!(clipboard.entries, [DICTATION]);
            assert_eq!((clipboard.writes, clipboard.sequence), (1, 3));
        }
    }

    #[test]
    fn change_while_opening_or_unknown_version_blocks_the_write() {
        for sequence in [0, 2] {
            let mut clipboard = Fake::new(vec![DICTATION]);
            clipboard.sequence = sequence;
            assert_eq!(
                write_locked(&mut clipboard, NonZeroU32::MIN, DICTATION, || panic!(
                    "too late"
                )),
                Err(FallbackReason::ClipboardChanged)
            );
            assert_eq!(clipboard.entries, [DICTATION]);
            assert_eq!(clipboard.sequence, sequence);
        }
    }

    #[test]
    fn refusal_before_clear_does_not_replace_files() {
        let files = (CF_HDROP, "files");
        let mut clipboard = Fake::new(vec![files]);
        assert_eq!(
            write_locked(&mut clipboard, NonZeroU32::MIN, DICTATION, || Err(
                FallbackReason::FocusChanged
            )),
            Err(FallbackReason::FocusChanged)
        );
        assert_eq!(clipboard.entries, [files]);
        assert_eq!(clipboard.sequence, 1);
    }

    #[test]
    fn clear_failure_does_not_publish() {
        let mut clipboard = Fake::new(vec![(CF_TEXT, "old")]);
        clipboard.clear_failed = true;
        assert_eq!(clipboard.write(), Err(FallbackReason::ClipboardUnavailable));
        assert_eq!(clipboard.entries, [(CF_TEXT, "old")]);
        assert_eq!(clipboard.writes, 0);
    }

    #[test]
    fn transient_publish_failure_does_not_cause_a_second_copy() {
        let mut clipboard = Fake::new(vec![]);
        clipboard.failed_writes = 1;
        clipboard.write().unwrap();
        assert_eq!(clipboard.entries, [DICTATION]);
        assert_eq!((clipboard.writes, clipboard.sequence), (1, 3));
    }

    #[test]
    fn persistent_publish_error_is_reported() {
        let mut clipboard = Fake::new(vec![(CF_DIB, "bitmap")]);
        clipboard.failed_writes = 2;
        assert_eq!(clipboard.write(), Err(FallbackReason::ClipboardUnavailable));
        assert_eq!(clipboard.writes, 0);
    }

    #[test]
    fn unicode_block_contains_complete_utf16_text_and_a_terminator() {
        use windows_sys::Win32::System::Memory::GlobalSize;

        let text = "Текст \u{1f600}\r\nLine 2";
        let expected: Vec<u16> = text.encode_utf16().chain([0]).collect();
        let block = Block::unicode(text).unwrap();
        // SAFETY: проверяем размер собственного блока памяти и читаем его
        // только до парного GlobalUnlock. Системный буфер не открывается.
        unsafe {
            assert!(GlobalSize(block.handle) >= std::mem::size_of_val(expected.as_slice()));
            let data = GlobalLock(block.handle).cast::<u16>();
            assert!(!data.is_null());
            let actual = std::slice::from_raw_parts(data, expected.len()).to_vec();
            GlobalUnlock(block.handle);
            assert_eq!(actual, expected);
        }
    }

    #[test]
    fn embedded_nul_is_not_published_as_truncated_text() {
        assert!(Block::unicode("abc\0rest").is_none());
    }
}
