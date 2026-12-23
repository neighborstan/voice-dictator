//! Координаты трея и монитора всегда физические, размеры макета логические.
use tauri::{AppHandle, Monitor, Runtime};
use windows_sys::Win32::{
    Foundation::RECT,
    UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowRect},
};

pub(crate) const INDICATOR_WIDTH: f64 = 248.0;
pub(crate) const INDICATOR_HEIGHT: f64 = 46.0;

/// Замер от WebView2. Его масштаб уже включает DPI монитора.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Measurement {
    width: f64,
    height: f64,
    scale: f64,
}

impl Measurement {
    pub fn new(width: f64, height: f64, scale: f64) -> Option<Self> {
        ((32.0..=1024.0).contains(&width)
            && (24.0..=2048.0).contains(&height)
            && (0.5..=16.0).contains(&scale))
        .then_some(Self {
            width,
            height,
            scale,
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Bounds {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Bounds {
    pub fn contains(self, x: i32, y: i32) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }

    fn center(self) -> (i32, i32) {
        (self.x + self.width / 2, self.y + self.height / 2)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Dock {
    Tray,
    Menu,
    Center,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Placement {
    pub window: Bounds,
    pub panel: Bounds,
    pub tip: Option<i32>,
    pub hidden_icon: bool,
    area: Bounds,
    tray: Option<Bounds>,
    dock: Dock,
}

impl Placement {
    // Уточнение размера не должно переносить индикатор на монитор окна,
    // случайно получившего фокус во время обработки.
    pub fn measured(self, size: Measurement) -> Self {
        locate(
            self.area,
            self.tray,
            self.dock,
            size.width,
            size.height,
            size.scale,
        )
    }
}

pub(crate) fn tray_rect<R: Runtime>(app: &AppHandle<R>) -> Option<Bounds> {
    let rect = app.tray_by_id(super::TRAY_ID)?.rect().ok()??;
    let pos = rect.position.to_physical::<i32>(1.0);
    let size = rect.size.to_physical::<i32>(1.0);
    (size.width > 0 && size.height > 0).then_some(Bounds {
        x: pos.x,
        y: pos.y,
        width: size.width,
        height: size.height,
    })
}

fn active_monitor<R: Runtime>(app: &AppHandle<R>) -> Option<Monitor> {
    let mut rect = RECT::default();
    // SAFETY: читаем только границы активного окна в локальную структуру.
    if unsafe { GetWindowRect(GetForegroundWindow(), &mut rect) } != 0 {
        let x = (f64::from(rect.left) + f64::from(rect.right)) / 2.0;
        let y = (f64::from(rect.top) + f64::from(rect.bottom)) / 2.0;
        if let Ok(Some(monitor)) = app.monitor_from_point(x, y) {
            return Some(monitor);
        }
    }
    app.cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
}

/// Для обычной диктовки используем экран редактора, для меню и запуска экран трея.
pub(crate) fn placement<R: Runtime>(
    app: &AppHandle<R>,
    dock: Dock,
    width: f64,
    height: f64,
) -> Option<Placement> {
    let tray = if dock == Dock::Center {
        None
    } else {
        tray_rect(app)
    };
    let monitor = match dock {
        Dock::Center => active_monitor(app),
        _ => tray.and_then(|rect| {
            let (x, y) = rect.center();
            app.monitor_from_point(x.into(), y.into()).ok().flatten()
        }),
    }
    .or_else(|| app.primary_monitor().ok().flatten())?;
    let work = monitor.work_area();
    let bounds = Bounds {
        x: work.position.x,
        y: work.position.y,
        width: work.size.width as i32,
        height: work.size.height as i32,
    };
    Some(locate(
        bounds,
        tray,
        dock,
        width,
        height,
        monitor.scale_factor() * crate::workspace::text_scale(),
    ))
}

fn locate(
    area: Bounds,
    tray: Option<Bounds>,
    dock: Dock,
    width: f64,
    height: f64,
    scale: f64,
) -> Placement {
    let px = |value: f64| (value * scale).round() as i32;
    // Прозрачные поля под тень индикатора пропускают мышь. У меню поля нет.
    let margin = if dock == Dock::Menu { 0 } else { px(12.0) };
    let (right, bottom) = (area.x + area.width, area.y + area.height);
    let (cx, cy) = tray
        .map(Bounds::center)
        .unwrap_or((right - px(150.0), bottom));
    let hidden_icon = tray.is_none() || area.contains(cx, cy);
    let pad = px(10.0).min(area.width.min(area.height) / 4);
    // Округление вниз может отрезать последнюю строку при дробном масштабе.
    let fit = |value: f64, available: i32| {
        ((value * scale).ceil() as i32).clamp(1, (available - 2 * pad).max(1))
    };
    let w = fit(width, area.width);
    let mut h = fit(height, area.height);
    let mut x = match dock {
        Dock::Center => area.x + (area.width - w) / 2,
        Dock::Tray | Dock::Menu => cx - w / 2,
    }
    .clamp(area.x + pad, (right - pad - w).max(area.x + pad));
    let mut y = if dock == Dock::Center {
        bottom - h - px(12.0)
    } else if cy < area.y {
        area.y + pad
    } else {
        tray.map_or(bottom, |rect| rect.y.min(bottom)) - h - pad
    }
    .clamp(area.y + pad, (bottom - pad - h).max(area.y + pad));
    // У меню и индикатора общий нижний край. На узком экране сначала
    // сдвигаем меню к краю, а если там тесно, размещаем его выше таймера.
    let top = bottom - px(INDICATOR_HEIGHT) - px(12.0);
    if dock == Dock::Menu && y + h + pad > top {
        let left = area.x + (area.width - px(INDICATOR_WIDTH)) / 2;
        let after = left + px(INDICATOR_WIDTH) + pad;
        let before = left - w - pad;
        if x > before && x < after {
            if cx >= area.x + area.width / 2 && after + w <= right - pad {
                x = after;
            } else if before >= area.x + pad {
                x = before;
            } else {
                // Когда сбоку места нет, длинное меню прокручивается над индикатором.
                let available = top - area.y - 2 * pad;
                if available >= px(80.0) {
                    h = h.min(available);
                }
                y = (top - h - pad).max(area.y + pad);
            }
        }
    }
    let tip = (dock == Dock::Tray && cy >= bottom && tray.is_some())
        .then(|| (((cx - x) as f64 / scale).round() as i32).clamp(14, width as i32 - 14));
    let panel = Bounds {
        x,
        y,
        width: w,
        height: h,
    };
    Placement {
        window: Bounds {
            x: x - margin,
            y: y - margin,
            width: w + margin * 2,
            height: h + margin * 2,
        },
        panel,
        tip,
        hidden_icon,
        area,
        tray,
        dock,
    }
}

#[cfg(test)]
pub(crate) fn test_layout(dock: Dock) -> Placement {
    let area = Bounds {
        x: 0,
        y: 0,
        width: 3440,
        height: 1392,
    };
    let icon = Bounds {
        x: 3250,
        y: 1392,
        width: 30,
        height: 48,
    };
    match dock {
        Dock::Menu => locate(area, Some(icon), dock, 298.0, 226.0, 1.0),
        _ => locate(area, None, dock, INDICATOR_WIDTH, INDICATOR_HEIGHT, 1.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const WORK: Bounds = Bounds {
        x: -1920,
        y: -180,
        width: 1920,
        height: 1040,
    };

    #[test]
    fn fractional_webview_scale_rounds_up_once_and_keeps_the_anchor() {
        let menu = test_layout(Dock::Menu);
        let fractional = Measurement::new(298.0, 225.78125, 1.12).unwrap();
        let next = menu.measured(fractional);
        assert_eq!((next.window.width, next.window.height), (334, 253));
        assert_eq!(menu.window.center().0, menu.tray.unwrap().center().0);
        // При увеличении панель немного смещается влево, чтобы сохранить отступ.
        assert_eq!(next.window.x + next.window.width, 3440 - 11);
        assert_eq!(next.window.y + next.window.height, 1392 - 11);
        assert_eq!(next.measured(fractional), next);
        let dpi = Measurement::new(298.0, 226.0, 1.5).unwrap();
        let larger = next.measured(dpi);
        assert_eq!((larger.window.width, larger.window.height), (447, 339));
        assert_eq!(larger.measured(dpi), larger);
        assert_eq!(larger.measured(fractional), next);
    }

    #[test]
    fn tall_content_is_limited_to_the_work_area_on_a_secondary_monitor() {
        let area = Bounds {
            x: -510,
            y: -320,
            width: 510,
            height: 320,
        };
        let initial = locate(area, None, Dock::Menu, 298.0, 226.0, 1.0);
        let size = Measurement::new(298.0, 600.0, 2.0).unwrap();
        let menu = initial.measured(size).window;
        assert_eq!(menu.x, area.x + 20);
        assert_eq!(menu.width, area.width - 40);
        assert!(menu.y >= area.y + 20);
        assert!(menu.height > 0 && menu.y + menu.height <= -20);
    }

    #[test]
    fn invalid_measurements_do_not_resize_windows() {
        for invalid in [0.0, -1.0, f64::NAN, f64::INFINITY, 10000.0] {
            assert!(Measurement::new(invalid, 226.0, 1.0).is_none());
            assert!(Measurement::new(298.0, invalid, 1.0).is_none());
            assert!(Measurement::new(298.0, 226.0, invalid).is_none());
        }
    }

    #[test]
    fn editor_monitor_and_scale_keep_the_panel_centered_above_the_taskbar() {
        let layout = locate(WORK, None, Dock::Center, 248.0, 46.0, 1.5);
        assert_eq!(
            layout.panel,
            Bounds {
                x: -1146,
                y: 773,
                width: 372,
                height: 69
            }
        );
        assert_eq!(layout.window.width, 408);
        assert_eq!(layout.tip, None);
    }

    #[test]
    fn startup_tracks_visible_icon_or_guides_to_hidden_icons() {
        let icon = Bounds {
            x: -34,
            y: 868,
            width: 24,
            height: 24,
        };
        let visible = locate(WORK, Some(icon), Dock::Tray, 248.0, 46.0, 1.0);
        assert!(!visible.hidden_icon);
        assert_eq!(visible.panel.x, -258);
        assert_eq!(visible.tip, Some(234));
        let hidden = locate(WORK, None, Dock::Tray, 248.0, 46.0, 1.0);
        assert!(hidden.hidden_icon);
        assert_eq!(hidden.tip, None);
        assert!(hidden.panel.x + hidden.panel.width <= 0);
    }

    #[test]
    fn narrow_desktop_menu_keeps_the_indicator_clear_at_any_scale() {
        for width in [640, 916, 1920] {
            for scale in [1.0, 1.25, 1.5, 2.0] {
                let px = |value: i32| (value as f64 * scale).round() as i32;
                let area = Bounds {
                    x: 0,
                    y: 0,
                    width: px(width),
                    height: px(580),
                };
                let icon = Bounds {
                    x: px(width - 238),
                    y: px(582),
                    width: px(32),
                    height: px(32),
                };
                let panel = locate(
                    area,
                    None,
                    Dock::Center,
                    INDICATOR_WIDTH,
                    INDICATOR_HEIGHT,
                    scale,
                )
                .panel;
                let menu = locate(area, Some(icon), Dock::Menu, 298.0, 226.0, scale).panel;
                assert!(
                    menu.y + menu.height <= panel.y
                        || menu.x >= panel.x + panel.width
                        || menu.x + menu.width <= panel.x
                );
                assert!(menu.x >= area.x && menu.x + menu.width <= area.width);
            }
        }
    }

    #[test]
    fn menu_stays_inside_work_area_with_a_top_taskbar() {
        let icon = Bounds {
            x: -1920,
            y: -220,
            width: 40,
            height: 40,
        };
        let menu = locate(WORK, Some(icon), Dock::Menu, 298.0, 226.0, 2.0);
        assert_eq!(menu.panel, menu.window);
        assert!(WORK.contains(menu.window.x, menu.window.y));
        assert_eq!(menu.window.height, 452);
    }
}
