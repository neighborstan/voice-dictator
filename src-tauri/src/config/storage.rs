use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

use serde_json::{Map, Value};
use tracing::{info, warn};

use crate::config::schema::{AppConfig, CONFIG_VERSION};
use crate::error::{AppError, Result};

/// Имя файла конфигурации.
const CONFIG_FILE_NAME: &str = "config.json";

/// Имя бэкапа поврежденного конфига.
const CONFIG_BACKUP_NAME: &str = "config.json.bak";

const VERSION_WARNING: &str =
    "Unsupported config_version. Using defaults without modifying config.json.";
const READ_WARNING: &str = "Could not read config.json. Using defaults in memory.";

/// Идентификатор приложения (совпадает с tauri.conf.json -> identifier).
const APP_IDENTIFIER: &str = "com.voicedictator.app";

/// Возвращает путь к каталогу конфигурации приложения.
///
/// Windows: `%APPDATA%/com.voicedictator.app/`
/// macOS: `~/Library/Application Support/com.voicedictator.app/`
/// Linux: `~/.config/com.voicedictator.app/`
pub fn config_dir() -> Result<PathBuf> {
    let base = dirs::config_dir()
        .ok_or_else(|| AppError::Config("failed to determine OS config directory".to_string()))?;
    Ok(base.join(APP_IDENTIFIER))
}

/// Настройки для запуска и признак восстановления штатного адреса API.
#[derive(Default)]
pub struct LoadedConfig {
    pub config: AppConfig,
    pub api_base_restored: bool,
    pub warning: Option<String>,
}

/// Загружает конфигурацию и проверяет адрес до первого сетевого запроса.
pub fn load_config() -> Result<LoadedConfig> {
    load_config_from(&config_dir()?)
}

enum ConfigFile {
    Missing,
    Unreadable,
    Corrupt,
    Incompatible,
    V1(Map<String, Value>),
}

fn read_config_file(dir: &Path) -> ConfigFile {
    let content = match fs::read_to_string(dir.join(CONFIG_FILE_NAME)) {
        Ok(content) => content,
        Err(e) if e.kind() == ErrorKind::NotFound => return ConfigFile::Missing,
        Err(_) => return ConfigFile::Unreadable,
    };
    let Ok(fields) = serde_json::from_str::<Map<String, Value>>(&content) else {
        return ConfigFile::Corrupt;
    };
    if fields
        .get("config_version")
        .is_some_and(|version| version.as_u64() != Some(u64::from(CONFIG_VERSION)))
    {
        return ConfigFile::Incompatible;
    }
    ConfigFile::V1(fields)
}

fn defaults_with_warning(message: &str) -> LoadedConfig {
    warn!("{message}");
    LoadedConfig {
        warning: Some(message.into()),
        ..Default::default()
    }
}

pub(super) fn load_config_from(dir: &Path) -> Result<LoadedConfig> {
    let fields = match read_config_file(dir) {
        ConfigFile::Missing => {
            let defaults = LoadedConfig::default();
            save_config_to(dir, &defaults.config)?;
            return Ok(defaults);
        }
        ConfigFile::Unreadable => return Ok(defaults_with_warning(READ_WARNING)),
        ConfigFile::Corrupt => return recover_corrupt_config(dir),
        ConfigFile::Incompatible => return Ok(defaults_with_warning(VERSION_WARNING)),
        ConfigFile::V1(fields) => fields,
    };

    Ok(load_v1(dir, &fields))
}

fn load_v1(dir: &Path, fields: &Map<String, Value>) -> LoadedConfig {
    let (config, mut restored) = AppConfig::restore_v1(fields);
    let api_base_restored = restored.contains(&"api_base_url");
    if api_base_restored {
        warn!("Invalid or missing API base URL. Restored the default OpenAI endpoint.");
        restored.retain(|name| *name != "api_base_url");
    }
    let mut warning = None;
    if !restored.is_empty() {
        let message = format!("Restored defaults for {}.", restored.join(", "));
        warn!("{message}");
        warning = Some(message);
    }
    if (api_base_restored || warning.is_some()) && save_config_to(dir, &config).is_err() {
        let message = "Could not save repaired settings. Changes apply in memory only.";
        warn!("{message}");
        warning = Some(match warning {
            Some(previous) => format!("{previous} {message}"),
            None => message.into(),
        });
    }
    info!("Config loaded");
    LoadedConfig {
        config,
        api_base_restored,
        warning,
    }
}

