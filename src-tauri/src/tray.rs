//! Команды и подписи системного меню и панели Voice Dictator формирует одна модель.
#[cfg(windows)]
pub(crate) mod geometry;
mod icon;
mod model;
#[cfg(windows)]
mod panel;

use crate::config::{key_check::KeyCheck, settings::Settings};
use crate::pipeline::{PipelineState, ResultText};
use crate::state::{AppEvent, AppState, SharedAppState};
use model::{choose, exit_decision, Exit, Snapshot};
use std::sync::atomic::Ordering;
use tauri::{
    menu::{Menu, MenuBuilder, MenuItem, SubmenuBuilder},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, Runtime, WebviewWindow,
};

const TRAY_ID: &str = "main";
const PANEL: &str = "tray";

fn snapshot<R: Runtime>(app: &AppHandle<R>, state: AppState) -> Snapshot {
    let pipeline = app.state::<PipelineState>();
    let config = app.state::<Settings>().current();
    Snapshot {
        state,
        session: pipeline.session_id(),
        elapsed_ms: pipeline.elapsed_ms(),
        can_cancel: pipeline.can_cancel(state),
        editing: pipeline.enhance_enabled.load(Ordering::Relaxed),
        key: app.state::<KeyCheck>().access_status(),
        issue: if state == AppState::Idle {
            pipeline.last_issue()
        } else {
            None
        },
        has_review: app.state::<ResultText>().has_review(),
        language: config.ui_language,
        theme: config.theme,
        hotkey: config.hotkey,
    }
}

fn current<R: Runtime>(app: &AppHandle<R>) -> Snapshot {
    snapshot(app, app.state::<SharedAppState>().current_state())
}

/// При загрузке панели и на системах без событий трея работает нативное меню.
pub fn create_tray<R: Runtime>(manager: &impl Manager<R>) -> tauri::Result<()> {
    let app = manager.app_handle();
    let view = current(app);
    let menu = native_menu(app, &view)?;
    TrayIconBuilder::with_id(TRAY_ID)
        .icon(icon::for_state(view.icon_state()))
        .tooltip(view.tooltip())
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let Some((id, action)) = event.id().as_ref().split_once('/') else {
                return;
            };
            let Ok(session) = id.parse() else {
                return;
            };
            let view = current(app);
            if view.session != session {
                return;
            }
            if action == "confirm" {
                quit(app, &view, Some(session));
            } else if action != "continue" {
                act(app, &view, action);
            }
        })
        .on_tray_icon_event(|tray, event| {
            let app = tray.app_handle();
            match event {
                TrayIconEvent::Click {
                    button,
                    button_state,
                    ..
                } => match click(button, button_state) {
                    Click::Open => {
                        #[cfg(windows)]
                        {
                            crate::indicator::dismiss_docked(app);
                            panel::hide(app);
                        }
                        open(app, "");
                    }
                    Click::Menu => {
                        #[cfg(windows)]
                        panel::open(app);
                    }
                    Click::Ignore => {}
                },
                #[cfg(windows)]
                TrayIconEvent::Enter { .. } => panel::hover(app, true),
                #[cfg(windows)]
                TrayIconEvent::Leave { .. } => panel::hover(app, false),
                _ => {}
            }
        })
        .build(app)?;
    #[cfg(windows)]
    panel::setup(app);
    Ok(())
}

#[derive(PartialEq, Eq, Debug)]
enum Click {
    Open,
    Menu,
    Ignore,
}

fn click(button: MouseButton, state: MouseButtonState) -> Click {
    match (button, state) {
        (MouseButton::Left, MouseButtonState::Up) => Click::Open,
        (MouseButton::Right, MouseButtonState::Up) => Click::Menu,
        _ => Click::Ignore,
    }
}

/// Обновляем окна после фиксации поля назначения, без смены фокуса.
pub fn update_tray<R: Runtime>(app: &AppHandle<R>, state: AppState) {
    crate::workspace::session_changed(app);
    if let Err(error) = update(app, state) {
        tracing::warn!(%error,"failed to update tray");
    }
}

fn update<R: Runtime>(app: &AppHandle<R>, state: AppState) -> tauri::Result<()> {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return Ok(());
    };
    let view = snapshot(app, state);
    tray.set_icon(Some(icon::for_state(view.icon_state())))?;
    #[cfg(windows)]
    if panel::update(app, &view) {
        return Ok(());
    }
    tray.set_tooltip(Some(view.tooltip()))?;
    tray.set_menu(Some(native_menu(app, &view)?))
}

fn native_menu<R: Runtime>(app: &AppHandle<R>, view: &Snapshot) -> tauri::Result<Menu<R>> {
    let frame = view.frame(0, false);
    let ru = view.language == "ru";
    let id = |action: &str| format!("{}/{action}", view.session);
    let mut menu = MenuBuilder::new(app);
    let status = MenuItem::with_id(app, "status", frame.status, false, None::<&str>)?;
    menu = menu.item(&status);
    if let Some(issue) = &frame.issue {
        menu = menu
            .text(id("details"), issue.message())
            .text(id("dismiss"), choose(ru, "Dismiss", "Убрать"));
    }
    menu = menu.separator();
    for item in frame.items {
        if item.action == "quit" && view.busy() {
            let warning =
                MenuItem::with_id(app, "warning", view.exit_warning(), false, None::<&str>)?;
            let submenu = SubmenuBuilder::new(
                app,
                choose(ru, "Exit Voice Dictator?", "Выйти из приложения?"),
            )
            .item(&warning)
            .text(id("continue"), choose(ru, "Continue", "Продолжить"))
            .text(id("confirm"), choose(ru, "Exit", "Выйти"))
            .build()?;
            menu = menu.item(&submenu);
        } else {
            let item = MenuItem::with_id(
                app,
                id(item.action),
                item.label,
                !item.disabled,
                None::<&str>,
            )?;
            menu = menu.item(&item);
        }
    }
    menu.build()
}

