//! Связь между главным окном, сеансом и параметрами интерфейса.
pub(crate) mod sizing;
#[cfg(windows)]
pub(crate) use sizing::text_scale;

use std::sync::atomic::Ordering;

use tauri::{
    AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    WindowEvent,
};

use crate::config::schema::AppConfig;
use crate::config::settings::Settings;
use crate::hotkey::ShortcutCapture;
use crate::pipeline::{Origin, PipelineState};
use crate::state::{AppEvent, AppState, SharedAppState};

const WORKSPACE: &str = "settings";
const DENIED: &str = "Unavailable in this window";

pub(crate) fn background(theme: &str) -> tauri::window::Color {
    if theme == "light" {
        tauri::window::Color(238, 242, 246, 255)
    } else {
        tauri::window::Color(64, 75, 90, 255)
    }
}

pub(crate) fn require_main(window: &WebviewWindow) -> Result<(), String> {
    (window.label() == WORKSPACE)
        .then_some(())
        .ok_or_else(|| DENIED.into())
}

pub(crate) fn require_content(window: &WebviewWindow) -> Result<(), String> {
    matches!(window.label(), WORKSPACE | "result")
        .then_some(())
        .ok_or_else(|| DENIED.into())
}

pub(crate) fn show_main<R: Runtime>(app: &AppHandle<R>, section: &str) -> Result<(), String> {
    if let Some(window) = app.get_webview_window(WORKSPACE) {
        window.unminimize().map_err(|e| e.to_string())?;
        window.show().map_err(|e| e.to_string())?;
        if !section.is_empty() {
            app.emit_to(WORKSPACE, "navigate", section)
                .map_err(|e| e.to_string())?;
        }
        if window.set_focus().is_err() {
            tracing::warn!("could not focus the workspace");
        }
        return Ok(());
    }

    let route = match section {
        "api" => "/settings?section=api",
        "record" => "/settings?section=record",
        _ => "/settings",
    };
    let size = sizing::MAIN.for_app(app);
    let window = WebviewWindowBuilder::new(app, WORKSPACE, WebviewUrl::App(route.into()))
        .title("Voice Dictator")
        .background_color(background(&app.state::<Settings>().current().theme))
        .inner_size(size.initial.width, size.initial.height)
        .min_inner_size(size.minimum.width, size.minimum.height)
        .decorations(false)
        .resizable(true)
        .center()
        .build()
        .map_err(|e| e.to_string())?;
    let handle = app.clone();
    window.on_window_event(move |event| {
        if matches!(
            event,
            WindowEvent::Focused(false)
                | WindowEvent::CloseRequested { .. }
                | WindowEvent::Destroyed
        ) {
            handle.state::<ShortcutCapture>().set(false);
        }
        if let WindowEvent::CloseRequested { api, .. } = event {
            api.prevent_close();
            if let Some(main) = handle.get_webview_window(WORKSPACE) {
                let _ = main.hide();
            }
        }
    });
    Ok(())
}

pub(crate) fn config_changed<R: Runtime>(app: &AppHandle<R>) {
    for label in [WORKSPACE, "result"] {
        let _ = app.emit_to(label, "config-changed", ());
    }
    if let Some(window) = app.get_webview_window("result") {
        let ru = app.state::<Settings>().current().ui_language == "ru";
        let _ = window.set_title(if ru {
            "Voice Dictator — Результат"
        } else {
            "Voice Dictator — Result"
        });
    }
    crate::tray::update_tray(app, app.state::<SharedAppState>().current_state());
    crate::indicator::refresh(app);
}

#[tauri::command]
pub(crate) fn set_appearance(
    window: WebviewWindow,
    language: String,
    theme: String,
    settings: tauri::State<'_, Settings>,
) -> Result<AppConfig, String> {
    require_content(&window)?;
    let saved = settings.set_appearance(language, theme, |cfg| {
        crate::config::storage::save_config(cfg).map_err(|e| e.to_string())
    })?;
    config_changed(window.app_handle());
    Ok(saved)
}

#[tauri::command]
pub(crate) fn set_shortcut_capture(
    window: WebviewWindow,
    active: bool,
    state: tauri::State<'_, SharedAppState>,
    capture: tauri::State<'_, ShortcutCapture>,
) -> Result<(), String> {
    require_main(&window)?;
    if active {
        state.ensure_hotkey_change_allowed()?;
        if !window.is_focused().unwrap_or(false) {
            return Err("Focus the shortcut editor first".into());
        }
    }
    capture.set(active);
    Ok(())
}

pub(crate) fn session_changed<R: Runtime>(app: &AppHandle<R>) {
    let _ = app.emit_to(WORKSPACE, "session-changed", ());
}

#[derive(serde::Serialize)]
pub(crate) struct SessionView {
    id: u64,
    stage: &'static str,
    elapsed_ms: u64,
    level: f32,
    can_cancel: bool,
}

fn visible_stage(state: AppState, edit: bool) -> &'static str {
    match state {
        AppState::Idle => "idle",
        AppState::Recording => "recording",
        AppState::Error => "error",
        AppState::Enhancing | AppState::Pasting if edit => "editing",
        _ => "transcribing",
    }
}

fn snapshot<R: Runtime>(app: &AppHandle<R>) -> SessionView {
    let pipeline = app.state::<PipelineState>();
    let stage = app.state::<SharedAppState>().current_state();
    SessionView {
        id: pipeline.session_id(),
        stage: visible_stage(stage, pipeline.enhance_enabled.load(Ordering::Relaxed)),
        elapsed_ms: pipeline.elapsed_ms(),
        level: pipeline.level(),
        can_cancel: pipeline.can_cancel(stage),
    }
}

#[tauri::command]
pub(crate) fn get_session(window: WebviewWindow) -> Result<SessionView, String> {
    require_main(&window)?;
    Ok(snapshot(window.app_handle()))
}

fn action_for(action: &str, id: u64, current: &SessionView) -> Option<AppEvent> {
    if current.id != id {
        return None;
    }
    match action {
        "start" if current.stage == "idle" => Some(AppEvent::StartRecording),
        "stop" if current.stage == "recording" => Some(AppEvent::StopRecording),
        "cancel" if current.can_cancel => Some(AppEvent::Cancel),
        _ => None,
    }
}

#[tauri::command]
pub(crate) fn control_session(
    window: WebviewWindow,
    action: String,
    session_id: u64,
) -> Result<SessionView, String> {
    require_main(&window)?;
    let app = window.app_handle();
    let current = snapshot(app);
    let command = action_for(&action, session_id, &current).ok_or("Session changed")?;
    crate::dispatch_from(app, command, Origin::Window);
    Ok(snapshot(app))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disabled_edit_never_shows_editing_or_pasting() {
        for stage in [AppState::Enhancing, AppState::Pasting] {
            assert_eq!(visible_stage(stage, false), "transcribing");
            assert_eq!(visible_stage(stage, true), "editing");
        }
    }

    #[test]
    fn stale_commands_cannot_stop_a_different_session_or_cancel_paste() {
        let mut now = SessionView {
            id: 8,
            stage: "recording",
            elapsed_ms: 10,
            level: 0.0,
            can_cancel: true,
        };
        assert_eq!(action_for("stop", 7, &now), None);
        assert_eq!(action_for("stop", 8, &now), Some(AppEvent::StopRecording));
        assert_eq!(action_for("start", 8, &now), None);
        now.stage = "editing";
        now.can_cancel = false;
        assert_eq!(action_for("stop", 8, &now), None);
        assert_eq!(action_for("cancel", 8, &now), None);
    }
}
