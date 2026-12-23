//! Панель живёт в собственном окне. Индикатор не активируется даже при её открытии.
use std::sync::Mutex;
use tauri::{
    AppHandle, Emitter, Manager, PhysicalPosition, PhysicalSize, Runtime, WebviewUrl,
    WebviewWindow, WebviewWindowBuilder, WindowEvent,
};

use super::{
    current,
    geometry::{self, Dock, Measurement, Placement},
    model::Snapshot,
    PANEL, TRAY_ID,
};

#[derive(Default)]
struct State(Mutex<Popup>);

#[derive(Default)]
struct Popup {
    ready: bool,
    visible: bool,
    hovering: bool,
    revision: u64,
    session: u64,
    confirm: Option<u64>,
    layout: Option<Placement>,
}

impl Popup {
    fn next(&mut self, session: u64, busy: bool) -> Option<(u64, bool)> {
        if self.confirm.is_some_and(|id| id != session || !busy) {
            self.hide();
            return None;
        }
        self.revision += 1;
        self.visible = true;
        self.session = session;
        Some((self.revision, self.confirm.is_some()))
    }

    fn accepts(&self, revision: u64, session: u64) -> bool {
        self.ready && self.visible && self.revision == revision && self.session == session
    }

    fn hide(&mut self) {
        self.visible = false;
        self.confirm = None;
        self.layout = None;
    }

    fn measured(&self, revision: u64, size: Measurement) -> Option<Placement> {
        if !self.visible || self.revision != revision {
            return None;
        }
        let previous = self.layout?;
        let next = previous.measured(size);
        (next.window != previous.window).then_some(next)
    }
}

fn access<R: Runtime, T>(app: &AppHandle<R>, f: impl FnOnce(&mut Popup) -> T) -> T {
    let state = app.state::<State>();
    let mut popup = state.0.lock().expect("tray mutex poisoned");
    f(&mut popup)
}

pub(super) fn setup<R: Runtime>(app: &AppHandle<R>) {
    app.manage(State::default());
    let result = WebviewWindowBuilder::new(app, PANEL, WebviewUrl::App("/tray".into()))
        .title("Voice Dictator")
        .visible(false)
        .focused(false)
        .skip_taskbar(true)
        .decorations(false)
        .always_on_top(true)
        .transparent(true)
        .shadow(false)
        .resizable(false)
        .disable_drag_drop_handler()
        .inner_size(298.0, 226.0)
        .build();
    let Ok(window) = result else {
        tracing::warn!("custom tray unavailable, using native menu");
        return;
    };
    let handle = app.clone();
    window.on_window_event(move |event| match event {
        WindowEvent::Focused(false) => hide(&handle),
        WindowEvent::CloseRequested { api, .. } => {
            api.prevent_close();
            hide(&handle);
        }
        WindowEvent::Destroyed => fallback(&handle),
        _ => {}
    });
}

/// Нативное меню остаётся доступно, пока страница не подписалась на события.
pub(super) fn ready<R: Runtime>(app: &AppHandle<R>) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    if tray.set_menu(None::<tauri::menu::Menu<R>>).is_ok() {
        access(app, |p| p.ready = true);
        if access(app, |p| p.visible) {
            present(app, &current(app), false);
        }
    }
}

fn fallback<R: Runtime>(app: &AppHandle<R>) {
    access(app, |p| *p = Popup::default());
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let view = current(app);
    let _ = tray.set_tooltip(Some(view.tooltip()));
    if super::native_menu(app, &view)
        .and_then(|menu| tray.set_menu(Some(menu)))
        .is_err()
    {
        tracing::error!("could not restore native tray menu");
    }
}

pub(super) fn hide<R: Runtime>(app: &AppHandle<R>) {
    let was_visible = access(app, |p| {
        let was = p.visible;
        p.hide();
        was
    });
    if was_visible {
        if let Some(window) = app.get_webview_window(PANEL) {
            let _ = window.hide();
        }
    }
}

pub(super) fn open<R: Runtime>(app: &AppHandle<R>) {
    if !access(app, |p| p.ready) {
        return;
    }
    crate::indicator::dismiss_docked(app);
    access(app, |p| p.confirm = None);
    present(app, &current(app), true);
}

pub(super) fn confirm<R: Runtime>(app: &AppHandle<R>, view: &Snapshot) {
    access(app, |p| p.confirm = Some(view.session));
    present(app, view, false);
}

pub(super) fn hover<R: Runtime>(app: &AppHandle<R>, entered: bool) {
    let Some(tray) = app.tray_by_id(TRAY_ID) else {
        return;
    };
    let view = current(app);
    let custom =
        entered && (access(app, |p| p.visible) || crate::indicator::peek(app, view.status()));
    access(app, |p| p.hovering = custom);
    let _ = tray.set_tooltip((!custom).then(|| view.tooltip()));
}

