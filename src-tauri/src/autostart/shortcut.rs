//! Ярлык текущего пользователя. Чтение не ищет и не запускает его цель.
use std::ffi::OsString;
use std::fs::File;
use std::io;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use windows::core::{Interface, HSTRING};
use windows::Win32::Foundation::{MAX_PATH, RPC_E_CHANGED_MODE};
use windows::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
    FILE_SHARE_READ,
};
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoTaskMemFree, CoUninitialize, IPersistFile,
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, STGM_READ, STGM_SHARE_DENY_WRITE,
};
use windows::Win32::UI::Shell::{
    FOLDERID_Startup, IShellLinkW, SHGetKnownFolderPath, ShellLink, KF_FLAG_DONT_VERIFY,
    SLGP_RAWPATH,
};

use super::ARGUMENT;

const FILE_NAME: &str = "Voice Dictator.lnk";
const DESCRIPTION: &str = "Voice Dictator (autostart)";

struct Apartment;

impl Drop for Apartment {
    fn drop(&mut self) {
        // SAFETY: для каждого успешного CoInitializeEx, включая S_FALSE, на том же потоке.
        unsafe { CoUninitialize() };
    }
}

fn init_com() -> io::Result<Option<Apartment>> {
    // SAFETY: режим уже инициализированного потока не меняем.
    let result = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
    if result == RPC_E_CHANGED_MODE {
        return Ok(None);
    }
    result.ok()?;
    Ok(Some(Apartment))
}

/// Путь из профиля Windows без создания или проверки папки автозагрузки.
pub(super) fn startup_link() -> io::Result<PathBuf> {
    let _com = init_com()?;
    // SAFETY: Windows выделяет строку для текущего пользователя. Копируем до освобождения.
    let folder = unsafe {
        let value = SHGetKnownFolderPath(&FOLDERID_Startup, KF_FLAG_DONT_VERIFY, None)?;
        let folder = OsString::from_wide(value.as_wide());
        CoTaskMemFree(Some(value.0.cast()));
        folder
    };
    Ok(PathBuf::from(folder).join(FILE_NAME))
}

fn with_link<T>(
    action: impl FnOnce(&IShellLinkW, &IPersistFile) -> io::Result<T>,
) -> io::Result<T> {
    let _com = init_com()?;
    // SAFETY: оба интерфейса освобождаются раньше COM на создавшем их потоке.
    let shell: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)? };
    let file = shell.cast()?;
    action(&shell, &file)
}

fn conflict() -> io::Error {
    io::ErrorKind::AlreadyExists.into()
}

fn text(buffer: &[u16]) -> io::Result<OsString> {
    let end = buffer.iter().position(|&c| c == 0).ok_or_else(conflict)?;
    Ok(OsString::from_wide(&buffer[..end]))
}

/// Возвращает None только при отсутствии файла. Чужой ярлык даёт AlreadyExists.
pub(super) fn read(link: &Path) -> io::Result<Option<PathBuf>> {
    // Удерживаем файл до конца чтения, не следуем по точкам повторной обработки.
    let handle = match File::options()
        .read(true)
        .share_mode(FILE_SHARE_READ.0)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT.0 | FILE_FLAG_BACKUP_SEMANTICS.0)
        .open(link)
    {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        other => other?,
    };
    let metadata = handle.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT.0 != 0 {
        return Err(conflict());
    }
    with_link(|shell, file| {
        let mut buffer = [0; MAX_PATH as usize];
        // SAFETY: буфер передаётся вместе с длиной. RAWPATH читает сохранённый путь
        // без Resolve, даже если пользователь уже переместил Portable.
        unsafe {
            file.Load(&HSTRING::from(link), STGM_READ | STGM_SHARE_DENY_WRITE)
                .map_err(|_| conflict())?;
            shell.GetDescription(&mut buffer).map_err(|_| conflict())?;
            if text(&buffer)? != DESCRIPTION {
                return Err(conflict());
            }
            shell.GetArguments(&mut buffer).map_err(|_| conflict())?;
            if text(&buffer)? != ARGUMENT {
                return Err(conflict());
            }
            shell
                .GetPath(&mut buffer, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32)
                .map_err(|_| conflict())?;
        }
        let target = PathBuf::from(text(&buffer)?);
        if !target.is_absolute() {
            return Err(conflict());
        }
        Ok(Some(target))
    })
}

