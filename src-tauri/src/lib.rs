pub mod auth;
pub mod cli;
pub mod orchestrator;
pub mod providers;
pub mod secrets;
pub mod selftest;
pub mod settings;
pub mod sysadmin;

use sysadmin::safety;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // `sovereign-ai.exe --self-test`: verify the install without opening a window.
    if std::env::args().skip(1).any(|a| a == "--self-test") {
        std::process::exit(selftest::run_cli());
    }

    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(sysadmin::RunRegistry::default())
        .manage(safety::SafetyState::default())
        .manage(orchestrator::ChatState::default())
        .manage(auth::LoginState::default())
        .manage(settings::SettingsState::load_default())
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
            orchestrator::chat_send,
            orchestrator::chat_cancel,
            selftest::run_self_test,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
