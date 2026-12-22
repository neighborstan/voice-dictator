//! Публичные подписи. Тексты статуса собираются только из известных причин.
use super::{ApiError, DeliveryOutcome, DictationIssue, Stage};

impl DictationIssue {
    pub(crate) fn localized(&self, ru: bool) -> Self {
        let mut issue = self.clone();
        if ru {
            issue.title = short(self.title);
            issue.detail = match self.cause {
                Some(error) => api_detail(error),
                None => local_detail(&self.detail).into(),
            };
        } else {
            issue.detail = self.detail.trim_end_matches('.').replace(". ", " · ");
        }
        issue
    }
}

fn api_detail(error: ApiError) -> String {
    use ApiError::*;
    match error {
        UntrustedEndpoint => "Недопустимый адрес API",
        InvalidKey => "Проверьте формат ключа",
        Client => "Не удалось подключиться к сервису",
        Request => "Не удалось подготовить запрос",
        Network => "Проверьте подключение к сети",
        Timeout => "Время ожидания истекло",
        AuthFailed => "Проверьте ключ OpenAI (HTTP 401)",
        RateLimited { retry_after_sec } => {
            return format!("Повторите через {retry_after_sec} с (HTTP 429)")
        }
        CreditBalanceExhausted => "Пополните баланс API (HTTP 429)",
        OrganizationSpendLimit => "Достигнут лимит расходов организации (HTTP 429)",
        ProjectSpendLimit => "Достигнут лимит расходов проекта (HTTP 429)",
        ApiKeySpendLimit => "Достигнут лимит расходов ключа (HTTP 429)",
        OrganizationUsageLimit => "Достигнут лимит организации (HTTP 429)",
        BillingHardLimit => "Проверьте лимит расходов API (HTTP 429)",
        InsufficientQuota => "Проверьте баланс и квоту API (HTTP 429)",
        ModelUnavailable => "Проверьте название модели и доступ к ней (HTTP 404)",
        UnsupportedParameter => "Проверьте настройки модели (HTTP 400)",
        Http { status } => {
            let text = match status {
                300..=399 => "Переадресация API заблокирована",
                400 => "Проверьте настройки модели",
                403 => "Проверьте разрешения ключа и проекта",
                429 => "Проверьте баланс и лимиты API",
                500..=599 => "Сервис недоступен",
                _ => "Запрос отклонён",
            };
            return format!("{text} (HTTP {status})");
        }
        ResponseTimeout { status } => return format!("Ответ не получен вовремя (HTTP {status})"),
        ResponseRead { status } => return format!("Не удалось прочитать ответ (HTTP {status})"),
        InvalidResponse { status } => return format!("Неожиданный формат ответа (HTTP {status})"),
    }
    .into()
}

fn local_detail(detail: &str) -> &'static str {
    match detail {
        "Open Settings and save a different hotkey, or use the tray menu." => {
            "Измените сочетание в настройках или начните запись из трея"
        }
        "Replace the saved key in Settings or check it again." => {
            "Замените ключ в разделе OpenAI или повторите проверку"
        }
        "Check your microphone and try again." => "Проверьте микрофон и повторите запись",
        "Processing stopped. Try recording again." => "Обработка прервана · Повторите запись",
        "Could not encode audio. Try recording again." => {
            "Ошибка кодирования звука · Повторите запись"
        }
        "Check the microphone and microphone permissions." => "Проверьте доступ к микрофону",
        "Recording discarded. Check auto-stop in Settings." => {
            "Проверьте настройки автоматической остановки"
        }
        "Audio capture stopped. Recording discarded. Check the microphone." => {
            "Запись прервалась · Проверьте микрофон"
        }
        "Audio capture failed. Recording discarded." => "Не удалось получить звук с микрофона",
        "Set an API key in Settings." => "Добавьте ключ в разделе OpenAI",
        "Check access to the system key store." => "Проверьте доступ к хранилищу ключей",
        "Try recording a longer phrase." => "Запишите более длинную фразу",
        "Could not show the result" => delivery(DeliveryOutcome::ResultFailed),
        "Check your clipboard" => delivery(DeliveryOutcome::RestoreFailed),
        "Could not restore clipboard or show result" => {
            delivery(DeliveryOutcome::RestoreAndResultFailed)
        }
        _ => "Проверьте настройки",
    }
}

