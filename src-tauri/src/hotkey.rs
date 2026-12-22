use std::sync::{Arc, Mutex};

use tauri::{AppHandle, Emitter, Manager, Runtime};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::config::settings::Settings;
use crate::state::SharedAppState;

/// Срабатывание уже зарегистрированного сочетания при назначении клавиш.
/// После закрытия редактора поглощаем повторы вплоть до отпускания.
#[derive(Default)]
pub(crate) struct ShortcutCapture(Mutex<Capture>);

#[derive(Default)]
struct Capture {
    active: bool,
    held: Option<Arc<Shortcut>>,
}

#[derive(Debug, PartialEq, Eq)]
enum Target {
    Dictation,
    Editor,
    Ignored,
}

impl ShortcutCapture {
    pub(crate) fn set(&self, active: bool) {
        self.0.lock().expect("capture lock").active = active;
    }

    fn route(&self, key: &Arc<Shortcut>, pressed: bool) -> Target {
        let mut capture = self.0.lock().expect("capture lock");
        // Если пользователь переназначил сочетание при удержании, ОС уже
        // не пришлёт отпускание прежней регистрации.
        if capture
            .held
            .as_ref()
            .is_some_and(|held| Arc::ptr_eq(held, key))
        {
            if !pressed {
                capture.held = None;
            }
            return Target::Ignored;
        }
        capture.held = None;
        if capture.active && pressed {
            capture.held = Some(Arc::clone(key));
            return Target::Editor;
        }
        Target::Dictation
    }
}

pub(crate) fn parse_hotkey(value: &str) -> Result<Shortcut, String> {
    let shortcut: Shortcut = value
        .trim()
        .parse()
        .map_err(|_| "Invalid hotkey. Try a combination such as Ctrl+Shift+S.".to_string())?;
    // global-hotkey 0.7.0 регистрирует NumpadEqual как VK_E на Windows.
    #[cfg(windows)]
    if shortcut.key == tauri_plugin_global_shortcut::Code::NumpadEqual {
        return Err("Numpad Equal is not supported on Windows. Choose another key.".into());
    }
    #[cfg(windows)]
    if shortcut.key == tauri_plugin_global_shortcut::Code::KeyV
        && shortcut.mods == tauri_plugin_global_shortcut::Modifiers::CONTROL
    {
        return Err("Ctrl+V is used to paste dictated text. Choose another hotkey.".into());
    }
    Ok(shortcut)
}

/// Тестовый регистратор работает в памяти и не захватывает клавиши ОС.
pub(crate) trait Registrar {
    fn register(&self, shortcut: Shortcut) -> Result<(), String>;
    fn unregister(&self, shortcut: Shortcut) -> Result<(), String>;
}

impl<R: Runtime> Registrar for AppHandle<R> {
    fn register(&self, shortcut: Shortcut) -> Result<(), String> {
        self.global_shortcut().register(shortcut).map_err(|_| {
            "Could not register the hotkey. It may already be in use. Try another combination."
                .into()
        })
    }

    fn unregister(&self, shortcut: Shortcut) -> Result<(), String> {
        self.global_shortcut()
            .unregister(shortcut)
            .map_err(|_| "The system could not release the hotkey.".into())
    }
}

/// Плагин вызывает обработчик под своей блокировкой. Не обращаемся к его
/// реестру из callback. Активность сочетания проверяем и при приёме, и при
/// обработке события. Отпускание в Windows приходит из отдельного потока.
pub fn on_shortcut_event<R: Runtime>(
    app: &AppHandle<R>,
    shortcut: &Shortcut,
    event: tauri_plugin_global_shortcut::ShortcutEvent,
) {
    let Some(binding) = app.state::<Settings>().binding_for(*shortcut) else {
        return;
    };
    let handle = app.clone();
    let pressed = event.state == ShortcutState::Pressed;
    if let Err(error) = app.run_on_main_thread(move || {
        if !handle.state::<Settings>().is_current(&binding) {
            return;
        }
        match handle.state::<ShortcutCapture>().route(&binding, pressed) {
            Target::Editor => {
                let key = handle.state::<Settings>().current().hotkey;
                let _ = handle.emit_to("settings", "shortcut-captured", key);
                return;
            }
            Target::Ignored => return,
            Target::Dictation => {}
        }
        let shared = handle.state::<SharedAppState>();
        if let Some(command) = shared.hotkey_event(pressed) {
            tracing::debug!(event = ?command, "hotkey event dispatched");
            crate::dispatch_from(&handle, command, crate::pipeline::Origin::Hotkey);
        }
    }) {
        tracing::error!(%error, "failed to dispatch hotkey event");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn taking_a_shortcut_never_starts_dictation_on_repeat_or_release() {
        let capture = ShortcutCapture::default();
        let key = Arc::new(parse_hotkey("Ctrl+Shift+S").unwrap());
        capture.set(true);
        assert_eq!(capture.route(&key, true), Target::Editor);
        capture.set(false);
        assert_eq!(capture.route(&key, true), Target::Ignored);
        assert_eq!(capture.route(&key, false), Target::Ignored);
        assert_eq!(capture.route(&key, true), Target::Dictation);
        assert_eq!(capture.route(&key, false), Target::Dictation);
    }

    #[test]
    fn stale_hold_is_not_shared_with_a_new_registration() {
        let capture = ShortcutCapture::default();
        let key = parse_hotkey("Ctrl+Shift+S").unwrap();
        capture.set(true);
        assert_eq!(capture.route(&Arc::new(key), true), Target::Editor);
        capture.set(false);
        assert_eq!(capture.route(&Arc::new(key), true), Target::Dictation);
    }
}
