use crate::config::key_check::KeyStatus;
use crate::notifications::DictationIssue;
use crate::state::AppState;

pub(super) fn choose(ru: bool, en: &'static str, russian: &'static str) -> &'static str {
    if ru {
        russian
    } else {
        en
    }
}

#[derive(Clone, serde::Serialize)]
pub(super) struct Item {
    pub action: &'static str,
    pub label: &'static str,
    icon: &'static str,
    tone: &'static str,
    shortcut: Option<String>,
    pub disabled: bool,
}

impl Item {
    fn new(
        action: &'static str,
        label: &'static str,
        icon: &'static str,
        tone: &'static str,
    ) -> Self {
        Self {
            action,
            label,
            icon,
            tone,
            shortcut: None,
            disabled: false,
        }
    }
}

pub(super) struct Snapshot {
    pub state: AppState,
    pub session: u64,
    pub elapsed_ms: u64,
    pub can_cancel: bool,
    pub editing: bool,
    pub key: KeyStatus,
    pub issue: Option<DictationIssue>,
    pub has_review: bool,
    pub hotkey: String,
    pub theme: String,
    pub language: String,
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Frame {
    pub revision: u64,
    pub language: String,
    pub theme: String,
    pub status: &'static str,
    tone: &'static str,
    elapsed_ms: Option<u64>,
    recording: bool,
    pub issue: Option<DictationIssue>,
    pub items: Vec<Item>,
    pub confirm: Option<&'static str>,
}

impl Snapshot {
    pub fn busy(&self) -> bool {
        !matches!(self.state, AppState::Idle | AppState::Error)
    }

    fn needs_key(&self) -> bool {
        matches!(self.key, KeyStatus::Missing | KeyStatus::Rejected)
    }

    pub fn icon_state(&self) -> AppState {
        if self.state == AppState::Idle
            && (self.issue.is_some() || !matches!(self.key, KeyStatus::Accepted))
        {
            AppState::Error
        } else {
            self.state
        }
    }

    fn text(&self, en: &'static str, russian: &'static str) -> &'static str {
        choose(self.language == "ru", en, russian)
    }

