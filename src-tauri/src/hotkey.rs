use tauri::{AppHandle, Manager, Runtime};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

use crate::state::SharedAppState;

/// Регистрирует глобальный хоткей из строки конфига.
///
/// При ошибке парсинга или регистрации возвращает описание проблемы.
/// Приложение продолжит работать через tray-меню (fallback).
pub fn register_hotkey<R: Runtime>(app: &AppHandle<R>, hotkey_str: &str) -> Result<(), String> {
    let shortcut: Shortcut = hotkey_str
        .parse()
        .map_err(|e| format!("invalid hotkey \"{}\": {}", hotkey_str, e))?;

    app.global_shortcut()
        .register(shortcut)
        .map_err(|e| format!("failed to register hotkey \"{}\": {}", hotkey_str, e))?;

    tracing::info!(hotkey = %hotkey_str, "global hotkey registered");
    Ok(())
}

/// Передаёт оба события клавиш в ту же очередь, что и команды трея и таймера.
pub fn on_shortcut_event<R: Runtime>(
    app: &AppHandle<R>,
    _shortcut: &Shortcut,
    event: tauri_plugin_global_shortcut::ShortcutEvent,
) {
    // В Windows уведомление об отпускании приходит из другого потока.
    let handle = app.clone();
    let pressed = event.state == ShortcutState::Pressed;
    if let Err(error) = app.run_on_main_thread(move || {
        let shared = handle.state::<SharedAppState>();
        if let Some(command) = shared.hotkey_event(pressed) {
            tracing::debug!(event = ?command, "hotkey event dispatched");
            crate::dispatch_and_update(&handle, command);
        }
    }) {
        tracing::error!(%error, "failed to dispatch hotkey event");
    }
}
