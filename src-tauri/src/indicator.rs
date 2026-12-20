//! Один индикатор на весь сеанс. В WebView уходят только этап и время.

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
    Pasting,
    PasteSent,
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
pub(crate) use desktop::{setup, show};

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
    use std::time::{Duration, Instant};
    use tauri::{
        AppHandle, Emitter, Manager, Runtime, WebviewUrl, WebviewWindow, WebviewWindowBuilder,
    };
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowRect, SetWindowPos, HWND_TOPMOST, SWP_HIDEWINDOW,
        SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW,
    };

    pub(super) const LABEL: &str = "indicator";
    const EVENT: &str = "indicator-changed";
    const WIDTH: f64 = 336.0;
    const HEIGHT: f64 = 82.0;
    const LOAD_TIMEOUT: Duration = Duration::from_secs(5);

    impl Stage {
        fn timeout(self) -> Option<Duration> {
            let seconds = match self {
                Self::Recording | Self::Transcribing | Self::Enhancing | Self::Pasting => {
                    return None
                }
                Self::Startup | Self::Result | Self::Clipboard => 4,
                Self::Error { .. } => 6,
                Self::PasteSent | Self::Cancelled => 2,
            };
            Some(Duration::from_secs(seconds))
        }
    }

    #[derive(Default)]
    pub(super) struct Status {
        ready: bool,
        loading_until: Option<Instant>,
        revision: u64,
        current: Option<(Stage, Instant)>,
    }

    #[derive(Clone, Copy, serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Frame {
        revision: u64,
        stage: Option<Stage>,
        elapsed_ms: u64,
    }

    impl Status {
        fn update(&mut self, stage: Stage, now: Instant) -> bool {
            let available = self
                .loading_until
                .is_some_and(|until| self.ready || now < until);
            self.revision += 1;
            // Если страница не ответила, возвращаемся к уведомлениям ОС.
            // Поздняя подписка восстанавливает только продолжающийся этап.
            self.current = (available || stage.timeout().is_none()).then_some((stage, now));
            available
        }

        fn frame(&self) -> Option<Frame> {
            let (stage, start) = self.current?;
            self.ready.then(|| Frame {
                revision: self.revision,
                stage: Some(stage),
                elapsed_ms: start.elapsed().as_millis() as u64,
            })
        }

        fn expire(&mut self, revision: u64) -> Option<Frame> {
            if self.revision != revision {
                return None;
            }
            self.current.take()?;
            self.revision += 1;
            Some(Frame {
                revision: self.revision,
                stage: None,
                elapsed_ms: 0,
            })
        }
    }

    pub(crate) fn setup<R: Runtime>(app: &AppHandle<R>) {
        // Создаём в setup, а не в обработчике хоткея или синхронном IPC.
        let result = WebviewWindowBuilder::new(app, LABEL, WebviewUrl::App("/indicator".into()))
            .title("VoiceDictator")
            .inner_size(WIDTH, HEIGHT)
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
            Ok(window) => {
                if window.set_ignore_cursor_events(true).is_err() {
                    tracing::warn!("could not make indicator click-through");
                    let _ = window.destroy();
                } else {
                    app.state::<Indicator>()
                        .state
                        .lock()
                        .expect("indicator mutex poisoned")
                        .loading_until = Some(Instant::now() + LOAD_TIMEOUT);
                }
            }
            Err(_) => tracing::warn!("could not create indicator"),
        }
    }

    pub(super) fn ready<R: Runtime>(app: &AppHandle<R>) {
        let model = app.state::<Indicator>();
        let frame = {
            let mut state = model.state.lock().expect("indicator mutex poisoned");
            state.ready = true;
            state.frame()
        };
        if let (Some(frame), Some(window)) = (frame, app.get_webview_window(LABEL)) {
            display(&window, frame);
        }
    }

    pub(crate) fn show<R: Runtime>(app: &AppHandle<R>, stage: Stage) -> bool {
        let Some(window) = app.get_webview_window(LABEL) else {
            return false;
        };
        let model = app.state::<Indicator>();
        let frame = {
            let mut state = model.state.lock().expect("indicator mutex poisoned");
            if !state.update(stage, Instant::now()) {
                return false;
            }
            state.frame()
        };
        frame.is_none_or(|frame| display(&window, frame))
    }

    fn display<R: Runtime>(window: &WebviewWindow<R>, frame: Frame) -> bool {
        if window.emit_to(LABEL, EVENT, frame).is_err() || !position(window, true) {
            tracing::warn!("could not show indicator");
            position(window, false);
            return false;
        }
        if let Some(timeout) = frame.stage.and_then(Stage::timeout) {
            let window = window.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(timeout).await;
                let app = window.app_handle().clone();
                // Сверка и скрытие проходят в одной очереди с новым хоткеем.
                let _ = app.run_on_main_thread(move || {
                    let current = window
                        .state::<Indicator>()
                        .state
                        .lock()
                        .expect("indicator mutex poisoned")
                        .expire(frame.revision);
                    if let Some(clear) = current {
                        position(&window, false);
                        let _ = window.emit_to(LABEL, EVENT, clear);
                    }
                });
            });
        }
        true
    }

    fn placement(x: i32, y: i32, width: u32, height: u32, scale: f64) -> (i32, i32, i32, i32) {
        let w = (WIDTH * scale).round() as i32;
        let h = (HEIGHT * scale).round() as i32;
        let left = x + (width as i32 - w).max(0) / 2;
        let top = y + (height as i32 - h - (12.0 * scale).round() as i32).max(0);
        (left, top, w, h)
    }

    fn active_monitor<R: Runtime>(window: &WebviewWindow<R>) -> Option<tauri::Monitor> {
        let mut rect = RECT::default();
        // SAFETY: читаем только границы активного окна в локальную структуру.
        if unsafe { GetWindowRect(GetForegroundWindow(), &mut rect) } != 0 {
            let x = (f64::from(rect.left) + f64::from(rect.right)) / 2.0;
            let y = (f64::from(rect.top) + f64::from(rect.bottom)) / 2.0;
            if let Ok(Some(monitor)) = window.monitor_from_point(x, y) {
                return Some(monitor);
            }
        }
        window
            .cursor_position()
            .ok()
            .and_then(|p| window.monitor_from_point(p.x, p.y).ok().flatten())
            .or_else(|| window.primary_monitor().ok().flatten())
    }

    fn position<R: Runtime>(window: &WebviewWindow<R>, visible: bool) -> bool {
        let Ok(hwnd) = window.hwnd() else {
            return false;
        };
        let (x, y, width, height, flags) = if visible {
            let Some(monitor) = active_monitor(window) else {
                return false;
            };
            let area = monitor.work_area();
            let (x, y, w, h) = placement(
                area.position.x,
                area.position.y,
                area.size.width,
                area.size.height,
                monitor.scale_factor(),
            );
            (x, y, w, h, SWP_SHOWWINDOW)
        } else {
            (
                0,
                0,
                0,
                0,
                SWP_HIDEWINDOW | SWP_NOZORDER | SWP_NOMOVE | SWP_NOSIZE,
            )
        };
        // SAFETY: HWND получен от текущего WebView на главном потоке.
        // SWP_NOACTIVATE обязателен при каждом показе, включая повторные.
        unsafe {
            SetWindowPos(
                hwnd.0,
                HWND_TOPMOST,
                x,
                y,
                width,
                height,
                SWP_NOACTIVATE | flags,
            ) != 0
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn cold_start_keeps_only_the_latest_stage() {
            let now = Instant::now();
            let mut status = Status {
                loading_until: Some(now + LOAD_TIMEOUT),
                ..Default::default()
            };
            assert!(status.update(Stage::Startup, now));
            assert!(status.update(Stage::Recording, now));
            assert!(status.frame().is_none());
            status.ready = true;
            assert_eq!(status.frame().unwrap().stage, Some(Stage::Recording));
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
            assert!(status.current.is_none());
            assert!(!status.update(Stage::Transcribing, now));
            status.ready = true;
            assert_eq!(status.frame().unwrap().stage, Some(Stage::Transcribing));
            assert!(status.update(Stage::Result, now));
        }

        #[test]
        fn old_timeout_cannot_hide_new_recording_or_new_result() {
            let now = Instant::now();
            let mut status = Status {
                ready: true,
                loading_until: Some(now),
                ..Default::default()
            };
            status.update(Stage::Result, now);
            let first = status.frame().unwrap();
            status.update(Stage::Recording, now);
            assert!(status.expire(first.revision).is_none());
            status.update(Stage::Result, now);
            let latest = status.frame().unwrap();
            assert!(status.expire(first.revision).is_none());
            let clear = status.expire(latest.revision).unwrap();
            assert!(clear.stage.is_none());
            assert!(status.frame().is_none());
            status.update(Stage::Recording, now);
            let next = status.frame().unwrap();
            assert!(latest.revision < clear.revision && clear.revision < next.revision);
        }

        #[test]
        fn active_stages_persist_and_outcomes_expire() {
            for stage in [
                Stage::Recording,
                Stage::Transcribing,
                Stage::Enhancing,
                Stage::Pasting,
            ] {
                assert!(stage.timeout().is_none());
            }
            for stage in [
                Stage::Startup,
                Stage::PasteSent,
                Stage::Result,
                Stage::Clipboard,
                Stage::Cancelled,
                Stage::Error {
                    title: "No speech detected",
                    hint: "Check microphone",
                },
            ] {
                assert!(stage.timeout().is_some());
            }
        }

        #[test]
        fn positions_above_taskbar_on_secondary_display() {
            assert_eq!(
                placement(-1920, -180, 1920, 1040, 1.5),
                (-1212, 719, 504, 123)
            );
        }
    }
}
