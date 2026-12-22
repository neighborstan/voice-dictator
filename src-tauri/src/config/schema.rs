use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tauri_plugin_global_shortcut::Shortcut;

pub(super) const CONFIG_VERSION: u32 = 1;
pub(crate) const MAX_DURATION_ERROR: &str =
    "Maximum recording duration (max_recording_duration_sec) must be a whole number from 10 to 120 seconds.";
pub(crate) const SILENCE_THRESHOLD_ERROR: &str =
    "Silence threshold (vad_silence_threshold_sec) must be a finite number from 1 to 30 seconds.";

/// Режим записи: toggle (нажал-говоришь-нажал) или push-to-talk (удержание).
#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RecordingMode {
    #[default]
    Toggle,
    PushToTalk,
}

/// Основная структура конфигурации приложения.
///
/// Хранится в JSON-файле в app config dir.
/// API-ключ хранится отдельно в OS keychain (не здесь).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct AppConfig {
    /// Версия схемы конфига (для будущих миграций)
    pub config_version: u32,

    /// Глобальный хоткей записи
    pub hotkey: String,

    /// Режим записи
    pub recording_mode: RecordingMode,

    /// Язык меню и тема не влияют на язык распознавания.
    #[serde(default = "default_ui_language")]
    pub ui_language: String,
    #[serde(default = "default_theme")]
    pub theme: String,

    /// Язык распознавания: "auto", "ru", "en"
    pub language: String,

    /// Модель STT (строка, никакого хардкода)
    pub stt_model: String,

    /// Модель улучшения текста (строка, никакого хардкода)
    pub enhance_model: String,

    /// Включено ли улучшение текста
    pub enhance_enabled: bool,

    /// Авто-стоп по тишине (VAD)
    pub vad_auto_stop: bool,

    /// Порог тишины для авто-стопа (секунды)
    pub vad_silence_threshold_sec: f32,

    /// Обрезать тишину в начале/конце аудио
    pub vad_trim_silence: bool,

    /// Максимальная длительность записи (секунды, 10-120)
    pub max_recording_duration_sec: u32,

    /// Минимальная длительность записи (миллисекунды)
    pub min_recording_duration_ms: u32,

    /// Показывать уведомления
    pub show_notifications: bool,

    /// Базовый URL OpenAI API
    pub api_base_url: String,

    /// Таймаут подключения (секунды)
    pub connect_timeout_sec: u32,

    /// Таймаут чтения для STT-запросов (секунды)
    pub read_timeout_stt_sec: u32,

    /// Таймаут чтения для enhance-запросов (секунды)
    pub read_timeout_enhance_sec: u32,

    /// Количество повторных попыток при сетевых ошибках
    pub retry_count: u32,

    /// Уровень логирования: "trace", "debug", "info", "warn", "error"
    pub log_level: String,

    /// Сохранять последний аудиофайл для отладки
    pub debug_save_audio: bool,
}

fn default_ui_language() -> String {
    "en".into()
}

fn default_theme() -> String {
    "dark".into()
}

fn valid_language(value: &str) -> bool {
    matches!(value, "en" | "ru")
}

fn valid_theme(value: &str) -> bool {
    matches!(value, "dark" | "light")
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            config_version: CONFIG_VERSION,
            hotkey: "Ctrl+Shift+S".to_string(),
            recording_mode: RecordingMode::default(),
            ui_language: default_ui_language(),
            theme: default_theme(),
            language: "auto".to_string(),
            stt_model: "gpt-transcribe".to_string(),
            enhance_model: "gpt-6-luna".to_string(),
            enhance_enabled: true,
            vad_auto_stop: true,
            vad_silence_threshold_sec: 10.0,
            vad_trim_silence: true,
            max_recording_duration_sec: 60,
            min_recording_duration_ms: 300,
            show_notifications: true,
            api_base_url: crate::api::BASE_URL.to_string(),
            connect_timeout_sec: 5,
            read_timeout_stt_sec: 30,
            read_timeout_enhance_sec: 30,
            retry_count: 3,
            log_level: "info".to_string(),
            debug_save_audio: false,
        }
    }
}

fn valid_duration(seconds: u32) -> bool {
    (10..=120).contains(&seconds)
}

/// Проверяет исходное число из JSON до округления до f32.
pub(crate) fn valid_threshold(seconds: f64) -> bool {
    seconds.is_finite() && (1.0..=30.0).contains(&seconds)
}

fn non_empty(value: &str) -> bool {
    !value.trim().is_empty()
}

impl AppConfig {
    pub(crate) fn validate_appearance(&self) -> Result<(), String> {
        if valid_language(&self.ui_language) && valid_theme(&self.theme) {
            Ok(())
        } else {
            Err("Unsupported interface language or theme.".into())
        }
    }

    /// Проверяет весь набор до смены хоткея и до записи на диск.
    pub(crate) fn validate(&self) -> Result<Shortcut, String> {
        self.validate_appearance()?;
        if self.config_version != CONFIG_VERSION {
            return Err("Unsupported config_version. Only version 1 is supported.".into());
        }
        if !valid_duration(self.max_recording_duration_sec) {
            return Err(MAX_DURATION_ERROR.into());
        }
        if !valid_threshold(f64::from(self.vad_silence_threshold_sec)) {
            return Err(SILENCE_THRESHOLD_ERROR.into());
        }
        for (field, value) in [
            ("language", &self.language),
            ("stt_model", &self.stt_model),
            ("enhance_model", &self.enhance_model),
        ] {
            if !non_empty(value) {
                return Err(format!("The {field} field must not be empty."));
            }
        }
        if !crate::api::is_trusted_base(&self.api_base_url) {
            return Err("Untrusted API base URL (api_base_url).".into());
        }
        crate::hotkey::parse_hotkey(&self.hotkey)
    }

