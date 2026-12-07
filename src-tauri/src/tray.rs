//! The notification-area (tray) icon. Closing the main window hides Sovereign here instead
//! of quitting (unless "Close to tray" is off in Settings). The hidden window's webview is
//! parked (see [`crate::graphics::park`]) so it stops rendering while hidden.
//!
//! Left click opens Sovereign; the menu also opens the Quick Box, docks the quick bar, and
//! quits. A second launch of `sovereign-ai.exe` focuses this one instead (single instance).

use std::sync::Mutex;

use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Manager, Wry};

use crate::graphics;
use crate::quickbox;

const OPEN: &str = "tray.open";
const QUICK: &str = "tray.quick";
const DOCK: &str = "tray.dock";
const QUIT: &str = "tray.quit";

/// The "Dock quick bar" check item, kept in step when docking changes elsewhere.
#[derive(Default)]
pub struct TrayState(Mutex<Option<CheckMenuItem<Wry>>>);

pub fn setup(app: &AppHandle) -> tauri::Result<()> {
    let status = quickbox::quickbox_status(app.clone());
    let quick_label = match &status.hotkey {
        Some(hk) => format!("Quick Box\t{hk}"),
        None => "Quick Box".to_string(),
    };
    let open = MenuItem::with_id(app, OPEN, "Open Sovereign", true, None::<&str>)?;
    let quick = MenuItem::with_id(app, QUICK, quick_label, true, None::<&str>)?;
    let dock = CheckMenuItem::with_id(app, DOCK, "Dock quick bar", true, status.docked, None::<&str>)?;
    let quit = MenuItem::with_id(app, QUIT, "Quit Sovereign", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&open, &quick, &dock, &PredefinedMenuItem::separator(app)?, &quit])?;
    app.manage(TrayState(Mutex::new(Some(dock))));

    let mut tray = TrayIconBuilder::with_id("sovereign")
        .tooltip("Sovereign AI")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            OPEN => {
                let _ = show_main(app);
            }
            QUICK => {
                let _ = quickbox::toggle(app);
            }
            DOCK => {
                let docked = !quickbox::quickbox_status(app.clone()).docked;
                let _ = quickbox::set_quickbar_docked(app.clone(), docked);
            }
            QUIT => app.exit(0),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
                let _ = show_main(tray.app_handle());
            }
        });
    if let Some(icon) = app.default_window_icon() {
        tray = tray.icon(icon.clone());
    }
    tray.build(app)?;
    Ok(())
}

/// Keeps the tray's check mark in step with the quick bar.
pub fn sync_docked(app: &AppHandle, docked: bool) {
    if let Some(state) = app.try_state::<TrayState>()
        && let Ok(guard) = state.0.lock()
        && let Some(item) = guard.as_ref()
    {
        let _ = item.set_checked(docked);
    }
}

pub fn show_main(app: &AppHandle) -> tauri::Result<()> {
    if let Some(main) = app.get_webview_window(quickbox::MAIN) {
        graphics::unpark(&main);
        main.show()?;
        main.unminimize()?;
        main.set_focus()?;
    }
    Ok(())
}

/// The main window's close button: hide to the tray (and park the webview), or quit.
pub fn close_main(app: &AppHandle) -> bool {
    if !graphics::close_to_tray(app) || app.tray_by_id("sovereign").is_none() {
        return false;
    }
    if let Some(main) = app.get_webview_window(quickbox::MAIN) {
        let _ = main.hide();
        graphics::park(&main);
    }
    true
}