/// Создаёт ярлык или заменяет его после сверки с ожидаемой предыдущей целью.
pub(super) fn write(link: &Path, target: &Path, replace: Option<&Path>) -> io::Result<()> {
    let directory = link.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let working = target.parent().ok_or(io::ErrorKind::InvalidInput)?;
    if !target.is_absolute() || target.as_os_str().as_encoded_bytes().contains(&0) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    // В новом профиле папка Startup может ещё не существовать.
    if replace.is_none() {
        std::fs::create_dir_all(directory)?;
    }
    // В той же папке, но без расширения .lnk до завершения записи и проверки.
    let temporary = tempfile::Builder::new()
        .suffix(".tmp")
        .tempfile_in(directory)?
        .into_temp_path();
    with_link(|shell, file| {
        // SAFETY: HSTRING сохраняет UTF-16 и завершающий ноль на время каждого вызова.
        unsafe {
            shell.SetPath(&HSTRING::from(target))?;
            shell.SetWorkingDirectory(&HSTRING::from(working))?;
            shell.SetDescription(&HSTRING::from(DESCRIPTION))?;
            shell.SetArguments(&HSTRING::from(ARGUMENT))?;
            file.Save(&HSTRING::from(temporary.as_os_str()), true)?;
        }
        Ok(())
    })?;
    if read(&temporary)?.as_deref() != Some(target) {
        return Err(io::ErrorKind::InvalidData.into());
    }
    if let Some(expected) = replace {
        // Повторная сверка непосредственно перед атомарной заменой.
        if read(link)?.as_deref() != Some(expected) {
            return Err(conflict());
        }
        temporary.persist(link)?;
    } else {
        temporary.persist_noclobber(link)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::{fs, io, path::Path};

    use super::{read, text, with_link, write, ARGUMENT, DESCRIPTION, FILE_NAME};
    use windows::core::HSTRING;
    use windows::Win32::Foundation::MAX_PATH;
    use windows::Win32::System::Com::STGM_READ;

    #[test]
    fn test_shortcut_round_trip_preserves_unicode_and_working_directory() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let link = dir.path().join(FILE_NAME);
        let folder = dir.path().join("Мои программы");
        fs::create_dir(&folder)?;
        let exe = folder.join("Голос 你好.exe");
        fs::write(&exe, b"fixture")?;

        assert_eq!(read(&link)?, None);
        write(&link, &exe, None)?;
        assert_eq!(read(&link)?, Some(exe));
        with_link(|shell, file| {
            let mut buffer = [0; MAX_PATH as usize];
            // SAFETY: читаем только созданный в этом тесте ярлык.
            unsafe {
                file.Load(&HSTRING::from(link.as_path()), STGM_READ)?;
                shell.GetWorkingDirectory(&mut buffer)?;
            }
            assert_eq!(Path::new(&text(&buffer)?), folder);
            Ok(())
        })
    }

    #[test]
    fn test_shortcut_target_moved_or_missing_keeps_stored_path() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let link = dir.path().join(FILE_NAME);
        let original = dir.path().join("old.exe");
        let moved = dir.path().join("new.exe");
        fs::write(&original, b"fixture")?;
        write(&link, &original, None)?;

        fs::rename(&original, &moved)?;
        assert_eq!(read(&link)?.as_ref(), Some(&original));
        fs::remove_file(&moved)?;
        assert_eq!(read(&link)?, Some(original));
        Ok(())
    }

    #[test]
    fn test_shortcut_replacement_requires_exact_previous_target() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let link = dir.path().join(FILE_NAME);
        let first = dir.path().join("first.exe");
        let second = dir.path().join("second.exe");
        fs::write(&first, b"first")?;
        fs::write(&second, b"second")?;
        let conflict = io::ErrorKind::AlreadyExists;
        assert_eq!(
            write(&link, &second, Some(&first)).unwrap_err().kind(),
            conflict
        );
        assert_eq!(read(&link)?, None);
        write(&link, &first, None)?;
        assert_eq!(write(&link, &second, None).unwrap_err().kind(), conflict);
        write(&link, &second, Some(&first))?;
        assert_eq!(
            write(&link, &first, Some(&first)).unwrap_err().kind(),
            conflict
        );
        assert_eq!(read(&link)?, Some(second));
        assert_eq!(fs::read_dir(dir.path())?.count(), 3);
        Ok(())
    }

    #[test]
    fn test_shortcut_corrupt_or_unmanaged_is_preserved() -> io::Result<()> {
        let dir = tempfile::tempdir()?;
        let link = dir.path().join(FILE_NAME);
        let exe = dir.path().join("fixture.exe");
        fs::write(&exe, b"fixture")?;
        let check = || -> io::Result<()> {
            let original = fs::read(&link)?;
            let conflict = io::ErrorKind::AlreadyExists;
            assert_eq!(read(&link).unwrap_err().kind(), conflict);
            assert_eq!(write(&link, &exe, Some(&exe)).unwrap_err().kind(), conflict);
            assert_eq!(fs::read(&link)?, original);
            Ok(())
        };
        fs::write(&link, b"not a shell link")?;
        check()?;
        for (marker, args) in [("Other", ARGUMENT), (DESCRIPTION, "--autostart extra")] {
            with_link(|shell, file| {
                // SAFETY: записываем только вымышленную цель в каталоге теста.
                unsafe {
                    shell.SetPath(&HSTRING::from(exe.as_path()))?;
                    shell.SetDescription(&HSTRING::from(marker))?;
                    shell.SetArguments(&HSTRING::from(args))?;
                    file.Save(&HSTRING::from(link.as_path()), true)?;
                }
                Ok(())
            })?;
            check()?;
        }
        Ok(())
    }
}
