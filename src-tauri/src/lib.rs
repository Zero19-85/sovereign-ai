pub mod sysadmin;

use sysadmin::safety;

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .manage(sysadmin::RunRegistry::default())
        .manage(safety::SafetyState::default())
        .invoke_handler(tauri::generate_handler![
            sysadmin::check_admin_status,
            sysadmin::run_powershell_stream,
            sysadmin::cancel_powershell,
            safety::get_safety_tier,
            safety::set_safety_tier,
            safety::resolve_proposal,
            safety::analyze_powershell_command,
            safety::submit_gated_command,
        ])
        .run(tauri::generate_context!())
        .expect("error while running tauri application");
}