/// Возвращает true только если дальнейшее обновление нативного меню не требуется.
pub(super) fn update<R: Runtime>(app: &AppHandle<R>, view: &Snapshot) -> bool {
    let (active, visible, hovering) = access(app, |p| (p.ready, p.visible, p.hovering));
    if !active {
        return false;
    }
    if !hovering {
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
            let _ = tray.set_tooltip(Some(view.tooltip()));
        }
    }
    if visible {
        present(app, view, false);
    }
    true
}

fn present<R: Runtime>(app: &AppHandle<R>, view: &Snapshot, focus: bool) {
    let Some((revision, confirm)) = access(app, |p| p.next(view.session, view.busy())) else {
        if let Some(window) = app.get_webview_window(PANEL) {
            let _ = window.hide();
        }
        return;
    };
    let frame = view.frame(revision, confirm);
    // Начальный размер до замера страницы, в том числе при холодном старте.
    let height = if confirm {
        152.
    } else {
        115. + 37. * (frame.items.len() - 1) as f64 + if frame.issue.is_some() { 102. } else { 0. }
    };
    let Some(window) = app.get_webview_window(PANEL) else {
        fallback(app);
        return;
    };
    let result = geometry::placement(app, Dock::Menu, 298., height).and_then(|layout| {
        position(&window, layout).ok()?;
        access(app, |p| p.layout = Some(layout));
        window.emit_to(PANEL, "tray-changed", frame).ok()?;
        if focus {
            window.show().ok()?;
            window.set_focus().ok()?;
        }
        Some(())
    });
    if result.is_none() {
        tracing::warn!("custom tray failed, restoring native menu");
        hide(app);
        fallback(app);
    }
}

fn position<R: Runtime>(window: &WebviewWindow<R>, layout: Placement) -> tauri::Result<()> {
    let bounds = layout.window;
    window.set_position(PhysicalPosition::new(bounds.x, bounds.y))?;
    window.set_size(PhysicalSize::new(bounds.width as u32, bounds.height as u32))
}

pub(super) fn fit<R: Runtime>(app: &AppHandle<R>, revision: u64, size: Measurement) {
    let Some(layout) = access(app, |p| p.measured(revision, size)) else {
        return;
    };
    if let Some(window) = app.get_webview_window(PANEL) {
        // Если ОС отказала в изменении размера, в панели остаётся прокрутка.
        if position(&window, layout).is_ok() {
            access(app, |p| p.layout = Some(layout));
        }
    }
}

pub(super) fn action<R: Runtime>(app: &AppHandle<R>, revision: u64, action: &str) {
    let view = current(app);
    let (accepted, confirmation) = access(app, |p| (p.accepts(revision, view.session), p.confirm));
    if !accepted {
        return;
    }
    if let Some(session) = confirmation {
        hide(app);
        if action == "confirm" {
            super::quit(app, &view, Some(session));
        }
        return;
    }
    if action != "quit" || !view.busy() {
        hide(app);
    }
    if action != "close" {
        super::act(app, &view, action);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_measurements_cannot_resize_a_new_or_hidden_menu() {
        let mut state = Popup {
            ready: true,
            layout: Some(geometry::test_layout(Dock::Menu)),
            ..Default::default()
        };
        let (first, _) = state.next(1, false).unwrap();
        let size = Measurement::new(298.0, 226.0, 1.25).unwrap();
        state.layout = state.measured(first, size);
        assert!(state.layout.is_some());
        assert!(state.measured(first, size).is_none());
        let (second, _) = state.next(2, false).unwrap();
        let other = Measurement::new(298.0, 152.0, 1.25).unwrap();
        assert!(state.measured(first, other).is_none());
        assert!(state.measured(second, other).is_some());
        state.hide();
        assert!(state.measured(second, other).is_none());
    }

    #[test]
    fn closing_a_question_invalidates_its_action() {
        let mut state = Popup {
            ready: true,
            confirm: Some(7),
            ..Default::default()
        };
        let (revision, confirm) = state.next(7, true).unwrap();
        assert!(confirm && state.accepts(revision, 7));
        state.hide();
        assert!(!state.accepts(revision, 7));
        assert_eq!(state.confirm, None);
    }

    #[test]
    fn answer_from_a_superseded_revision_or_previous_session_is_ignored() {
        let mut state = Popup {
            ready: true,
            confirm: Some(7),
            ..Default::default()
        };
        let (revision, _) = state.next(7, true).unwrap();
        let (next, _) = state.next(7, true).unwrap();
        assert!(!state.accepts(revision, 7));
        assert!(state.accepts(next, 7));
        assert!(!state.accepts(next, 8));
        assert!(state.next(8, true).is_none());
        assert!(!state.visible);
    }
}
