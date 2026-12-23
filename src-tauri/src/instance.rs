//! Один экземпляр Voice Dictator в текущем сеансе Windows.

use std::io;
use std::os::windows::io::{FromRawHandle, OwnedHandle};
use std::ptr::null;
use windows_sys::Win32::Foundation::{
    GetLastError, SetLastError, ERROR_ALREADY_EXISTS, ERROR_SUCCESS,
};
use windows_sys::Win32::System::Threading::{CreateMutexExW, SYNCHRONIZATION_SYNCHRONIZE};

/// Держим дескриптор до выхода. После закрытия последнего дескриптора
/// Windows удаляет объект, в том числе при аварийном завершении процесса.
pub(crate) struct Guard {
    _mutex: OwnedHandle,
}

pub(crate) fn acquire() -> io::Result<Option<Guard>> {
    // У всех Portable-сборок одно имя независимо от версии и пути к EXE.
    acquire_named(if cfg!(debug_assertions) {
        r"Local\com.voicedictator.app.single-instance.debug"
    } else {
        r"Local\com.voicedictator.app.single-instance"
    })
}

fn acquire_named(name: &str) -> io::Result<Option<Guard>> {
    let name: Vec<u16> = name.encode_utf16().chain([0]).collect();
    // SAFETY: строка живёт до конца вызова и завершается нулём. Дескриптор
    // не наследуется. Важен сам факт создания, захват и ожидание не нужны.
    let (handle, error) = unsafe {
        SetLastError(ERROR_SUCCESS);
        let handle = CreateMutexExW(null(), name.as_ptr(), 0, SYNCHRONIZATION_SYNCHRONIZE);
        (handle, GetLastError())
    };
    if handle.is_null() {
        return Err(io::Error::from_raw_os_error(error as i32));
    }
    // SAFETY: каждый успешный вызов возвращает новый дескриптор, в том числе
    // при открытии существующего объекта. В этом случае закрываем его сразу.
    let mutex = unsafe { OwnedHandle::from_raw_handle(handle) };
    if error == ERROR_ALREADY_EXISTS {
        return Ok(None);
    }
    Ok(Some(Guard { _mutex: mutex }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::Barrier;

    fn test_name() -> String {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        format!(
            r"Local\com.voicedictator.app.test.{}.{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        )
    }

    #[test]
    fn second_start_is_rejected_until_the_first_exits() {
        let name = test_name();
        let first = acquire_named(&name).unwrap().unwrap();
        assert!(acquire_named(&name).unwrap().is_none());
        assert!(acquire_named(&name).unwrap().is_none());
        drop(first);
        assert!(acquire_named(&name).unwrap().is_some());
    }

    #[test]
    fn simultaneous_starts_leave_exactly_one_instance() {
        let name = test_name();
        let start = Barrier::new(2);
        let attempt = || {
            start.wait();
            acquire_named(&name).unwrap()
        };
        let (one, two) = std::thread::scope(|scope| {
            let other = scope.spawn(attempt);
            (attempt(), other.join().unwrap())
        });
        assert_ne!(one.is_some(), two.is_some());
        assert!(acquire_named(&name).unwrap().is_none());
        drop((one, two));
        assert!(acquire_named(&name).unwrap().is_some());
    }
}
