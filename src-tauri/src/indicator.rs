//! Один индикатор на весь сеанс. В WebView уходят только описание этапа, вид и время.

#[cfg(not(windows))]
use tauri::AppHandle;
#[cfg(windows)]
use tauri::Manager;
use tauri::{Runtime, WebviewWindow};

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub(crate) enum Stage {
    Startup,
    Recording,
    Transcribing,
    Enhancing,
    Done,
    Peek {
        hint: &'static str,
    },
    Result,
    Clipboard,
    Cancelled,
    Error {
        title: &'static str,
        hint: &'static str,
    },
}

#[derive(Default)]
pub(crate) struct Indicator {
    #[cfg(windows)]
    state: std::sync::Mutex<desktop::Status>,
}

#[cfg(windows)]
pub(crate) use desktop::{dismiss_docked, fit, peek, refresh, setup, show, LABEL};

#[cfg(not(windows))]
pub(crate) fn refresh<R: Runtime>(_: &AppHandle<R>) {}

#[cfg(not(windows))]
pub(crate) fn setup<R: Runtime>(_: &AppHandle<R>) {}

#[cfg(not(windows))]
pub(crate) fn show<R: Runtime>(_: &AppHandle<R>, _: Stage) -> bool {
    false
}

/// Страница сначала подписывается на события, затем запрашивает последний
/// этап. Холодная загрузка WebView не съедает время показа первого сообщения.
#[tauri::command]
pub(crate) async fn get_indicator<R: Runtime>(window: WebviewWindow<R>) {
    #[cfg(windows)]
    if window.label() == desktop::LABEL {
        let app = window.app_handle().clone();
        let _ = window.run_on_main_thread(move || desktop::ready(&app));
    }
    #[cfg(not(windows))]
    let _ = window;
}

#[cfg(windows)]
mod desktop {
    use super::{Indicator, Stage};
    use crate::config::settings::Settings;
    use crate::pipeline::PipelineState;
    use crate::tray::geometry::{
        self, Dock, Placement, INDICATOR_HEIGHT as HEIGHT, INDICATOR_WIDTH as WIDTH,
    };
    use std::time::{Duration, Instant};
    use tauri::{
        AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SetWindowPos, HWND_TOPMOST, SWP_HIDEWINDOW, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE,
        SWP_NOZORDER, SWP_SHOWWINDOW,
    };

    pub(crate) const LABEL: &str = "indicator";
    const EVENT: &str = "indicator-changed";
    const LOAD_TIMEOUT: Duration = Duration::from_secs(5);
    const LEAVE_GRACE: Duration = Duration::from_millis(320);

    impl Stage {
        fn timeout(self) -> Option<Duration> {
            let seconds = match self {
                Self::Recording | Self::Transcribing | Self::Enhancing => return None,
                Self::Peek { .. } => return Some(LEAVE_GRACE),
                Self::Startup => 3,
                Self::Result | Self::Clipboard => 4,
                Self::Error { .. } => 5,
                Self::Done | Self::Cancelled => 2,
            };
            Some(Duration::from_secs(seconds))
        }

        fn dock(self) -> Dock {
            match self {
                Self::Startup | Self::Peek { .. } => Dock::Tray,
                _ => Dock::Center,
            }
        }
    }

    #[derive(Default)]
    pub(super) struct Status {
        ready: bool,
        loading_until: Option<Instant>,
        revision: u64,
        stage: Option<Stage>,
        layout: Option<Placement>,
        deadline: Option<Instant>,
    }