fn open<R: Runtime>(app: &AppHandle<R>, section: &str) {
    if crate::show_main(app, section).is_err() {
        tracing::warn!("could not open workspace");
    }
}

// Принимаем только команды, которые доступны для текущего сеанса.
fn act<R: Runtime>(app: &AppHandle<R>, view: &Snapshot, action: &str) {
    if matches!(action, "dismiss" | "details") {
        let Some(issue) = &view.issue else {
            return;
        };
        if action == "details" {
            let section = if *issue == crate::notifications::DictationIssue::hotkey_unavailable() {
                "record"
            } else {
                "api"
            };
            open(app, section);
        } else {
            crate::pipeline::publish_issue(app, None);
            update_tray(app, view.state);
        }
        return;
    }
    if !view
        .frame(0, false)
        .items
        .iter()
        .any(|entry| entry.action == action && !entry.disabled)
    {
        return;
    }
    match action {
        "start" => crate::dispatch_and_update(app, AppEvent::StartRecording),
        "stop" => crate::dispatch_and_update(app, AppEvent::StopRecording),
        "cancel" => crate::dispatch_and_update(app, AppEvent::Cancel),
        "ack" => crate::dispatch_and_update(app, AppEvent::ErrorAcknowledged),
        "show" => open(app, ""),
        "key" => open(app, "api"),
        "review" => {
            open(app, "home");
            let _ = app.emit_to("settings", "show-result", ());
        }
        "settings" => open(app, "record"),
        "quit" => quit(app, view, None),
        _ => {}
    }
}

fn quit<R: Runtime>(app: &AppHandle<R>, view: &Snapshot, confirmed: Option<u64>) {
    match exit_decision(view.state, view.session, confirmed) {
        Exit::Ignore => {}
        Exit::Ask => {
            #[cfg(windows)]
            panel::confirm(app, view);
        }
        Exit::Now => app.exit(0),
        Exit::CancelSession => {
            crate::dispatch_and_update(app, AppEvent::Cancel);
            app.exit(0);
        }
        Exit::WaitForDelivery => {
            if app.state::<PipelineState>().quit_after_delivery() {
                update_tray(app, AppState::Pasting);
            } else {
                app.exit(0);
            }
        }
    }
}

/// Подписка готова. Только после этого скрываем нативное меню Windows.
#[tauri::command]
pub(crate) async fn get_tray<R: Runtime>(window: WebviewWindow<R>) {
    if window.label() != PANEL {
        return;
    }
    #[cfg(windows)]
    {
        let app = window.app_handle().clone();
        let _ = window.run_on_main_thread(move || panel::ready(&app));
    }
}

/// Размер сообщает только сама панель. Геометрия и проверка актуальности
/// выполняются на главном потоке, как и показ/скрытие соответствующего окна.
#[tauri::command]
pub(crate) async fn fit_popup<R: Runtime>(
    window: WebviewWindow<R>,
    revision: u64,
    width: f64,
    height: f64,
    scale: f64,
) {
    #[cfg(windows)]
    {
        let Some(size) = geometry::Measurement::new(width, height, scale) else {
            return;
        };
        let app = window.app_handle().clone();
        let fit = match window.label() {
            PANEL => panel::fit::<R>,
            crate::indicator::LABEL => crate::indicator::fit::<R>,
            _ => return,
        };
        let _ = window.run_on_main_thread(move || fit(&app, revision, size));
    }
    #[cfg(not(windows))]
    let _ = (window, revision, width, height, scale);
}

/// Действия из панели проверяются и исполняются в очереди событий приложения.
#[tauri::command]
pub(crate) async fn tray_action<R: Runtime>(
    window: WebviewWindow<R>,
    revision: u64,
    action: String,
) {
    if window.label() != PANEL {
        return;
    }
    #[cfg(windows)]
    {
        let app = window.app_handle().clone();
        let _ = window.run_on_main_thread(move || panel::action(&app, revision, &action));
    }
    #[cfg(not(windows))]
    let _ = (revision, action);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_a_release_opens_the_selected_surface() {
        assert_eq!(click(MouseButton::Left, MouseButtonState::Up), Click::Open);
        assert_eq!(click(MouseButton::Right, MouseButtonState::Up), Click::Menu);
        for button in [MouseButton::Left, MouseButton::Right, MouseButton::Middle] {
            assert_eq!(click(button, MouseButtonState::Down), Click::Ignore);
        }
        assert_eq!(
            click(MouseButton::Middle, MouseButtonState::Up),
            Click::Ignore
        );
    }
}
