//! Начальные размеры изменяемых окон в логических пикселях Tauri.
use tauri::{AppHandle, LogicalSize, Runtime};

/// Стартовый размер окна и нижняя граница ручного изменения.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct WindowSize {
    pub initial: LogicalSize<f64>,
    pub minimum: LogicalSize<f64>,
}

pub(crate) const MAIN: WindowSize = WindowSize {
    initial: LogicalSize::new(880.0, 426.0),
    minimum: LogicalSize::new(520.0, 400.0),
};
pub(crate) const RESULT: WindowSize = WindowSize {
    initial: LogicalSize::new(560.0, 420.0),
    minimum: LogicalSize::new(490.0, 380.0),
};

/// Размер текста из специальных возможностей Windows, отдельно от DPI.
#[cfg(windows)]
pub(crate) fn text_scale() -> f64 {
    use windows::UI::ViewManagement::UISettings;

    let factor = UISettings::new().and_then(|settings| settings.TextScaleFactor());
    valid_scale(factor.ok())
}

#[cfg(any(windows, test))]
fn valid_scale(value: Option<f64>) -> f64 {
    value.filter(|v| (1.0..=2.25).contains(v)).unwrap_or(1.0)
}

impl WindowSize {
    #[cfg(windows)]
    pub(crate) fn for_app(self, app: &AppHandle<impl Runtime>) -> Self {
        // Без явной позиции Tauri центрирует новое окно на основном мониторе.
        // Коэффициент DPI применяется самим Tauri при создании окна.
        let area = app
            .primary_monitor()
            .ok()
            .flatten()
            .map(|monitor| (monitor.work_area().size, monitor.scale_factor()));
        self.fit(text_scale(), area)
    }

    #[cfg(not(windows))]
    pub(crate) fn for_app(self, _: &AppHandle<impl Runtime>) -> Self {
        self
    }

    #[cfg(any(windows, test))]
    fn fit(mut self, factor: f64, area: Option<(tauri::PhysicalSize<u32>, f64)>) -> Self {
        self.initial.width = (self.initial.width * factor).ceil();
        self.initial.height = (self.initial.height * factor).ceil();
        // Увеличиваем только стартовое окно. Пользователь может уменьшить его
        // до привычного минимума даже после переноса на другой монитор.
        if let Some((area, dpi)) = area.filter(|(size, dpi)| {
            dpi.is_normal() && *dpi > 0.0 && f64::from(size.width.min(size.height)) >= *dpi
        }) {
            let area = area.to_logical::<f64>(dpi);
            self.initial.width = self.initial.width.min(area.width.floor());
            self.initial.height = self.initial.height.min(area.height.floor());
            self.minimum.width = self.minimum.width.min(self.initial.width);
            self.minimum.height = self.minimum.height.min(self.initial.height);
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{valid_scale, MAIN, RESULT};
    use tauri::{LogicalSize, PhysicalSize};

    #[test]
    fn test_text_scale_invalid_or_missing_falls_back_to_normal() {
        for value in [
            None,
            Some(0.0),
            Some(-1.0),
            Some(2.26),
            Some(f64::NAN),
            Some(f64::INFINITY),
        ] {
            assert_eq!(valid_scale(value), 1.0);
        }
        assert_eq!(valid_scale(Some(1.12)), 1.12);
        assert_eq!(valid_scale(Some(2.25)), 2.25);
    }

    #[test]
    fn test_window_larger_text_changes_only_initial_size() {
        for size in [MAIN, RESULT] {
            assert_eq!(size.fit(1.0, None), size);
            assert_eq!(size.fit(1.5, None).minimum, size.minimum);
        }
        let wide = Some((PhysicalSize::new(3440, 1392), 1.0));
        assert_eq!(MAIN.fit(1.12, wide).initial, LogicalSize::new(986.0, 478.0));
        assert_eq!(
            RESULT.fit(1.12, wide).initial,
            LogicalSize::new(628.0, 471.0)
        );
    }

    #[test]
    fn test_window_small_work_area_limits_start_and_minimum_after_dpi_conversion() {
        let area = PhysicalSize::new(960, 707);
        for size in [MAIN, RESULT] {
            let actual = size.fit(1.25, Some((area, 2.0)));
            assert_eq!(actual.initial, LogicalSize::new(480.0, 353.0));
            assert_eq!(actual.minimum, actual.initial);
            assert_eq!(size.fit(1.0, Some((area, 0.0))), size);
        }
        let area = Some((PhysicalSize::new(1920, 1040), 2.0));
        assert_eq!(MAIN.fit(1.0, area), MAIN);
        assert_eq!(MAIN.fit(2.0, area).initial, LogicalSize::new(960.0, 520.0));
    }
}