    /// Восстанавливает только повреждённые или отсутствующие поля файла v1.
    /// Для команд сохранения действует строгая проверка без подстановки значений.
    pub(super) fn restore_v1(fields: &Map<String, Value>) -> (Self, Vec<&'static str>) {
        let defaults = Self::default();
        let mut restored = Vec::new();

        // Тип для десериализации и значение при отказе берём из того же поля AppConfig.
        macro_rules! read {
            ($field:ident $(, $check:expr)?) => {{
                let name = stringify!($field);
                fields.get(name)
                    .and_then(|value| Deserialize::deserialize(value).ok())
                    $(.filter($check))?
                    .unwrap_or_else(|| {
                        restored.push(name);
                        defaults.$field
                    })
            }};
        }

        let config = Self {
            config_version: read!(config_version),
            hotkey: read!(hotkey, |v: &String| crate::hotkey::parse_hotkey(v).is_ok()),
            recording_mode: read!(recording_mode),
            // Установки до 0.2.0 тоже используют схему v1. Отсутствие этих
            // полей не повод переписывать файл или сообщать о повреждении.
            ui_language: if fields.contains_key("ui_language") {
                read!(ui_language, |v: &String| valid_language(v))
            } else {
                defaults.ui_language
            },
            theme: if fields.contains_key("theme") {
                read!(theme, |v: &String| valid_theme(v))
            } else {
                defaults.theme
            },
            language: read!(language, |value: &String| non_empty(value)),
            stt_model: read!(stt_model, |value: &String| non_empty(value)),
            enhance_model: read!(enhance_model, |value: &String| non_empty(value)),
            enhance_enabled: read!(enhance_enabled),
            vad_auto_stop: read!(vad_auto_stop),
            vad_silence_threshold_sec: match fields
                .get("vad_silence_threshold_sec")
                .and_then(Value::as_f64)
            {
                Some(seconds) if valid_threshold(seconds) => seconds as f32,
                _ => {
                    restored.push("vad_silence_threshold_sec");
                    defaults.vad_silence_threshold_sec
                }
            },
            vad_trim_silence: read!(vad_trim_silence),
            max_recording_duration_sec: read!(
                max_recording_duration_sec,
                |v: &u32| valid_duration(*v)
            ),
            min_recording_duration_ms: read!(min_recording_duration_ms),
            show_notifications: read!(show_notifications),
            api_base_url: read!(api_base_url, |v: &String| crate::api::is_trusted_base(v)),
            connect_timeout_sec: read!(connect_timeout_sec),
            read_timeout_stt_sec: read!(read_timeout_stt_sec),
            read_timeout_enhance_sec: read!(read_timeout_enhance_sec),
            retry_count: read!(retry_count),
            log_level: read!(log_level),
            debug_save_audio: read!(debug_save_audio),
        };
        (config, restored)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_should_have_expected_values() {
        // Given / When
        let config = AppConfig::default();

        // Then
        assert_eq!(config.config_version, 1);
        assert_eq!(config.hotkey, "Ctrl+Shift+S");
        assert_eq!(config.recording_mode, RecordingMode::Toggle);
        assert_eq!(config.language, "auto");
        assert_eq!(config.stt_model, "gpt-transcribe");
        assert_eq!(config.enhance_model, "gpt-6-luna");
        assert!(config.enhance_enabled);
        assert!(config.vad_auto_stop);
        assert!((config.vad_silence_threshold_sec - 10.0).abs() < f32::EPSILON);
        assert!(config.vad_trim_silence);
        assert_eq!(config.max_recording_duration_sec, 60);
        assert_eq!(config.min_recording_duration_ms, 300);
        assert!(config.show_notifications);
        assert_eq!(config.api_base_url, "https://api.openai.com");
        assert_eq!(config.connect_timeout_sec, 5);
        assert_eq!(config.read_timeout_stt_sec, 30);
        assert_eq!(config.read_timeout_enhance_sec, 30);
        assert_eq!(config.retry_count, 3);
        assert_eq!(config.log_level, "info");
        assert!(!config.debug_save_audio);
    }

    #[test]
    fn default_recording_mode_should_be_toggle() {
        assert_eq!(RecordingMode::default(), RecordingMode::Toggle);
    }

    #[test]
    fn config_should_roundtrip_json_serialization() {
        // Given
        let config = AppConfig::default();

        // When
        let json = serde_json::to_string_pretty(&config).expect("serialize");
        let restored: AppConfig = serde_json::from_str(&json).expect("deserialize");

        // Then
        assert_eq!(restored, config);
    }

    #[test]
    fn recording_mode_should_serialize_as_snake_case() {
        // Given
        let toggle = RecordingMode::Toggle;
        let ptt = RecordingMode::PushToTalk;

        // When / Then
        assert_eq!(serde_json::to_string(&toggle).unwrap(), "\"toggle\"");
        assert_eq!(serde_json::to_string(&ptt).unwrap(), "\"push_to_talk\"");
    }
}
