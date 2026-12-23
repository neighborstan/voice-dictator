mod api;
mod audio;
#[cfg(windows)]
mod autostart;
mod config;
mod enhance;
mod error;
mod hotkey;
mod indicator;
#[cfg(windows)]
mod instance;
mod logging;
mod notifications;
mod paste;
mod pipeline;
mod state;
mod stt;
mod tray;
mod workspace;

pub(crate) use workspace::show_main;
#[allow(dead_code, unused_imports)]
mod vad;

use tauri::{AppHandle, Emitter, Manager, Runtime};

use crate::config::key_check::{self, KeyCheck, KeyStatus};
use crate::config::schema::AppConfig;
use crate::config::settings::Settings;
use crate::pipeline::{PipelineState, ResultText};
use crate::state::{AppEvent, AppState, SharedAppState};

// --- Tauri commands ---

#[tauri::command]
fn get_config(
    window: tauri::WebviewWindow,
    settings: tauri::State<'_, Settings>,
) -> Result<AppConfig, String> {
    workspace::require_content(&window)?;
    Ok(settings.current())
}

#[tauri::command]
fn get_autostart(window: tauri::WebviewWindow) -> Result<&'static str, String> {
    workspace::require_main(&window)?;
    #[cfg(windows)]
    return Ok(autostart::status());
    #[cfg(not(windows))]
    Ok("unsupported")
}

#[derive(serde::Serialize)]
struct Feedback {
    key: KeyStatus,
    rejected: bool,
    issue: Option<notifications::DictationIssue>,
}

#[tauri::command]
fn get_feedback(
    window: tauri::WebviewWindow,
    settings: tauri::State<'_, Settings>,
    state: tauri::State<'_, PipelineState>,
    check: tauri::State<'_, KeyCheck>,
) -> Result<Feedback, String> {
    workspace::require_main(&window)?;
    // В Settings для отказа ключа есть отдельная строка с действием.
    let ru = settings.current().ui_language == "ru";
    let issue = state
        .last_issue()
        .filter(|issue| !issue.rejected_key)
        .map(|issue| issue.localized(ru));
    Ok(Feedback {
        key: check.status(),
        rejected: check.access_status() == KeyStatus::Rejected,
        issue,
    })
}

fn feedback_changed<R: Runtime>(app: &AppHandle<R>) {
    if app.emit_to("settings", "feedback-changed", ()).is_err() {
        tracing::warn!("could not refresh the status in Settings");
    }
}

#[tauri::command]
async fn save_config(
    window: tauri::WebviewWindow,
    app: AppHandle,
    updated_config: serde_json::Value,
    autostart: Option<bool>,
) -> Result<AppConfig, String> {
    workspace::require_main(&window)?;
    apply_settings(
        app,
        config::settings::from_command(updated_config)?,
        autostart,
    )
    .await
}

#[tauri::command]
async fn reset_config(window: tauri::WebviewWindow, app: AppHandle) -> Result<AppConfig, String> {
    workspace::require_main(&window)?;
    apply_settings(app, AppConfig::default(), Some(false)).await
}

/// Операции выполняются целиком на главном потоке, как события клавиш
/// и трея. Не ждём ответ плагина с блокировкой настроек в рабочем потоке.
async fn apply_settings(
    app: AppHandle,
    mut desired: AppConfig,
    autostart: Option<bool>,
) -> Result<AppConfig, String> {
    #[cfg(not(windows))]
    if autostart == Some(true) {
        return Err("Could not change Windows startup".into());
    }
    let (send, receive) = tokio::sync::oneshot::channel();
    let handle = app.clone();
    app.run_on_main_thread(move || {
        let settings = handle.state::<Settings>();
        let shared = handle.state::<SharedAppState>();
        // Тема и язык применяются отдельно из любого окна. В запоздалом
        // черновике записи могут остаться прежние значения.
        let current = settings.current();
        desired.ui_language = current.ui_language;
        desired.theme = current.theme;
        #[cfg(windows)]
        let mut startup = autostart::Change::new(autostart);
        let result = settings.apply(&shared, &handle, desired, |config| {
            #[cfg(windows)]
            startup.apply_once()?;
            config::storage::save_config(config).map_err(|error| error.to_string())
        });
        #[cfg(windows)]
        let result = startup.finish(result);
        let _ = send.send(result.map(|warning| {
            if handle.state::<PipelineState>().last_issue()
                == Some(notifications::DictationIssue::hotkey_unavailable())
            {
                pipeline::publish_issue(&handle, None);
            }
            if let Some(message) = warning {
                notifications::notify_settings_warning(&handle, message);
            }
            workspace::config_changed(&handle);
            settings.current()
        }));
    })
    .map_err(|_| "Could not start saving settings.")?;
    receive
        .await
        .map_err(|_| "Could not confirm settings were saved.")?
}

