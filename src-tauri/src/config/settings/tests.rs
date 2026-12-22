use std::cell::{Cell, RefCell};
use std::collections::HashSet;

use serde_json::json;

use super::*;
use crate::config::schema::RecordingMode;
use crate::config::storage::{load_config_from, save_config_to};
use crate::state::{AppEvent, AppState};

#[derive(Default)]
struct Keyboard {
    keys: RefCell<HashSet<Shortcut>>,
    occupied: Cell<Option<Shortcut>>,
    stuck: Cell<Option<Shortcut>>,
    calls: Cell<usize>,
}

impl Registrar for Keyboard {
    fn register(&self, shortcut: Shortcut) -> Result<(), String> {
        self.calls.set(self.calls.get() + 1);
        if self.occupied.get() == Some(shortcut) || !self.keys.borrow_mut().insert(shortcut) {
            return Err("unavailable".into());
        }
        Ok(())
    }

    fn unregister(&self, shortcut: Shortcut) -> Result<(), String> {
        self.calls.set(self.calls.get() + 1);
        if self.stuck.get() == Some(shortcut) {
            return Err("release failed".into());
        }
        assert!(self.keys.borrow_mut().remove(&shortcut));
        Ok(())
    }
}

fn custom() -> AppConfig {
    AppConfig {
        hotkey: "Alt+R".into(),
        language: "ru".into(),
        recording_mode: RecordingMode::PushToTalk,
        enhance_enabled: false,
        ..AppConfig::default()
    }
}

fn key(config: &AppConfig) -> Shortcut {
    parse_hotkey(&config.hotkey).unwrap()
}

#[test]
fn appearance_is_independent_of_shortcut_registration_and_drafts() {
    let before = custom();
    let settings = Settings::new(before.clone());
    assert!(settings
        .set_appearance("de".into(), "dark".into(), |_| unreachable!())
        .is_err());
    assert!(settings
        .set_appearance("ru".into(), "light".into(), |_| Err("read only".into()))
        .is_err());
    assert_eq!(settings.current(), before);
    let after = settings
        .set_appearance("en".into(), "light".into(), |_| Ok(()))
        .unwrap();
    assert_eq!(after.language, "ru");
    assert_eq!(
        after,
        AppConfig {
            theme: "light".into(),
            ..before
        }
    );
    assert_eq!(settings.current(), after);
}

struct Fixture {
    settings: Settings,
    keyboard: Keyboard,
    shared: SharedAppState,
    disk: RefCell<AppConfig>,
}

impl Fixture {
    fn new(initial: AppConfig) -> Self {
        let keyboard = Keyboard::default();
        let settings = Settings::new(initial.clone());
        settings.register_initial(&keyboard).unwrap();
        Self {
            settings,
            keyboard,
            shared: SharedAppState::new(initial.recording_mode.clone()),
            disk: RefCell::new(initial),
        }
    }

    fn save(&self, desired: AppConfig) -> Result<Option<&'static str>, String> {
        self.settings
            .apply(&self.shared, &self.keyboard, desired, |config| {
                assert!(self.keyboard.keys.borrow().contains(&key(config)));
                self.disk.replace(config.clone());
                Ok(())
            })
    }

    fn assert_applied(&self, expected: &AppConfig) {
        assert_eq!(&*self.disk.borrow(), expected);
        assert_eq!(&self.settings.current(), expected);
        assert_eq!(self.shared.recording_mode(), expected.recording_mode);
        assert!(self.settings.binding_for(key(expected)).is_some());
        assert_eq!(*self.keyboard.keys.borrow(), HashSet::from([key(expected)]));
    }
}

#[test]
#[cfg(windows)]
fn paste_shortcut_must_remain_available_to_the_target_editor() {
    let original = AppConfig::default();
    let f = Fixture::new(original.clone());
    for hotkey in ["Ctrl+V", "Control+KeyV"] {
        let mut desired = custom();
        desired.hotkey = hotkey.into();
        assert!(f.save(desired).unwrap_err().contains("Ctrl+V"));
        f.assert_applied(&original);
    }
    assert!(parse_hotkey("Ctrl+Shift+V").is_ok());
}