    #[derive(Clone, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Frame {
        revision: u64,
        stage: Option<Stage>,
        elapsed_ms: u64,
        language: String,
        theme: String,
        hidden_icon: bool,
        tip: Option<i32>,
    }

    impl Status {
        fn update(&mut self, stage: Stage, now: Instant) -> bool {
            let available = self.ready || self.loading_until.is_some_and(|until| now < until);
            self.revision += 1;
            // После начала записи положение фиксировано до конца выдачи.
            if stage == Stage::Recording || self.stage.is_none_or(|old| old.dock() != stage.dock())
            {
                self.layout = None;
            }
            self.deadline = None;
            self.stage = (available || stage.timeout().is_none()).then_some(stage);
            available
        }

        fn clear(&mut self) {
            self.revision += 1;
            self.stage = None;
            self.layout = None;
            self.deadline = None;
        }

        fn measured(&self, revision: u64, size: geometry::Measurement) -> Option<Placement> {
            if self.stage.is_none() || self.revision != revision {
                return None;
            }
            let previous = self.layout?;
            let next = previous.measured(size);
            (previous != next).then_some(next)
        }

        fn tick(&mut self, revision: u64, now: Instant, hovered: bool) -> bool {
            if self.revision != revision {
                return false;
            }
            let Some(deadline) = self.deadline else {
                return false;
            };
            if hovered {
                self.deadline = Some(deadline.max(now + LEAVE_GRACE));
            } else if now >= deadline {
                self.clear();
                return false;
            }
            true
        }
    }

    pub(crate) fn setup<R: Runtime>(app: &AppHandle<R>) {
        // Создаём в setup, а не в обработчике хоткея или синхронном IPC.
        let result = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("/indicator".into()))
            .title("Voice Dictator")
            .inner_size(WIDTH + 24., HEIGHT + 24.)
            .visible(false)
            .focused(false)
            .focusable(false)
            .always_on_top(true)
            .skip_taskbar(true)
            .decorations(false)
            .shadow(false)
            .resizable(false)
            .transparent(true)
            .disable_drag_drop_handler()
            .build();
        match result {
            Ok(window) if window.set_ignore_cursor_events(true).is_ok() => {
                app.state::<Indicator>()
                    .state
                    .lock()
                    .expect("indicator mutex poisoned")
                    .loading_until = Some(Instant::now() + LOAD_TIMEOUT);
            }
            Ok(window) => {
                tracing::warn!("could not make indicator click-through");
                let _ = window.destroy();
            }
            Err(_) => tracing::warn!("could not create indicator"),
        }
    }

    pub(super) fn ready<R: Runtime>(app: &AppHandle<R>) {
        app.state::<Indicator>()
            .state
            .lock()
            .expect("indicator mutex poisoned")
            .ready = true;
        display(app);
    }

    pub(crate) fn show<R: Runtime>(app: &AppHandle<R>, stage: Stage) -> bool {
        if app.get_webview_window(LABEL).is_none() {
            return false;
        }
        {
            let model = app.state::<Indicator>();
            let mut state = model.state.lock().expect("indicator mutex poisoned");
            if !state.update(stage, Instant::now()) {
                return false;
            }
            // Таймер временного сообщения стартует, только когда WebView загрузился.
            if !state.ready {
                return true;
            }
        }
        display(app)
    }

    /// Наведение никогда не замещает ход диктовки и не создаёт второе окно.
    pub(crate) fn peek<R: Runtime>(app: &AppHandle<R>, hint: &'static str) -> bool {
        let model = app.state::<Indicator>();
        {
            let state = model.state.lock().expect("indicator mutex poisoned");
            if !state.ready {
                return false;
            }
            if state.stage.is_some() {
                return true;
            }
        }
        show(app, Stage::Peek { hint })
    }

    pub(crate) fn dismiss_docked<R: Runtime>(app: &AppHandle<R>) {
        let model = app.state::<Indicator>();
        {
            let mut state = model.state.lock().expect("indicator mutex poisoned");
            if !state.stage.is_some_and(|s| s.dock() == Dock::Tray) {
                return;
            }
            state.clear();
        }
        hide(app);
    }

    pub(crate) fn refresh<R: Runtime>(app: &AppHandle<R>) {
        let Some(window) = app.get_webview_window(LABEL) else {
            return;
        };
        let _ = publish(&window);
    }

    fn publish<R: Runtime>(window: &WebviewWindow<R>) -> bool {
        let app = window.app_handle();
        let config = app.state::<Settings>().current();
        let elapsed_ms = app.state::<PipelineState>().elapsed_ms();
        let model = app.state::<Indicator>();
        let frame = {
            let state = model.state.lock().expect("indicator mutex poisoned");
            if !state.ready {
                return false;
            }
            Frame {
                revision: state.revision,
                stage: state.stage.map(|stage| {
                    crate::notifications::localized_stage(stage, config.ui_language == "ru")
                }),
                language: config.ui_language,
                theme: config.theme,
                elapsed_ms,
                hidden_icon: state.layout.is_some_and(|p| p.hidden_icon),
                tip: state.layout.and_then(|p| p.tip),
            }
        };
        window.emit_to(LABEL, EVENT, frame).is_ok()
    }

    fn display<R: Runtime>(app: &AppHandle<R>) -> bool {
        let Some(window) = app.get_webview_window(LABEL) else {
            return false;
        };
        let model = app.state::<Indicator>();
        let (stage, revision, previous) = {
            let state = model.state.lock().expect("indicator mutex poisoned");
            let Some(stage) = state.stage else {
                return false;
            };
            (stage, state.revision, state.layout)
        };
        let Some(layout) =
            previous.or_else(|| geometry::placement(app, stage.dock(), WIDTH, HEIGHT))
        else {
            model
                .state
                .lock()
                .expect("indicator mutex poisoned")
                .clear();
            hide(app);
            return false;
        };
        let timeout = stage.timeout();
        {
            let mut state = model.state.lock().expect("indicator mutex poisoned");
            state.layout = Some(layout);
            state.deadline = timeout.map(|wait| Instant::now() + wait);
        }
        if !publish(&window) || !position(&window, Change::Show(layout)) {
            tracing::warn!("could not show indicator");
            model
                .state
                .lock()
                .expect("indicator mutex poisoned")
                .clear();
            hide(app);
            return false;
        }
        if let Some(wait) = timeout {
            start_expiry(app.clone(), revision, wait);
        }
        true
    }

    pub(crate) fn fit<R: Runtime>(app: &AppHandle<R>, revision: u64, size: geometry::Measurement) {
        let model = app.state::<Indicator>();
        let Some(layout) = model
            .state
            .lock()
            .expect("indicator mutex poisoned")
            .measured(revision, size)
        else {
            return;
        };
        let Some(window) = app.get_webview_window(LABEL) else {
            return;
        };
        // Не повторяем show и не сдвигаем срок скрытия при уточнении размера.
        if position(&window, Change::Resize(layout)) {
            let tip_changed = {
                let mut state = model.state.lock().expect("indicator mutex poisoned");
                if state.revision != revision {
                    return;
                }
                state
                    .layout
                    .replace(layout)
                    .is_some_and(|old| old.tip != layout.tip)
            };
            if tip_changed {
                publish(&window);
            }
        }
    }

    fn start_expiry<R: Runtime>(app: AppHandle<R>, revision: u64, wait: Duration) {
        tauri::async_runtime::spawn(async move {
            // До срока истечения следим лишь за последними 320 мс. Все проверки
            // и скрытие проходят в той же очереди, что и следующий хоткей.
            tokio::time::sleep(wait.saturating_sub(LEAVE_GRACE)).await;
            loop {
                let handle = app.clone();
                let (send, recv) = tokio::sync::oneshot::channel();
                if app
                    .run_on_main_thread(move || {
                        let _ = send.send(check_expiry(&handle, revision));
                    })
                    .is_err()
                    || !recv.await.unwrap_or(false)
                {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(80)).await;
            }
        });
    }

    fn check_expiry<R: Runtime>(app: &AppHandle<R>, revision: u64) -> bool {
        let model = app.state::<Indicator>();
        let panel = {
            let state = model.state.lock().expect("indicator mutex poisoned");
            if state.revision != revision {
                return false;
            }
            let Some(layout) = state.layout else {
                return false;
            };
            layout.panel
        };
        let hovered = app.cursor_position().is_ok_and(|pos| {
            let (x, y) = (pos.x as i32, pos.y as i32);
            panel.contains(x, y) || geometry::tray_rect(app).is_some_and(|icon| icon.contains(x, y))
        });
        let mut state = model.state.lock().expect("indicator mutex poisoned");
        if state.revision != revision {
            return false;
        }
        if state.tick(revision, Instant::now(), hovered) {
            return true;
        }
        drop(state);
        hide(app);
        false
    }

    fn hide<R: Runtime>(app: &AppHandle<R>) {
        if let Some(window) = app.get_webview_window(LABEL) {
            position(&window, Change::Hide);
            publish(&window);
        }
    }

    enum Change {
        Show(Placement),
        Resize(Placement),
        Hide,
    }

    fn position<R: Runtime>(window: &WebviewWindow<R>, change: Change) -> bool {
        let Ok(hwnd) = window.hwnd() else {
            return false;
        };
        let (bounds, flags) = match change {
            Change::Show(p) => (p.window, SWP_SHOWWINDOW),
            Change::Resize(p) => (p.window, SWP_NOZORDER),
            Change::Hide => (
                geometry::Bounds::default(),
                SWP_HIDEWINDOW | SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE,
            ),
        };
        // SAFETY: HWND получен от текущего WebView на главном потоке.
        // SWP_NOACTIVATE обязателен при каждом показе, включая повторные.
        unsafe {
            SetWindowPos(
                hwnd.0,
                HWND_TOPMOST,
                bounds.x,
                bounds.y,
                bounds.width,
                bounds.height,
                SWP_NOACTIVATE | flags,
            ) != 0
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn resizing_a_notification_keeps_its_deadline_and_ignores_stale_measurements() {
            let now = Instant::now();
            let deadline = now + Duration::from_secs(2);
            let mut status = Status {
                ready: true,
                stage: Some(Stage::Done),
                revision: 3,
                deadline: Some(deadline),
                layout: Some(geometry::test_layout(Dock::Center)),
                ..Default::default()
            };
            let size = geometry::Measurement::new(248.0, 46.0, 1.5).unwrap();
            assert!(status.measured(2, size).is_none());
            status.layout = status.measured(3, size);
            assert_eq!(status.layout.unwrap().panel.height, 69);
            assert_eq!(status.deadline, Some(deadline));
            assert!(status.measured(3, size).is_none());
            assert!(!status.tick(3, deadline, false));
            assert!(status.measured(3, size).is_none());
        }

        #[test]
        fn cold_start_keeps_only_the_latest_stage() {
            let now = Instant::now();
            let mut status = Status {
                loading_until: Some(now + LOAD_TIMEOUT),
                ..Default::default()
            };
            assert!(status.update(Stage::Startup, now));
            assert!(status.update(Stage::Recording, now));
            assert_eq!(status.stage, Some(Stage::Recording));
            assert!(status.deadline.is_none());
        }

        #[test]
        fn late_page_recovers_without_repeating_an_expired_notification() {
            let now = Instant::now();
            let mut status = Status {
                loading_until: Some(now),
                ..Default::default()
            };
            assert!(!status.update(
                Stage::Error {
                    title: "No speech detected",
                    hint: "Check microphone"
                },
                now
            ));
            assert!(status.stage.is_none());
            assert!(!status.update(Stage::Transcribing, now));
            status.ready = true;
            assert_eq!(status.stage, Some(Stage::Transcribing));
            assert!(status.update(Stage::Result, now));
        }

        #[test]
        fn old_timeout_cannot_hide_new_recording_or_new_result() {
            let now = Instant::now();
            let mut status = Status {
                ready: true,
                ..Default::default()
            };
            status.update(Stage::Result, now);
            let revision = status.revision;
            status.update(Stage::Recording, now);
            assert!(!status.tick(revision, now + Duration::from_secs(9), false));
            assert_eq!(status.stage, Some(Stage::Recording));
            status.update(Stage::Result, now);
            status.deadline = Some(now + Duration::from_secs(3));
            assert!(!status.tick(revision, now + Duration::from_secs(9), false));
            assert_eq!(status.stage, Some(Stage::Result));
        }

        #[test]
        fn hovering_over_the_notification_or_icon_extends_the_deadline() {
            let now = Instant::now();
            let mut status = Status {
                ready: true,
                ..Default::default()
            };
            status.update(Stage::Startup, now);
            let revision = status.revision;
            let deadline = now + Stage::Startup.timeout().unwrap();
            status.deadline = Some(deadline);
            assert!(status.tick(revision, deadline, true));
            assert!(status.tick(revision, deadline + Duration::from_millis(319), false));
            assert!(!status.tick(revision, deadline + Duration::from_millis(320), false));
            assert!(status.stage.is_none());
        }

        #[test]
        fn active_stages_persist_and_outcomes_expire() {
            for stage in [Stage::Recording, Stage::Transcribing, Stage::Enhancing] {
                assert_eq!(stage.timeout(), None);
            }
            for (stage, sec) in [
                (Stage::Startup, 3),
                (Stage::Done, 2),
                (Stage::Cancelled, 2),
                (Stage::Result, 4),
                (Stage::Clipboard, 4),
                (
                    Stage::Error {
                        title: "No speech",
                        hint: "Check microphone",
                    },
                    5,
                ),
            ] {
                assert_eq!(stage.timeout(), Some(Duration::from_secs(sec)));
            }
        }
    }
}