/// Обновления хранилища и статуса проходят в той же очереди, что и хоткей.
/// Сеть не блокирует эту очередь. Устаревший ответ не меняет ни окно, ни трей.
fn start_key_check<R: Runtime>(app: &AppHandle<R>, key: String, revision: u64) {
    feedback_changed(app);
    tray::update_tray(app, app.state::<SharedAppState>().current_state());
    let base_url = app.state::<Settings>().current().api_base_url;
    let handle = app.clone();
    tauri::async_runtime::spawn(async move {
        let status = key_check::verify(&base_url, &key).await;
        drop(key);
        let app = handle.clone();
        if handle
            .run_on_main_thread(move || {
                if !app.state::<KeyCheck>().finish(revision, status.clone()) {
                    return;
                }
                if status == KeyStatus::Rejected {
                    let issue = notifications::DictationIssue::rejected_key();
                    if app.state::<SharedAppState>().current_state() == AppState::Idle {
                        notifications::notify_issue(&app, &issue);
                    }
                    if app.state::<PipelineState>().last_issue().is_none() {
                        pipeline::publish_issue(&app, Some(issue));
                    }
                } else if app.state::<KeyCheck>().access_status() != KeyStatus::Rejected
                    && app
                        .state::<PipelineState>()
                        .last_issue()
                        .is_some_and(|issue| issue.rejected_key)
                {
                    pipeline::publish_issue(&app, None);
                }
                feedback_changed(&app);
                if app.state::<SharedAppState>().current_state() == AppState::Idle {
                    tray::update_tray(&app, AppState::Idle);
                }
            })
            .is_err()
        {
            tracing::warn!("could not apply the API key check result");
        }
    });
}

fn check_saved_key<R: Runtime>(app: &AppHandle<R>) {
    let check = app.state::<KeyCheck>();
    if check.status() == KeyStatus::Checking {
        return;
    }
    let status = match config::secrets::load_api_key() {
        Ok(Some(key)) => return start_key_check(app, key, check.recheck()),
        Ok(None) => KeyStatus::Missing,
        Err(_) => KeyStatus::Unverified {
            message: "Could not read the system key store. Check access and try again.".into(),
        },
    };
    check.finish(check.recheck(), status);
    feedback_changed(app);
    tray::update_tray(app, app.state::<SharedAppState>().current_state());
}

#[tauri::command]
fn recheck_api_key(window: tauri::WebviewWindow, app: AppHandle) -> Result<(), String> {
    workspace::require_main(&window)?;
    check_saved_key(&app);
    Ok(())
}

/// Сохраняет API-ключ в OS keychain.
#[tauri::command]
fn save_api_key(window: tauri::WebviewWindow, app: AppHandle, key: String) -> Result<(), String> {
    workspace::require_main(&window)?;
    let key = key.trim();
    if key.is_empty() {
        return Err("Enter an API key.".into());
    }
    config::secrets::store_api_key(key).map_err(|e| e.to_string())?;
    start_key_check(&app, key.to_owned(), app.state::<KeyCheck>().begin());
    Ok(())
}