#[test]
fn save_and_reset_should_switch_only_after_the_file_is_ready() {
    let dir = tempfile::tempdir().unwrap();
    let original = AppConfig::default();
    let f = Fixture::new(original.clone());
    save_config_to(dir.path(), &original).unwrap();
    let old = f.settings.binding_for(key(&original)).unwrap();

    for desired in [custom(), original.clone()] {
        let previous = f.settings.current();
        f.settings
            .apply(&f.shared, &f.keyboard, desired.clone(), |candidate| {
                assert_eq!(f.settings.current(), previous);
                assert!(f.settings.binding_for(key(candidate)).is_none());
                assert!(f.settings.binding_for(key(&previous)).is_some());
                assert_eq!(f.keyboard.keys.borrow().len(), 2);
                save_config_to(dir.path(), candidate).map_err(|e| e.to_string())
            })
            .unwrap();
        let reloaded = load_config_from(dir.path()).unwrap();
        assert_eq!(reloaded.config, desired);
        f.disk.replace(reloaded.config);
        f.assert_applied(&desired);
        assert!(
            !f.settings.is_current(&old),
            "stale key release must not stop a new recording"
        );
    }
}

#[test]
fn invalid_or_occupied_shortcut_should_keep_the_previous_binding_on_repeat_save() {
    let original = AppConfig::default();
    let f = Fixture::new(original.clone());
    let binding = f.settings.binding_for(key(&original)).unwrap();
    let mut invalid = custom();
    invalid.hotkey = "Ctrl++R".into();
    assert!(f.save(invalid).is_err());
    assert_eq!(f.keyboard.calls.get(), 1);
    f.keyboard.occupied.set(Some(key(&custom())));
    assert!(f.save(custom()).is_err());
    f.assert_applied(&original);
    f.save(original.clone()).unwrap();
    assert_eq!(f.keyboard.calls.get(), 2);
    assert!(f.settings.is_current(&binding));
    f.assert_applied(&original);
}

#[test]
fn reset_should_use_applied_hotkey_even_if_draft_already_shows_default() {
    let f = Fixture::new(custom());
    let reset = AppConfig::default();
    f.keyboard.occupied.set(Some(key(&reset)));
    assert!(f.save(reset.clone()).is_err());
    f.assert_applied(&custom());
    f.keyboard.occupied.set(None);
    f.save(reset.clone()).unwrap();
    f.assert_applied(&reset);
}

#[test]
fn failed_write_should_leave_previous_key_working_for_save_and_reset() {
    let f = Fixture::new(custom());
    let original = f.settings.binding_for(key(&custom())).unwrap();
    let same_key = AppConfig {
        language: "en".into(),
        ..custom()
    };
    for next in [same_key, AppConfig::default()] {
        let error = f
            .settings
            .apply(&f.shared, &f.keyboard, next, |_| {
                assert!(f.keyboard.keys.borrow().contains(&key(&custom())));
                Err("write failed".into())
            })
            .unwrap_err();
        assert_eq!(error, "write failed");
        assert!(f.settings.is_current(&original));
        f.assert_applied(&custom());
    }
}

#[test]
fn save_should_retry_the_same_hotkey_after_failed_startup() {
    let original = AppConfig::default();
    let settings = Settings::new(original.clone());
    let keyboard = Keyboard::default();
    keyboard.occupied.set(Some(key(&original)));
    assert!(settings.register_initial(&keyboard).is_err());
    assert!(settings.binding_for(key(&original)).is_none());
    keyboard.occupied.set(None);
    settings
        .apply(
            &SharedAppState::default(),
            &keyboard,
            original.clone(),
            |_| Ok(()),
        )
        .unwrap();
    assert!(settings.binding_for(key(&original)).is_some());
    assert_eq!(keyboard.calls.get(), 2);
}

#[test]
fn held_hotkey_should_stay_active_until_release_and_new_mode_should_wait_for_idle() {
    let f = Fixture::new(custom());
    let original = f.settings.binding_for(key(&custom())).unwrap();
    let press = f.shared.hotkey_event(true).unwrap();
    assert!(f.save(AppConfig::default()).is_err());
    assert_eq!(f.shared.dispatch(&press), AppState::Recording);
    assert!(f.save(AppConfig::default()).is_err());
    // Другая запись тех же клавиш не требует перерегистрации.
    let alias = AppConfig {
        hotkey: "  ALT+KeyR  ".into(),
        ..AppConfig::default()
    };
    f.save(alias).unwrap();
    assert!(f.settings.is_current(&original));
    assert_eq!(f.shared.recording_mode(), RecordingMode::PushToTalk);
    let release = f.shared.hotkey_event(false).unwrap();
    assert_eq!(release, AppEvent::HotkeyUp);
    for event in [
        release,
        AppEvent::TranscriptionDone,
        AppEvent::EnhancementDone,
    ] {
        f.shared.dispatch(&event);
        assert!(f.save(AppConfig::default()).is_err());
    }
    assert_eq!(f.shared.current_state(), AppState::Pasting);
    assert_eq!(f.keyboard.calls.get(), 1);
    assert_eq!(f.shared.dispatch(&AppEvent::PasteDone), AppState::Idle);
    assert_eq!(f.shared.recording_mode(), RecordingMode::Toggle);
    assert_eq!(f.settings.current().hotkey, "ALT+KeyR");
}

