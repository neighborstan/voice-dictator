use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::{info, warn};

use crate::api::{is_trusted_base, BASE_URL};
use crate::config::schema::AppConfig;
use crate::error::{AppError, Result};

/// Имя файла конфигурации.
const CONFIG_FILE_NAME: &str = "config.json";

/// Имя бэкапа поврежденного конфига.
const CONFIG_BACKUP_NAME: &str = "config.json.bak";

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
}

/// Загружает конфигурацию и проверяет адрес до первого сетевого запроса.
pub fn load_config() -> Result<LoadedConfig> {
    load_config_from(&config_dir()?)
}

fn load_config_from(dir: &Path) -> Result<LoadedConfig> {
    let path = dir.join(CONFIG_FILE_NAME);
    if !path.exists() {
        info!("Config file not found, creating default at {:?}", path);
        let defaults = LoadedConfig::default();
        save_config_to(dir, &defaults.config)?;
        return Ok(defaults);
    }

    let content = fs::read_to_string(&path)
        .map_err(|e| AppError::Config(format!("failed to read config file {:?}: {}", path, e)))?;

    let Ok(mut document) = serde_json::from_str::<Value>(&content) else {
        return recover_corrupt_config(dir);
    };
    let Some(version) = document.get("config_version") else {
        return recover_corrupt_config(dir);
    };
    if version.as_u64() != Some(1) {
        warn!("Unsupported config version. Using defaults without modifying the file.");
        return Ok(LoadedConfig::default());
    }

    // Проверяем до десериализации, чтобы пропуск или неверный тип URL
    // не привёл к сбросу остальных настроек.
    let api_base_restored = !document["api_base_url"]
        .as_str()
        .is_some_and(is_trusted_base);
    if api_base_restored {
        document["api_base_url"] = Value::from(BASE_URL);
    }
    let Ok(config) = AppConfig::deserialize(&document) else {
        return recover_corrupt_config(dir);
    };
    if api_base_restored {
        warn!("Invalid or missing API base URL. Restored the default OpenAI endpoint.");
        // Сохраняем также поля v1, неизвестные этой сборке.
        if write_json(dir, &document).is_err() {
            warn!("Could not persist the repaired config. Using the default endpoint in memory.");
        }
    }
    info!("Config loaded from {:?}", path);
    Ok(LoadedConfig {
        config,
        api_base_restored,
    })
}

fn recover_corrupt_config(dir: &Path) -> Result<LoadedConfig> {
    warn!("Config file corrupted. Backing up and using defaults.");
    if let Err(e) = fs::copy(dir.join(CONFIG_FILE_NAME), dir.join(CONFIG_BACKUP_NAME)) {
        warn!("Failed to create config backup: {}", e);
    }
    let defaults = LoadedConfig::default();
    save_config_to(dir, &defaults.config)?;
    Ok(defaults)
}

/// Сохраняет конфиг в JSON-файл.
///
/// Создает каталог если не существует. Использует атомарную запись
/// (запись во временный файл + переименование).
pub fn save_config(config: &AppConfig) -> Result<()> {
    save_config_to(&config_dir()?, config)
}

fn save_config_to(dir: &Path, config: &AppConfig) -> Result<()> {
    if !is_trusted_base(&config.api_base_url) {
        return Err(AppError::Config("Untrusted API base URL".to_string()));
    }
    write_json(dir, config)
}

fn write_json(dir: &Path, config: &impl Serialize) -> Result<()> {
    let path = dir.join(CONFIG_FILE_NAME);
    fs::create_dir_all(dir).map_err(|e| {
        AppError::Config(format!(
            "failed to create config directory {:?}: {}",
            dir, e
        ))
    })?;

    let json = serde_json::to_string_pretty(config)
        .map_err(|e| AppError::Config(format!("failed to serialize config: {}", e)))?;

    // Атомарная запись: write to temp + rename
    let tmp_path = dir.join("config.json.tmp");
    fs::write(&tmp_path, &json).map_err(|e| {
        AppError::Config(format!(
            "failed to write temp config file {:?}: {}",
            tmp_path, e
        ))
    })?;

    fs::rename(&tmp_path, &path).map_err(|e| {
        AppError::Config(format!("failed to rename temp config to {:?}: {}", path, e))
    })?;

    info!("Config saved to {:?}", path);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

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
        // Каталог на месте временного файла блокирует запись на всех ОС.
        fs::create_dir(tmp.path().join("config.json.tmp")).unwrap();

        let loaded = load_config_from(tmp.path()).unwrap();

        assert!(loaded.api_base_restored);
        assert_eq!(loaded.config.api_base_url, BASE_URL);
        assert_eq!(loaded.config.language, "ru");
        assert_eq!(fs::read_to_string(path).unwrap(), original);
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
        assert_eq!(fs::read_to_string(path).unwrap(), original);
        assert!(!tmp.path().join(CONFIG_BACKUP_NAME).exists());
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
        assert!(!tmp.path().join("config.json.tmp").exists());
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
        // Бэкап должен быть создан
        assert!(dir.join(CONFIG_BACKUP_NAME).exists());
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