/// Проверяет валидность API-ключа запросом к OpenAI API.
///
/// Отправляет GET /v1/models с переданным ключом.
/// 2xx -> true (валиден), 401 -> false (невалиден), иное -> error.
#[tauri::command]
async fn validate_api_key(
    window: tauri::WebviewWindow,
    key: String,
    settings: tauri::State<'_, Settings>,
) -> Result<bool, String> {
    workspace::require_main(&window)?;
    let base_url = settings.current().api_base_url;
    check_key(&base_url, &key).await
}

async fn check_key(base_url: &str, key: &str) -> Result<bool, String> {
    match api::ApiClient::validate_key(base_url, key).await {
        Ok(false) => {
            tracing::warn!("API key check failed: authentication rejected (HTTP 401)");
            Ok(false)
        }
        Ok(true) => Ok(true),
        Err(error) => {
            tracing::warn!(%error, "API key check failed");
            Err(format!("API key check failed: {error}"))
        }
    }
}

#[tauri::command]
fn get_result_text(
    window: tauri::WebviewWindow,
    result: tauri::State<'_, ResultText>,
    visible_id: Option<u64>,
) -> Option<pipeline::ResultPayload> {
    result.latest(window.label(), visible_id)
}

#[tauri::command]
fn copy_to_clipboard(
    window: tauri::WebviewWindow,
    result: tauri::State<'_, ResultText>,
    id: u64,
    version: String,
    latest_id: u64,
) -> Result<(), String> {
    result.copy(window.label(), id, &version, latest_id)
}

fn open_connection<R: Runtime>(app: &AppHandle<R>) {
    if let Err(error) = show_main(app, "api") {
        tracing::error!(%error, "could not open connection settings");
        notifications::notify_error(app, "Could not open settings");
    }
}

// --- Core dispatch ---

/// Применяет событие к state machine, обновляет tray и отправляет уведомление.
///
/// Перед началом записи проверяет наличие API-ключа. Если ключ не задан,
/// открывает настройки и показывает уведомление.
pub(crate) fn dispatch_and_update<R: Runtime>(app: &AppHandle<R>, event: AppEvent) {
    dispatch_from(app, event, pipeline::Origin::Tray);
}

fn dispatch_from<R: Runtime>(app: &AppHandle<R>, event: AppEvent, source: pipeline::Origin) {
    if matches!(
        event,
        AppEvent::HotkeyPressed | AppEvent::HotkeyDown | AppEvent::StartRecording
    ) {
        let shared = app.state::<SharedAppState>();
        if shared.current_state() == AppState::Idle {
            let status = app.state::<KeyCheck>().access_status();
            if status == KeyStatus::Rejected {
                notifications::notify_issue(app, &notifications::DictationIssue::rejected_key());
                open_connection(app);
                return;
            }
            if status == KeyStatus::Missing || !config::secrets::has_api_key() {
                notifications::notify_error(app, "Add your API key in OpenAI");
                open_connection(app);
                return;
            }
        }
    }

    let shared = app.state::<SharedAppState>();
    if matches!(event, AppEvent::Cancel | AppEvent::HotkeyPressed)
        && shared.current_state() == AppState::Pasting
    {
        // Следующая сессия может начаться только после завершения доставки.
        app.state::<pipeline::PipelineState>().cancel_delivery();
        tray::update_tray(app, AppState::Pasting);
        return;
    }
    let (old, new) = shared.dispatch_with_old(&event);

    if old == new {
        return;
    }

    handle_transition_side_effects(app, old, new, source);
    if shared.current_state() == new {
        // Фиксируем поле до работы с меню трея и индикатором.
        tray::update_tray(app, new);
        notifications::notify_state_change(app, old, new);
    }
}