    pub fn status(&self) -> &'static str {
        match self.state {
            AppState::Idle if self.issue.is_some() => {
                self.text("Needs attention", "Требует внимания")
            }
            AppState::Idle => match self.key {
                KeyStatus::Missing => self.text("API key needed", "Нужен ключ"),
                KeyStatus::Checking => self.text("Checking key", "Проверка ключа"),
                KeyStatus::Rejected => self.text("Key rejected", "Ключ отклонён"),
                KeyStatus::Unverified { .. } => self.text("Key not verified", "Ключ не проверен"),
                KeyStatus::Accepted => self.text("Ready", "Готово к записи"),
            },
            AppState::Error => self.text("Error", "Ошибка"),
            AppState::Recording => self.text("Recording", "Запись"),
            AppState::Enhancing | AppState::Pasting if self.editing => {
                self.text("Editing", "Правка")
            }
            AppState::Transcribing | AppState::Enhancing | AppState::Pasting => {
                self.text("Transcribing", "Распознавание")
            }
        }
    }

    pub fn tooltip(&self) -> String {
        let line = if let Some(issue) = &self.issue {
            issue.localized(self.language == "ru").message()
        } else {
            format!("Voice Dictator · {}", self.status())
        };
        // NOTIFYICONDATAW::szTip включает завершающий NUL.
        let mut length = 0;
        line.chars()
            .take_while(|c| {
                length += c.len_utf16();
                length < 128
            })
            .collect()
    }

    pub fn exit_warning(&self) -> &'static str {
        match self.state {
            AppState::Recording => self.text("The recording will be lost", "Запись будет потеряна"),
            AppState::Pasting if !self.can_cancel => self.text(
                "Exit after delivery completes",
                "Выход после завершения выдачи",
            ),
            _ => self.text(
                "Exiting stops processing without a result",
                "Обработка прервётся без результата",
            ),
        }
    }

    pub fn frame(&self, revision: u64, confirm: bool) -> Frame {
        let t = |en, ru| self.text(en, ru);
        let mut items = Vec::with_capacity(5);
        let mut primary = match self.state {
            AppState::Recording => Item::new(
                "stop",
                t("Stop recording", "Остановить запись"),
                "stop",
                "live",
            ),
            AppState::Transcribing | AppState::Enhancing | AppState::Pasting => Item::new(
                "cancel",
                t("Cancel processing", "Отменить обработку"),
                "cancel",
                "peach",
            ),
            AppState::Error => Item::new(
                "ack",
                t("Dismiss error", "Скрыть ошибку"),
                "cancel",
                "yellow",
            ),
            AppState::Idle if self.needs_key() => Item::new(
                "key",
                t("Connect OpenAI", "Подключить OpenAI"),
                "key",
                "yellow",
            ),
            AppState::Idle => Item::new(
                "start",
                t("Start recording", "Начать запись"),
                "mic",
                "cyan",
            ),
        };
        if matches!(primary.action, "start" | "stop") {
            primary.shortcut = Some(self.hotkey.clone());
        }
        primary.disabled = primary.action == "cancel" && !self.can_cancel;
        items.push(primary);
        if self.state == AppState::Recording {
            items.push(Item::new(
                "cancel",
                t("Cancel recording", "Отменить запись"),
                "cancel",
                "peach",
            ));
        }
        items.push(Item::new(
            "show",
            t("Open Voice Dictator", "Открыть Voice Dictator"),
            "open",
            "teal",
        ));
        if !self.busy() {
            if self.has_review {
                items.push(Item::new(
                    "review",
                    t("View result", "Открыть результат"),
                    "file",
                    "lilac",
                ));
            }
            items.push(Item::new(
                "settings",
                t("Settings", "Настройки"),
                "settings",
                "yellow",
            ));
        }
        items.push(Item::new("quit", t("Exit", "Выход"), "quit", "peach"));
        Frame {
            revision,
            language: self.language.clone(),
            theme: self.theme.clone(),
            status: self.status(),
            tone: match self.icon_state() {
                AppState::Idle => "ok",
                AppState::Error => "yellow",
                AppState::Recording => "live",
                _ => "cyan",
            },
            elapsed_ms: self.busy().then_some(self.elapsed_ms),
            recording: self.state == AppState::Recording,
            issue: self
                .issue
                .as_ref()
                .map(|issue| issue.localized(self.language == "ru")),
            items,
            confirm: (confirm && self.busy()).then(|| self.exit_warning()),
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Exit {
    Ignore,
    Ask,
    CancelSession,
    WaitForDelivery,
    Now,
}

pub(super) fn exit_decision(state: AppState, session: u64, confirmed: Option<u64>) -> Exit {
    match (state, confirmed) {
        (_, Some(stale)) if stale != session => Exit::Ignore,
        (AppState::Idle | AppState::Error, Some(_)) => Exit::Ignore,
        (AppState::Idle | AppState::Error, None) => Exit::Now,
        (_, None) => Exit::Ask,
        (AppState::Pasting, Some(_)) => Exit::WaitForDelivery,
        (_, Some(_)) => Exit::CancelSession,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::ApiError;
    use crate::config::schema::RecordingMode;
    use crate::state::{AppEvent, SharedAppState};

    fn snapshot(state: AppState) -> Snapshot {
        Snapshot {
            state,
            session: 11,
            elapsed_ms: 6000,
            can_cancel: true,
            editing: false,
            key: KeyStatus::Accepted,
            issue: None,
            has_review: false,
            hotkey: "Ctrl+Shift+S".into(),
            language: "en".into(),
            theme: "dark".into(),
        }
    }

    #[test]
    fn idle_issue_should_change_the_icon_without_blocking_the_next_recording() {
        let issue = DictationIssue::transcription(ApiError::CreditBalanceExhausted.into());
        for mode in [RecordingMode::Toggle, RecordingMode::PushToTalk] {
            let shared = SharedAppState::new(mode);
            shared.dispatch(&AppEvent::Failed(issue.message()));
            shared.dispatch(&AppEvent::ErrorAcknowledged);
            let mut view = snapshot(shared.current_state());
            view.issue = Some(issue.clone());
            assert_eq!(view.icon_state(), AppState::Error);
            assert_eq!(view.frame(1, false).items[0].action, "start");
            assert_eq!(shared.ensure_hotkey_change_allowed(), Ok(()));
            let event = shared.hotkey_event(true).unwrap();
            assert_eq!(shared.dispatch(&event), AppState::Recording);
        }
    }

    #[test]
    fn active_commands_and_stages_do_not_expose_disabled_editing_or_pasting() {
        for stage in [
            AppState::Transcribing,
            AppState::Enhancing,
            AppState::Pasting,
        ] {
            let mut s = snapshot(stage);
            s.can_cancel = stage != AppState::Pasting;
            let f = s.frame(1, false);
            assert_eq!(f.status, "Transcribing");
            assert_eq!(f.items[0].action, "cancel");
            assert_eq!(f.items[0].disabled, !s.can_cancel);
            assert!(!f
                .items
                .iter()
                .any(|i| matches!(i.action, "settings" | "start")));
            s.editing = true;
            s.language = "ru".into();
            assert_eq!(
                s.status(),
                if stage == AppState::Transcribing {
                    "Распознавание"
                } else {
                    "Правка"
                }
            );
        }
    }

    #[test]
    fn recording_can_be_stopped_cancelled_or_left_running() {
        let frame = snapshot(AppState::Recording).frame(1, false);
        assert_eq!(
            frame
                .items
                .iter()
                .map(|item| item.action)
                .collect::<Vec<_>>(),
            ["stop", "cancel", "show", "quit"]
        );
        assert_eq!(frame.elapsed_ms, Some(6000));
        assert!(frame.recording);
        assert_eq!(frame.items[0].shortcut.as_deref(), Some("Ctrl+Shift+S"));
    }

    #[test]
    fn connection_and_result_are_available_only_when_relevant() {
        let mut s = snapshot(AppState::Idle);
        s.key = KeyStatus::Missing;
        assert_eq!(s.frame(1, false).items[0].action, "key");
        s.key = KeyStatus::Rejected;
        assert_eq!(s.frame(1, false).items[0].action, "key");
        s.key = KeyStatus::Unverified {
            message: "TEST-PRIVATE-KEY".into(),
        };
        s.has_review = true;
        let f = s.frame(1, false);
        assert_eq!(f.items[0].action, "start");
        assert!(f.items.iter().any(|i| i.action == "review"));
        assert!(!serde_json::to_string(&f)
            .unwrap()
            .contains("TEST-PRIVATE-KEY"));
    }

    #[test]
    fn exit_confirmation_is_for_one_busy_session_only() {
        use AppState::*;
        assert_eq!(exit_decision(Idle, 7, None), Exit::Now);
        for stage in [Recording, Transcribing, Enhancing, Pasting] {
            assert_eq!(exit_decision(stage, 7, None), Exit::Ask);
            assert_eq!(exit_decision(stage, 7, Some(6)), Exit::Ignore);
        }
        assert_eq!(exit_decision(Idle, 7, Some(7)), Exit::Ignore);
        assert_eq!(exit_decision(Recording, 7, Some(7)), Exit::CancelSession);
        assert_eq!(exit_decision(Transcribing, 7, Some(7)), Exit::CancelSession);
        assert_eq!(exit_decision(Pasting, 7, Some(7)), Exit::WaitForDelivery);
    }

    #[test]
    fn api_issue_tooltips_should_fit_the_windows_tray_buffer() {
        let mut s = snapshot(AppState::Idle);
        for error in [
            ApiError::CreditBalanceExhausted,
            ApiError::InsufficientQuota,
            ApiError::Http { status: 429 },
            ApiError::RateLimited {
                retry_after_sec: 60,
            },
            ApiError::OrganizationSpendLimit,
            ApiError::OrganizationUsageLimit,
            ApiError::BillingHardLimit,
            ApiError::ProjectSpendLimit,
            ApiError::ApiKeySpendLimit,
            ApiError::AuthFailed,
            ApiError::ModelUnavailable,
            ApiError::UnsupportedParameter,
        ] {
            s.issue = Some(DictationIssue::transcription(error.into()));
            for lang in ["ru", "en"] {
                s.language = lang.into();
                assert!(s.tooltip().encode_utf16().count() < 128);
                assert!(s
                    .tooltip()
                    .contains(s.issue.as_ref().unwrap().localized(lang == "ru").title));
            }
        }
    }
}
