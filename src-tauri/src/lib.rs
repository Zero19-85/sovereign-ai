pub mod auth;
pub mod cli;
pub mod db;
pub mod graphics;
pub mod hardware;
pub mod orchestrator;
pub mod providers;
pub mod quickbox;
pub mod secrets;
pub mod selftest;
pub mod settings;
pub mod sysadmin;
pub mod tray;

use sysadmin::safety;
use tauri::Manager;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // `sovereign-ai.exe --self-test`: verify the install without opening a window.
    if std::env::args().skip(1).any(|a| a == "--self-test") {
        std::process::exit(selftest::run_cli());
    }

    let (database, db_error) = db::Db::open_default();
    if let Some(e) = &db_error {
        eprintln!("Sovereign: chat history is not being saved this session: {e}");
    }

    tauri::Builder::default()
        // Must come first: a second launch focuses this instance (which may be in the tray).
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            let _ = tray::show_main(app);
        }))
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .manage(sysadmin::RunRegistry::default())
        .manage(safety::SafetyState::default())
        .manage(orchestrator::ChatState::default())
        .manage(auth::LoginState::default())
        .manage(settings::SettingsState::load_default())
        .manage(hardware::HardwareState::default())
        .manage(quickbox::QuickBoxState::default())
        .manage(tray::TrayState::default())
        .manage(database)
        .setup(|app| {
            let handle = app.handle();
            hardware::warm_cache(handle);
            // Windows are created here, with the saved GPU mode's WebView2 arguments.
            graphics::create_windows(handle)?;
            quickbox::setup(handle);
            if let Err(e) = tray::setup(handle) {
                eprintln!("Sovereign: no tray icon, so closing the window quits: {e}");
            }
            let _ = app.get_webview_window(quickbox::MAIN).map(|w| w.set_focus());
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            sysadmin::check_admin_status,
            sysadmin::run_powershell_stream,
            sysadmin::cancel_powershell,
            safety::get_safety_tier,
            safety::set_safety_tier,
            safety::resolve_proposal,
            safety::analyze_powershell_command,
            safety::submit_gated_command,
            auth::get_provider_statuses,
            auth::trigger_provider_login,
            settings::get_provider_settings,
            settings::save_provider_settings,
            providers::catalog::get_model_catalog,
            orchestrator::chat_send,
            orchestrator::chat_cancel,
            hardware::get_hardware_profile,
            hardware::get_live_metrics,
            db::history_list,
            db::history_load,
            db::history_rename,
            db::history_delete,
            db::audit_list,
            db::get_prefs,
            db::set_pref,
            quickbox::quickbox_status,
            quickbox::quickbox_toggle,
            quickbox::quickbox_hide,
            quickbox::quickbox_submit,
            quickbox::set_quickbar_docked,
            graphics::graphics_status,
            graphics::set_graphics_mode,
            graphics::set_close_to_tray,
            graphics::restart_app,
            selftest::run_self_test,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
