#![allow(dead_code)]

use tracing::{info, warn};

use crate::error::{AppError, Result};

/// Имя сервиса в OS keychain.
const SERVICE_NAME: &str = "voicedictator";

/// Имя пользователя (ключ) в OS keychain.
const USERNAME: &str = "openai-api-key";

// В ошибки приложения не переносим подробности ответа системного хранилища.
fn key_entry() -> Result<keyring::Entry> {
    keyring::Entry::new(SERVICE_NAME, USERNAME)
        .map_err(|_| AppError::Config("failed to create keyring entry".into()))
}

/// Сохраняет API-ключ в OS keychain.
pub fn store_api_key(key: &str) -> Result<()> {
    let entry = key_entry()?;
    entry
        .set_password(key)
        .map_err(|_| AppError::Config("failed to store API key in keychain".into()))?;
    info!("API key stored in OS keychain");
    Ok(())
}

/// Загружает API-ключ из OS keychain. Возвращает `None` если ключ не сохранен.
pub fn load_api_key() -> Result<Option<String>> {
    let entry = key_entry()?;
    match entry.get_password() {
        Ok(key) => Ok(Some(key)),
        Err(keyring::Error::NoEntry) => Ok(None),
        Err(_) => {
            warn!("Failed to load API key from keychain");
            Err(AppError::Config(
                "failed to load API key from keychain".into(),
            ))
        }
    }
}

/// Удаляет API-ключ из OS keychain.
pub fn delete_api_key() -> Result<()> {
    let entry = key_entry()?;
    match entry.delete_credential() {
        Ok(()) => {
            info!("API key deleted from OS keychain");
            Ok(())
        }
        Err(keyring::Error::NoEntry) => {
            info!("No API key to delete from OS keychain");
            Ok(())
        }
        Err(_) => Err(AppError::Config(
            "failed to delete API key from keychain".into(),
        )),
    }
}

/// Проверяет наличие API-ключа в OS keychain.
pub fn has_api_key() -> bool {
    key_entry()
        .map(|entry| entry.get_password().is_ok())
        .unwrap_or(false)
}