fn recover_corrupt_config(dir: &Path) -> Result<LoadedConfig> {
    if fs::copy(dir.join(CONFIG_FILE_NAME), dir.join(CONFIG_BACKUP_NAME)).is_err() {
        return Ok(defaults_with_warning(
            "Could not back up the damaged config.json. Using defaults in memory.",
        ));
    }
    if write_json(dir, &serde_json::to_value(AppConfig::default())?).is_err() {
        return Ok(defaults_with_warning(
            "Could not replace the damaged config.json. Using defaults in memory.",
        ));
    }
    Ok(defaults_with_warning(
        "Restored default settings. The damaged file was saved as config.json.bak.",
    ))
}

/// Сохраняет конфиг в JSON-файл.
///
/// Создает каталог если не существует. Использует атомарную запись
/// (запись во временный файл + переименование).
pub fn save_config(config: &AppConfig) -> Result<()> {
    save_config_to(&config_dir()?, config)
}

pub(super) fn save_config_to(dir: &Path, config: &AppConfig) -> Result<()> {
    config.validate().map_err(AppError::Config)?;
    // Файл мог обновиться после запуска. Защищаем новую схему и при сбросе.
    let mut fields = match read_config_file(dir) {
        ConfigFile::Missing => Map::new(),
        ConfigFile::V1(fields) => fields,
        ConfigFile::Incompatible => {
            return Err(AppError::Config(
                "Unsupported config_version. The settings file was not changed.".into(),
            ));
        }
        ConfigFile::Unreadable | ConfigFile::Corrupt => {
            return Err(AppError::Config(
                "Could not read the existing settings. The file was not changed.".into(),
            ));
        }
    };
    if let Value::Object(current) = serde_json::to_value(config)? {
        fields.extend(current);
    }
    write_json(dir, &Value::Object(fields))
}