#[test]
fn invalid_fields_should_fail_before_any_registration_or_write() {
    let f = Fixture::new(AppConfig::default());
    let mut invalid = custom();
    invalid.max_recording_duration_sec = 121;
    assert_eq!(f.save(invalid).unwrap_err(), MAX_DURATION_ERROR);
    let mut invalid = custom();
    invalid.vad_silence_threshold_sec = f32::NAN;
    assert_eq!(f.save(invalid).unwrap_err(), SILENCE_THRESHOLD_ERROR);
    assert_eq!(f.keyboard.calls.get(), 1);
    f.assert_applied(&AppConfig::default());
}

#[test]
fn ipc_should_reject_bad_types_and_ranges_before_narrowing() {
    let input = serde_json::to_value(custom()).unwrap();
    for invalid in [json!(-1), json!(10.5), json!(121), json!(null), json!("60")] {
        let mut fields = input.clone();
        fields["max_recording_duration_sec"] = invalid;
        assert_eq!(from_command(fields).unwrap_err(), MAX_DURATION_ERROR);
    }
    for invalid in [
        json!(0.99999999),
        json!(30.0000001),
        json!(null),
        json!("1"),
    ] {
        let mut fields = input.clone();
        fields["vad_silence_threshold_sec"] = invalid;
        assert_eq!(from_command(fields).unwrap_err(), SILENCE_THRESHOLD_ERROR);
    }
    assert_eq!(from_command(input).unwrap(), custom());
}

#[test]
fn failed_old_key_release_should_roll_back_the_file_and_candidate() {
    let f = Fixture::new(custom());
    f.keyboard.stuck.set(Some(key(&custom())));
    assert!(f.save(AppConfig::default()).is_err());
    f.assert_applied(&custom());
}

#[test]
fn failed_candidate_cleanup_should_ignore_its_events_and_retry_release() {
    let f = Fixture::new(custom());
    let next = AppConfig::default();
    f.keyboard.stuck.set(Some(key(&next)));
    let error = f
        .settings
        .apply(&f.shared, &f.keyboard, next.clone(), |_| {
            Err("write failed".into())
        })
        .unwrap_err();
    assert!(error.contains(RELEASE_WARNING));
    assert!(f.settings.binding_for(key(&next)).is_none());
    assert!(f.settings.binding_for(key(&custom())).is_some());
    f.keyboard.stuck.set(None);
    f.save(next.clone()).unwrap();
    f.assert_applied(&next);
}

#[test]
fn failed_rollback_should_match_the_new_file_and_ignore_the_old_key() {
    let f = Fixture::new(custom());
    let next = AppConfig::default();
    f.keyboard.stuck.set(Some(key(&custom())));
    let warning = f
        .settings
        .apply(&f.shared, &f.keyboard, next.clone(), |cfg| {
            if cfg == &custom() {
                return Err("rollback failed".into());
            }
            f.disk.replace(cfg.clone());
            Ok(())
        })
        .unwrap();
    assert_eq!(warning, Some(RELEASE_WARNING));
    assert_eq!(f.settings.current(), *f.disk.borrow());
    assert!(f.settings.binding_for(key(&custom())).is_none());
    assert!(f.settings.binding_for(key(&next)).is_some());
    f.keyboard.stuck.set(None);
    assert_eq!(f.save(next.clone()).unwrap(), None);
    f.assert_applied(&next);
}

#[cfg(windows)]
#[test]
fn numpad_equal_should_not_register_an_unrelated_letter_on_windows() {
    assert!(parse_hotkey("Ctrl+NumpadEqual").is_err());
    assert!(parse_hotkey("Ctrl+Equal").is_ok());
    assert!(parse_hotkey("Ctrl+E").is_ok());
}
