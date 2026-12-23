//! У автозагрузки один источник состояния — ярлык текущего пользователя.
//! В конфигурации нет копии флага, которая могла бы отменить ручное удаление.
mod shortcut;

use std::io;
use std::path::{Path, PathBuf};

use semver::Version;

pub(crate) const ARGUMENT: &str = "--autostart";
const OCCUPIED: &str = "Windows startup shortcut is occupied";
const FAILED: &str = "Could not change Windows startup";
const RESTORE_FAILED: &str = "Could not restore Windows startup";

struct Location {
    link: PathBuf,
    exe: PathBuf,
}

impl Location {
    fn current() -> io::Result<Self> {
        let exe = std::env::current_exe()?;
        Ok(Self {
            link: shortcut::startup_link()?,
            // ShellLink не принимает префикс \\?\ даже для коротких локальных путей.
            exe: dunce::simplified(&exe).to_owned(),
        })
    }

    fn status(&self) -> io::Result<&'static str> {
        Ok(match shortcut::read(&self.link)? {
            None => "disabled",
            Some(path) if same_path(&path, &self.exe) => "enabled",
            Some(_) => "other",
        })
    }

    fn set(self, enable: bool) -> io::Result<Option<Undo>> {
        let before = match shortcut::read(&self.link) {
            // Сброс настроек касается только нашей копии.
            Err(e) if !enable && e.kind() == io::ErrorKind::AlreadyExists => return Ok(None),
            other => other?,
        };
        let ours = before.as_ref().is_some_and(|p| same_path(p, &self.exe));
        if enable == ours {
            return Ok(None);
        }
        let after = enable.then_some(self.exe);
        replace(&self.link, before.as_deref(), after.as_deref())?;
        Ok(Some(Undo {
            link: self.link,
            before,
            after,
        }))
    }

    fn refresh(&self, version: &str) -> io::Result<()> {
        let Some(old) = shortcut::read(&self.link)? else {
            return Ok(());
        };
        if !same_path(&old, &self.exe) && can_follow(&old, &self.exe, version) {
            shortcut::write(&self.link, &self.exe, Some(&old))?;
        }
        Ok(())
    }
}

fn same_path(a: &Path, b: &Path) -> bool {
    a.as_os_str().eq_ignore_ascii_case(b.as_os_str())
}

pub(crate) fn status() -> &'static str {
    match Location::current().and_then(|location| location.status()) {
        Ok(status) => status,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => "conflict",
        Err(_) => "unavailable",
    }
}

fn replace(link: &Path, before: Option<&Path>, after: Option<&Path>) -> io::Result<()> {
    if let Some(target) = after {
        return shortcut::write(link, target, before);
    }
    if before.is_none() || shortcut::read(link)?.as_deref() != before {
        return Err(io::ErrorKind::AlreadyExists.into());
    }
    std::fs::remove_file(link)
}

struct Undo {
    link: PathBuf,
    before: Option<PathBuf>,
    after: Option<PathBuf>,
}

/// Settings может вызвать persist повторно для отката JSON при отказе
/// освобождения старого сочетания. Решение об откате ярлыка принимаем
/// по итоговому результату всей операции.
pub(crate) struct Change {
    requested: Option<bool>,
    undo: Option<Undo>,
}

impl Change {
    pub(crate) fn new(requested: Option<bool>) -> Self {
        Self {
            requested,
            undo: None,
        }
    }

    pub(crate) fn apply_once(&mut self) -> Result<(), String> {
        self.apply_with(Location::current)
    }

    fn apply_with(
        &mut self,
        location: impl FnOnce() -> io::Result<Location>,
    ) -> Result<(), String> {
        if let Some(enable) = self.requested.take() {
            self.undo = location().and_then(|path| path.set(enable)).map_err(|e| {
                tracing::warn!(kind = ?e.kind(), "could not change Windows startup");
                if e.kind() == io::ErrorKind::AlreadyExists {
                    OCCUPIED
                } else {
                    FAILED
                }
            })?;
        }
        Ok(())
    }

    pub(crate) fn finish<T>(self, result: Result<T, String>) -> Result<T, String> {
        if let (Err(_), Some(update)) = (&result, self.undo) {
            if let Err(e) = replace(
                &update.link,
                update.after.as_deref(),
                update.before.as_deref(),
            ) {
                tracing::error!(kind = ?e.kind(), "could not restore Windows startup");
                return Err(RESTORE_FAILED.into());
            }
        }
        result
    }
}

fn portable_version(exe: &Path) -> Option<Version> {
    let name = exe.file_name()?.to_str()?;
    let version = name
        .strip_prefix("Voice Dictator-")?
        .strip_suffix("-win-x64-Portable.exe")?;
    let version = Version::parse(version).ok()?;
    (version.pre.is_empty() && version.build.is_empty()).then_some(version)
}

fn can_follow(old: &Path, current: &Path, version: &str) -> bool {
    let (Some(previous), Some(next)) = (portable_version(old), portable_version(current)) else {
        return false;
    };
    if next.to_string() != version || next < previous {
        return false;
    }
    // Не перехватываем работающую копию в другой папке. Недоступный
    // диск или отказ доступа также не доказывают, что цель удалена.
    let same_folder = old
        .parent()
        .zip(current.parent())
        .is_some_and(|(a, b)| same_path(a, b));
    (next > previous && same_folder) || matches!(old.try_exists(), Ok(false))
}

pub(crate) fn on_launch() -> bool {
    let at_login = std::env::args_os().skip(1).any(|arg| arg == ARGUMENT);
    if !at_login && !cfg!(debug_assertions) && option_env!("VOICE_DICTATOR_PREVIEW").is_none() {
        let result =
            Location::current().and_then(|location| location.refresh(env!("CARGO_PKG_VERSION")));
        if let Err(e) = result {
            tracing::warn!(kind = ?e.kind(), "could not refresh Windows startup shortcut");
        }
    }
    at_login
}

#[cfg(test)]
mod tests;