fn write_json(dir: &Path, document: &Value) -> Result<()> {
    let json = serde_json::to_vec_pretty(document)?;
    fs::create_dir_all(dir)?;
    // Уникальное имя в том же каталоге. Чужой или оставшийся после сбоя
    // config.json.tmp не мешает сохранению. При отказе наш файл удаляет Drop.
    let mut pending = tempfile::NamedTempFile::new_in(dir)?;
    pending.write_all(&json)?;
    pending.as_file().sync_all()?;
    pending
        .persist(dir.join(CONFIG_FILE_NAME))
        .map_err(|_| AppError::Config("Could not replace config.json.".into()))?;
    info!("Config saved");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::BASE_URL;
    use crate::config::schema::{RecordingMode, MAX_DURATION_ERROR, SILENCE_THRESHOLD_ERROR};
    use serde_json::json;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn upgrade_from_013_keeps_speech_settings_and_does_not_rewrite_the_file() {
        let temp = TempDir::new().unwrap();
        let path = temp.path().join(CONFIG_FILE_NAME);
        let previous = AppConfig {
            language: "pt-BR".into(),
            hotkey: "Alt+H".into(),
            stt_model: "custom-stt".into(),
            enhance_model: "custom-edit".into(),
            ..AppConfig::default()
        };
        let mut v1 = json!(previous);
        let fields = v1.as_object_mut().unwrap();
        fields.remove("theme");
        fields.remove("ui_language");
        fields.insert("extension_field".into(), json!(true));
        let data = serde_json::to_string(&v1).unwrap();
        fs::write(&path, &data).unwrap();
        let loaded = load_config_from(temp.path()).unwrap();
        assert!(loaded.warning.is_none());
        assert_eq!(loaded.config, previous);
        assert_eq!(loaded.config.theme, "dark");
        assert_eq!(loaded.config.ui_language, "en");
        assert_eq!(fs::read_to_string(&path).unwrap(), data);
        let mut configured = loaded.config;
        configured.ui_language = "ru".into();
        configured.theme = "light".into();
        save_config_to(temp.path(), &configured).unwrap();
        assert_eq!(load_config_from(temp.path()).unwrap().config, configured);
        let mut saved: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        let fields = saved.as_object_mut().unwrap();
        fields.remove("theme");
        fields.remove("ui_language");
        assert_eq!(saved, v1);
    }

    #[test]
    fn bad_theme_is_repaired_independently_of_language() {
        let temp = TempDir::new().unwrap();
        let mut config = json!(AppConfig::default());
        config["theme"] = json!("invalid");
        config["ui_language"] = json!("ru");
        write_json(temp.path(), &config).unwrap();
        let loaded = load_config_from(temp.path()).unwrap();
        assert_eq!(loaded.config.theme, "dark");
        assert_eq!(loaded.config.ui_language, "ru");
        assert_eq!(
            loaded.warning.as_deref(),
            Some("Restored defaults for theme.")
        );
    }

    #[test]
    fn load_should_create_default_when_file_missing() {
        // Given
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("voicedictator");

        // When
        let config = load_config_from(&dir).unwrap().config;

        // Then
        assert_eq!(config.config_version, 1);
        assert_eq!(config.hotkey, "Ctrl+Shift+S");
        assert!(dir.join(CONFIG_FILE_NAME).exists());
    }

    #[test]
    fn save_and_load_should_roundtrip() {
        // Given
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("voicedictator");
        let config = AppConfig {
            hotkey: "Alt+R".to_string(),
            language: "ru".to_string(),
            max_recording_duration_sec: 120,
            ..Default::default()
        };

        // When
        save_config_to(&dir, &config).unwrap();
        let loaded = load_config_from(&dir).unwrap();

        // Then
        assert_eq!(loaded.config, config);
        assert!(!loaded.api_base_restored);
        assert!(loaded.warning.is_none());
    }

    #[test]
    fn save_should_accept_recording_limits_and_fractional_silence_thresholds() {
        let tmp = TempDir::new().unwrap();
        for duration in [10, 120] {
            for threshold in [1.0, 2.5, 30.0] {
                let config = AppConfig {
                    max_recording_duration_sec: duration,
                    vad_silence_threshold_sec: threshold,
                    ..Default::default()
                };
                save_config_to(tmp.path(), &config).unwrap();
                let loaded = load_config_from(tmp.path()).unwrap();
                assert_eq!(loaded.config, config);
                assert!(loaded.warning.is_none());
            }
        }
    }

    #[test]
    fn save_should_leave_file_untouched_when_a_setting_is_invalid() {
        let tmp = TempDir::new().unwrap();
        save_config_to(tmp.path(), &AppConfig::default()).unwrap();
        let path = tmp.path().join(CONFIG_FILE_NAME);
        let original = fs::read(&path).unwrap();
        let reject = |config: AppConfig, expected: &str| {
            let err = save_config_to(tmp.path(), &config).unwrap_err();
            assert!(err.to_string().contains(expected));
            assert_eq!(fs::read(&path).unwrap(), original);
            assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
        };
        for duration in [0, 9, 121] {
            reject(
                AppConfig {
                    max_recording_duration_sec: duration,
                    ..Default::default()
                },
                MAX_DURATION_ERROR,
            );
        }
        for threshold in [0.99, 30.1, f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            reject(
                AppConfig {
                    vad_silence_threshold_sec: threshold,
                    ..Default::default()
                },
                SILENCE_THRESHOLD_ERROR,
            );
        }
        for field in ["language", "stt_model", "enhance_model", "hotkey"] {
            let mut input = json!(AppConfig::default());
            input[field] = json!("  ");
            reject(serde_json::from_value(input).unwrap(), field);
        }
        reject(
            AppConfig {
                config_version: 2,
                ..Default::default()
            },
            "config_version",
        );
    }

    #[test]
    fn load_should_restore_missing_v1_fields_without_losing_custom_or_unknown_settings() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join(CONFIG_FILE_NAME);
        let expected = AppConfig {
            recording_mode: RecordingMode::PushToTalk,
            max_recording_duration_sec: 90,
            language: "ru".into(),
            stt_model: "gpt-4o-mini-transcribe".into(),
            enhance_model: "gpt-5-mini".into(),
            ..Default::default()
        };
        let mut input = json!(expected);
        input.as_object_mut().unwrap().remove("show_notifications");
        input["extension"] = json!({"enabled": true});
        fs::write(&path, input.to_string()).unwrap();

        let loaded = load_config_from(tmp.path()).unwrap();
        assert_eq!(loaded.config, expected);
        assert!(loaded.warning.unwrap().contains("show_notifications"));
        assert!(!loaded.api_base_restored);
        save_config_to(tmp.path(), &loaded.config).unwrap();

        let reopened = load_config_from(tmp.path()).unwrap();
        assert_eq!(reopened.config, expected);
        assert!(reopened.warning.is_none());
        let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(saved["extension"], input["extension"]);
        assert!(!tmp.path().join(CONFIG_BACKUP_NAME).exists());
    }

    #[test]
    fn load_should_repair_invalid_v1_fields_independently_and_warn_without_their_values() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join(CONFIG_FILE_NAME);
        let expected = AppConfig {
            language: "en".into(),
            show_notifications: false,
            retry_count: 0,
            ..Default::default()
        };
        let mut input = json!(expected);
        input["max_recording_duration_sec"] = json!(0);
        input["vad_silence_threshold_sec"] = json!(31);
        input["recording_mode"] = json!("TEST-MARKER");
        input["hotkey"] = json!("TEST-MARKER");
        input["enhance_enabled"] = json!(1);
        input["stt_model"] = json!(" ");
        input["enhance_model"] = Value::Null;
        input["api_base_url"] = json!("https://example.invalid/TEST-MARKER");
        fs::write(&path, input.to_string()).unwrap();

        let loaded = load_config_from(tmp.path()).unwrap();

        assert_eq!(loaded.config, expected);
        assert!(loaded.api_base_restored);
        let warning = loaded.warning.unwrap();
        assert!(warning.contains("max_recording_duration_sec"));
        assert!(warning.contains("vad_silence_threshold_sec"));
        assert!(!warning.contains("TEST-MARKER"));
        let reopened = load_config_from(tmp.path()).unwrap();
        assert_eq!(reopened.config, expected);
        assert!(reopened.warning.is_none());
        assert!(!reopened.api_base_restored);
    }

    #[test]
    fn load_should_check_json_numbers_before_narrowing_them() {
        let tmp = TempDir::new().unwrap();
        let mut input = json!(AppConfig::default());
        input["max_recording_duration_sec"] = json!(10.5);
        input["vad_silence_threshold_sec"] = json!(30.0000001);
        fs::write(tmp.path().join(CONFIG_FILE_NAME), input.to_string()).unwrap();

        let loaded = load_config_from(tmp.path()).unwrap();

        assert_eq!(loaded.config, AppConfig::default());
        let warning = loaded.warning.unwrap();
        assert!(warning.contains("max_recording_duration_sec"));
        assert!(warning.contains("vad_silence_threshold_sec"));
    }

    #[test]
    fn load_should_repair_only_the_api_base_when_invalid_or_missing_in_v1() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join(CONFIG_FILE_NAME);
        let config = AppConfig {
            hotkey: "Alt+R".to_string(),
            language: "ru".to_string(),
            max_recording_duration_sec: 90,
            ..Default::default()
        };
        let mut expected = serde_json::to_value(&config).unwrap();
        expected["extra_field"] = Value::from(true);

        for invalid in [
            None,
            Some(Value::Null),
            Some(Value::from(42)),
            Some(Value::from("https://example.invalid")),
            Some(Value::from("http://127.0.0.1:8080")),
        ] {
            let mut input = expected.clone();
            if let Some(value) = invalid {
                input["api_base_url"] = value;
            } else {
                input.as_object_mut().unwrap().remove("api_base_url");
            }
            fs::write(&path, input.to_string()).unwrap();

            let loaded = load_config_from(tmp.path()).unwrap();
            assert!(loaded.api_base_restored);
            assert_eq!(loaded.config, config);
            let saved: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
            assert_eq!(saved, expected);
            assert!(!load_config_from(tmp.path()).unwrap().api_base_restored);
        }
    }

    #[test]
    fn load_should_keep_repaired_settings_when_rewrite_fails() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join(CONFIG_FILE_NAME);
        let input = AppConfig {
            api_base_url: "https://example.invalid".to_string(),
            language: "ru".to_string(),
            ..Default::default()
        };
        let original = serde_json::to_string(&input).unwrap();
        fs::write(&path, &original).unwrap();
        let ConfigFile::V1(fields) = read_config_file(tmp.path()) else {
            panic!("expected v1 config");
        };
        // Пока загружалась v1, другая версия приложения записала файл v2.
        // Самостоятельно исправлять новый файл нельзя.
        let newer = r#"{"config_version":2}"#;
        fs::write(&path, newer).unwrap();
        let loaded = load_v1(tmp.path(), &fields);

        assert!(loaded.api_base_restored);
        assert_eq!(loaded.config.api_base_url, BASE_URL);
        assert_eq!(loaded.config.language, "ru");
        assert!(loaded.warning.unwrap().contains("memory only"));
        assert_eq!(fs::read_to_string(path).unwrap(), newer);
    }

    #[test]
    fn load_should_leave_future_config_untouched_when_api_base_is_invalid() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join(CONFIG_FILE_NAME);
        let original = r#"{"config_version":2,"api_base_url":null,"new_field":true}"#;
        fs::write(&path, original).unwrap();

        let loaded = load_config_from(tmp.path()).unwrap();

        assert_eq!(loaded.config, AppConfig::default());
        assert!(!loaded.api_base_restored);
        assert_eq!(loaded.warning.as_deref(), Some(VERSION_WARNING));
        let changed = AppConfig {
            language: "ru".into(),
            ..Default::default()
        };
        for candidate in [changed, AppConfig::default()] {
            let err = save_config_to(tmp.path(), &candidate).unwrap_err();
            assert!(err.to_string().contains("config_version"));
            assert_eq!(fs::read_to_string(&path).unwrap(), original);
        }
        assert!(!tmp.path().join(CONFIG_BACKUP_NAME).exists());
    }

    #[test]
    fn load_should_use_defaults_in_memory_when_the_file_is_unreadable() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join(CONFIG_FILE_NAME);
        fs::create_dir(&path).unwrap();

        let loaded = load_config_from(tmp.path()).unwrap();

        assert_eq!(loaded.config, AppConfig::default());
        assert_eq!(loaded.warning.as_deref(), Some(READ_WARNING));
        assert!(save_config_to(tmp.path(), &loaded.config).is_err());
        assert!(path.is_dir());
        assert!(!tmp.path().join(CONFIG_BACKUP_NAME).exists());
    }

    #[test]
    fn save_should_never_replace_a_foreign_temporary_file() {
        let tmp = TempDir::new().unwrap();
        let pending = tmp.path().join("config.json.tmp");
        fs::write(&pending, "other write").unwrap();

        save_config_to(tmp.path(), &AppConfig::default()).unwrap();

        assert_eq!(fs::read_to_string(pending).unwrap(), "other write");
        assert_eq!(
            load_config_from(tmp.path()).unwrap().config,
            AppConfig::default()
        );
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 2);
    }

    #[test]
    fn write_should_clean_up_its_own_temporary_file_when_rename_fails() {
        let tmp = TempDir::new().unwrap();
        fs::create_dir(tmp.path().join(CONFIG_FILE_NAME)).unwrap();
        assert!(write_json(tmp.path(), &json!(AppConfig::default())).is_err());
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn save_should_reject_an_untrusted_api_base_before_writing() {
        let tmp = TempDir::new().unwrap();
        let path = tmp.path().join(CONFIG_FILE_NAME);
        save_config_to(tmp.path(), &AppConfig::default()).unwrap();
        let original = fs::read(&path).unwrap();
        let input = AppConfig {
            api_base_url: "https://example.invalid/TEST-URL".to_string(),
            ..Default::default()
        };

        let err = save_config_to(tmp.path(), &input).unwrap_err();

        assert!(!err.to_string().contains("TEST-URL"));
        assert_eq!(fs::read(path).unwrap(), original);
        assert_eq!(fs::read_dir(tmp.path()).unwrap().count(), 1);
    }

    #[test]
    fn load_should_fallback_to_default_when_corrupted() {
        // Given
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("voicedictator");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join(CONFIG_FILE_NAME), "{ invalid json !!!").unwrap();

        // When
        let config = load_config_from(&dir).unwrap().config;

        // Then - должен вернуть дефолтный конфиг
        assert_eq!(config.config_version, 1);
        assert_eq!(config.hotkey, "Ctrl+Shift+S");
        assert_eq!(
            fs::read_to_string(dir.join(CONFIG_BACKUP_NAME)).unwrap(),
            "{ invalid json !!!"
        );
        assert!(load_config_from(&dir).unwrap().warning.is_none());
    }

    #[test]
    fn save_should_create_directory_if_not_exists() {
        // Given
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("deep").join("nested").join("config");
        let config = AppConfig::default();

        // When
        save_config_to(&dir, &config).unwrap();

        // Then
        assert!(dir.join(CONFIG_FILE_NAME).exists());
    }

    #[test]
    fn save_should_produce_pretty_json() {
        // Given
        let tmp = TempDir::new().unwrap();
        let dir = tmp.path().join("voicedictator");
        let config = AppConfig::default();

        // When
        save_config_to(&dir, &config).unwrap();
        let content = fs::read_to_string(dir.join(CONFIG_FILE_NAME)).unwrap();

        // Then - pretty JSON содержит переносы строк и пробелы
        assert!(content.contains('\n'));
        assert!(content.contains("  "));
        assert!(content.contains("\"config_version\""));
    }
}
