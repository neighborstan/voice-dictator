use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::config::settings::Settings;
use crate::state::SharedAppState;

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
        let shared = handle.state::<SharedAppState>();
        if let Some(command) = shared.hotkey_event(pressed) {
            tracing::debug!(event = ?command, "hotkey event dispatched");
            crate::dispatch_and_update(&handle, command);
        }
    }) {
        tracing::error!(%error, "failed to dispatch hotkey event");
    }
}
