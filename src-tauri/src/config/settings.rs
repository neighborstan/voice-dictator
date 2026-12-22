//! Save и Reset меняют применённые параметры и регистрацию в одной очереди
//! с хоткеем. Не держим блокировку состояния во время вызовов ОС и записи.

use std::sync::{Arc, Mutex, MutexGuard};

use serde_json::Value;
use tauri_plugin_global_shortcut::Shortcut;

use super::schema::{valid_threshold, AppConfig, MAX_DURATION_ERROR, SILENCE_THRESHOLD_ERROR};
use crate::hotkey::{parse_hotkey, Registrar};
use crate::state::SharedAppState;

const RELEASE_WARNING: &str =
    "An inactive shortcut is still reserved by the system. Try saving again or restart the app.";

/// Проверяем исходные числа до преобразования в u32/f32, в том числе
/// дробные секунды лимита и значения чуть выше порога, округляемые в 30.0.
pub(crate) fn from_command(input: Value) -> Result<AppConfig, String> {
    if !input["max_recording_duration_sec"]
        .as_u64()
        .is_some_and(|n| (10..=120).contains(&n))
    {
        return Err(MAX_DURATION_ERROR.into());
    }
    if !input["vad_silence_threshold_sec"]
        .as_f64()
        .is_some_and(valid_threshold)
    {
        return Err(SILENCE_THRESHOLD_ERROR.into());
    }
    serde_json::from_value(input)
        .map_err(|_| "Invalid settings. Check the fields and try again.".into())
}

struct Applied {
    config: AppConfig,
    // Настройка в файле не доказывает успешность регистрации при запуске.
    active: Option<Arc<Shortcut>>,
    // Если ОС отказала в освобождении, события этой регистрации игнорируются.
    pending_release: Vec<Shortcut>,
}

pub(crate) struct Settings(Mutex<Applied>);

impl Settings {
    pub(crate) fn new(config: AppConfig) -> Self {
        Self(Mutex::new(Applied {
            config,
            active: None,
            pending_release: Vec::new(),
        }))
    }

    fn lock(&self) -> MutexGuard<'_, Applied> {
        self.0.lock().expect("settings mutex poisoned")
    }

    pub(crate) fn current(&self) -> AppConfig {
        self.lock().config.clone()
    }

    /// Не регистрирует сочетание повторно (в том числе при конфликте на старте)
    /// и не сохраняет открытые в окне черновики параметров диктовки.
    pub(crate) fn set_appearance(
        &self,
        language: String,
        theme: String,
        persist: impl FnOnce(&AppConfig) -> Result<(), String>,
    ) -> Result<AppConfig, String> {
        let mut next = self.current();
        next.ui_language = language;
        next.theme = theme;
        next.validate_appearance()?;
        persist(&next)?;
        self.lock().config.clone_from(&next);
        Ok(next)
    }

    pub(crate) fn register_initial(&self, registry: &impl Registrar) -> Result<(), String> {
        let shortcut = parse_hotkey(&self.current().hotkey)?;
        registry.register(shortcut)?;
        self.lock().active = Some(Arc::new(shortcut));
        Ok(())
    }

    pub(crate) fn binding_for(&self, key: Shortcut) -> Option<Arc<Shortcut>> {
        let state = self.lock();
        let active = state.active.as_ref()?;
        (active.as_ref() == &key).then(|| Arc::clone(active))
    }

    pub(crate) fn is_current(&self, binding: &Arc<Shortcut>) -> bool {
        self.lock()
            .active
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, binding))
    }

    fn release_unused(&self, registry: &impl Registrar, shortcut: Shortcut) -> bool {
        if registry.unregister(shortcut).is_ok() {
            return true;
        }
        tracing::warn!("Failed to release an inactive shortcut");
        self.lock().pending_release.push(shortcut);
        false
    }

    fn cancel_registration(
        &self,
        registry: &impl Registrar,
        shortcut: Shortcut,
        error: String,
    ) -> String {
        if self.release_unused(registry, shortcut) {
            error
        } else {
            format!("{error} {RELEASE_WARNING}")
        }
    }

    /// Вызывается на главном потоке. Новую комбинацию резервируем, пока
    /// прежняя ещё работает. До успешной записи менять обработчик нельзя.
    pub(crate) fn apply(
        &self,
        shared: &SharedAppState,
        registry: &impl Registrar,
        mut desired: AppConfig,
        mut persist: impl FnMut(&AppConfig) -> Result<(), String>,
    ) -> Result<Option<&'static str>, String> {
        desired.hotkey = desired.hotkey.trim().to_owned();
        let key = desired.validate()?;
        let (previous, binding) = {
            let state = self.lock();
            (state.config.clone(), state.active.clone())
        };
        let replace = binding.as_deref() != Some(&key);
        if replace {
            shared.ensure_hotkey_change_allowed()?;
        }

        let pending = std::mem::take(&mut self.lock().pending_release);
        for unused in pending {
            self.release_unused(registry, unused);
        }
        if replace {
            if self.lock().pending_release.contains(&key) {
                return Err(RELEASE_WARNING.into());
            }
            registry.register(key)?;
        }

        if let Err(error) = persist(&desired) {
            return Err(if replace {
                self.cancel_registration(registry, key, error)
            } else {
                error
            });
        }

        if let Some(old) = binding.filter(|_| replace) {
            if let Err(error) = registry.unregister(*old) {
                // Регистрация осталась прежней. Откатываем файл, затем снимаем
                // кандидата. Если отказали обе операции, файл уже содержит
                // новые параметры, поэтому активируем только новую комбинацию.
                if persist(&previous).is_ok() {
                    return Err(self.cancel_registration(registry, key, error));
                }
                tracing::error!("Failed to release previous hotkey and roll back settings file");
                self.lock().pending_release.push(*old);
            }
        }

        shared.set_recording_mode(desired.recording_mode.clone());
        let mut state = self.lock();
        state.config = desired;
        if replace {
            state.active = Some(Arc::new(key));
        }
        Ok((!state.pending_release.is_empty()).then_some(RELEASE_WARNING))
    }
}

#[cfg(test)]
mod tests;