/// Handles pipeline side effects triggered by state transitions.
fn handle_transition_side_effects<R: Runtime>(
    app: &AppHandle<R>,
    old: AppState,
    new: AppState,
    source: pipeline::Origin,
) {
    match (old, new) {
        (AppState::Idle, AppState::Recording) => {
            app.state::<hotkey::ShortcutCapture>().set(false);
            pipeline::start_recording(app, app.state::<Settings>().current(), source);
        }
        (AppState::Recording, AppState::Transcribing) => {
            pipeline::stop_recording(app);
        }
        (AppState::Recording | AppState::Transcribing | AppState::Enhancing, AppState::Idle) => {
            pipeline::cancel_pipeline(app);
            notifications::notify_delivery(app, notifications::DeliveryOutcome::Cancelled, None);
        }
        _ => {}
    }
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    #[cfg(windows)]
    let _instance = match instance::acquire() {
        Ok(Some(guard)) => guard,
        Ok(None) => return,
        Err(error) => {
            logging::init_logging();
            tracing::error!(%error, "could not check for another running instance");
            return;
        }
    };
    logging::init_logging();

    tracing::info!("VoiceDictator starting");

    #[cfg(windows)]
    let at_login = autostart::on_launch();
    #[cfg(not(windows))]
    let at_login = false;

    let config::storage::LoadedConfig {
        config: app_config,
        api_base_restored,
        warning,
    } = config::storage::load_config().unwrap_or_else(|e| {
        tracing::error!(error = %e, "failed to load config, using defaults");
        Default::default()
    });

    let recording_mode = app_config.recording_mode.clone();

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_notification::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(hotkey::on_shortcut_event)
                .build(),
        )
        .manage(SharedAppState::new(recording_mode))
        .manage(Settings::new(app_config))
        .manage(KeyCheck::default())
        .manage(hotkey::ShortcutCapture::default())
        .manage(PipelineState::new())
        .manage(ResultText::default())
        .manage(indicator::Indicator::default())
        .invoke_handler(tauri::generate_handler![
            indicator::get_indicator,
            tray::get_tray,
            tray::fit_popup,
            tray::tray_action,
            workspace::get_session,
            workspace::control_session,
            workspace::set_shortcut_capture,
            workspace::set_appearance,
            get_config,
            get_autostart,
            get_feedback,
            save_config,
            reset_config,
            recheck_api_key,
            save_api_key,
            validate_api_key,
            get_result_text,
            copy_to_clipboard,
        ])
        .setup(move |app| {
            tray::create_tray(app)?;
            indicator::setup(app.handle());
            if api_base_restored {
                notifications::notify_address_restored(app.handle());
            }

            if let Some(message) = warning {
                notifications::notify_settings_warning(app.handle(), &message);
            }

            check_saved_key(app.handle());
            let needs_setup = !at_login && app.state::<KeyCheck>().status() == KeyStatus::Missing;
            if let Err(error) = app.state::<Settings>().register_initial(app.handle()) {
                tracing::warn!(%error, "hotkey unavailable, use tray menu");
                let issue = notifications::DictationIssue::hotkey_unavailable();
                notifications::notify_issue(app.handle(), &issue);
                pipeline::publish_issue(app.handle(), Some(issue));
            } else if !needs_setup && app.state::<Settings>().current().show_notifications {
                indicator::show(app.handle(), indicator::Stage::Startup);
            }

            tray::update_tray(app.handle(), AppState::Idle);
            if needs_setup {
                open_connection(app.handle());
            }

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app, event| {
            if let tauri::RunEvent::ExitRequested { code, api, .. } = event {
                if stay_in_tray(code, app.webview_windows().is_empty()) {
                    api.prevent_exit();
                    tracing::info!("last window closed, keeping tray active");
                }
            }
        });
}

// Tauri запрашивает выход без кода при уничтожении последнего окна.
// Явный Quit передаёт код и при выходе после завершения доставки.
fn stay_in_tray(exit_code: Option<i32>, no_windows: bool) -> bool {
    exit_code.is_none() && no_windows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn closing_last_window_keeps_hotkey_alive_but_quit_can_exit() {
        assert!(stay_in_tray(None, true));
        assert!(!stay_in_tray(None, false));
        for no_windows in [true, false] {
            assert!(!stay_in_tray(Some(0), no_windows));
            assert!(!stay_in_tray(Some(1), no_windows));
        }
    }
}