pub(super) fn delivery(outcome: DeliveryOutcome) -> &'static str {
    use DeliveryOutcome::*;
    match outcome {
        PasteSent | ReviewShown => "Готово",
        ClipboardOnly if cfg!(target_os = "macos") => "Вставьте через Cmd+V",
        ClipboardOnly => "Вставьте через Ctrl+V",
        ResultShown => "Скопируйте текст из окна",
        ResultFailed => "Не удалось показать результат",
        Cancelled => "Отменено",
        RestoreFailed => "Проверьте буфер обмена",
        RestoreAndResultFailed => "Не удалось восстановить буфер и открыть результат",
    }
}

pub(super) fn settings_warning(message: &str, ru: bool) -> String {
    if !ru {
        return message.trim_end_matches('.').replace(". ", " · ");
    }
    if message.starts_with("An inactive shortcut") {
        "Прежнее сочетание ещё занято · Повторите сохранение".into()
    } else if message.contains("Could not save repaired") {
        "Восстановленные настройки доступны до перезапуска".into()
    } else if let Some(fields) = message.strip_prefix("Restored defaults for ") {
        format!(
            "Восстановлены настройки по умолчанию для {}",
            fields.trim_end_matches('.')
        )
    } else if message.contains("config.json.bak") {
        "Сброшены настройки · Прежний файл сохранён в config.json.bak".into()
    } else {
        "Не удалось загрузить настройки · Применены исходные значения".into()
    }
}

#[cfg(windows)]
pub(crate) fn localized_stage(stage: Stage, ru: bool) -> Stage {
    match stage {
        Stage::Error { title, hint } if ru => Stage::Error {
            title: short(title),
            hint: short(hint),
        },
        _ => stage,
    }
}

// Подписи индикатора должны поместиться в одну строку.
fn short(message: &str) -> &'static str {
    match message {
        "Recording failed" => "Сбой записи",
        "Silence detection failed" => "Ошибка автостопа",
        "API key not configured" => "Нужен ключ API",
        "Could not load API key" => "Ключ недоступен",
        "Recording too short" => "Слишком короткая запись",
        "Text delivery error" => "Ошибка выдачи текста",
        "Text enhancement failed" => "Правка не удалась",
        "Hotkey unavailable" => "Сочетание занято",
        "No speech detected" => "Речь не обнаружена",
        "Transcription failed" => "Сбой распознавания",
        "API key rejected" => "Ключ отклонён",
        "API credits exhausted" => "Баланс API исчерпан",
        "API quota exceeded" => "Исчерпана квота API",
        "API key spending limit" => "Лимит расходов ключа",
        "Organization spending limit" => "Лимит организации",
        "Organization usage limit" => "Лимит организации",
        "Project spending limit" => "Лимит расходов проекта",
        "API spending limit" => "Лимит расходов API",
        "API rate limit" => "Слишком много запросов",
        "API limit reached" => "Достигнут лимит API",
        "No connection" | "Network error" => "Нет соединения",
        "Request timed out" => "Истекло время ожидания",
        "Model unavailable" => "Модель недоступна",
        "Unsupported model settings" => "Проверьте модель",
        "API error — see the tray" => "Ошибка API · См. трей",
        "See the tray for details" => "Подробности в трее",
        "Choose a shortcut in Settings" => "Выберите другое сочетание",
        "Check your key in Settings" | "Replace your OpenAI key" => "Замените ключ OpenAI",
        "Check your network" => "Проверьте подключение",
        "Check your microphone" => "Проверьте микрофон",
        "Original text ready" => "Исходный текст готов",
        "Original · Press Ctrl+V" => "Исходный текст · Ctrl+V",
        "Original · Copy from result" => "Исходный текст в окне",
        "Could not open Result" => "Результат недоступен",
        "Clipboard restore failed" => "Сбой восстановления",
        "Check your clipboard" => "Проверьте буфер обмена",
        _ => "Ошибка диктовки",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::notifications::{delivery_issue, result_message};

    #[test]
    fn translation_keeps_the_action_and_safe_limit() {
        let issue = DictationIssue::transcription(ApiError::ProjectSpendLimit.into());
        let ru = issue.localized(true);
        assert!(ru.detail.contains("проекта"));
        assert_eq!(ru.action, issue.action);
        assert_eq!(ru.title, "Сбой распознавания");
        assert!(!ru.detail.ends_with('.'));
        assert!(issue.localized(false).detail.contains("Project"));
    }

    #[test]
    fn review_with_error_reports_original_even_with_notifications_off() {
        let outcome = DeliveryOutcome::ReviewShown;
        let issue = delivery_issue(outcome, Some(ApiError::Network));
        let (title, body) = result_message(outcome, false, issue.as_ref(), true).unwrap();
        assert!(title.contains("Оригинал"));
        assert!(body.contains("Готово"));
        assert!(body.contains("подключение"));
    }
}
