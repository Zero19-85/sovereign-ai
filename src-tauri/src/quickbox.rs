//! The Quick Box: a frameless, acrylic, Windows 11 search-style pill that floats just above
//! the taskbar. **Alt + Space** (or Ctrl + Alt + Space if another app, such as PowerToys
//! Run, already owns Alt + Space) toggles it from anywhere. Typing a question and pressing
//! Enter expands it into the full Sovereign workspace with that question as a new chat.
//!
//! Two modes:
//! - **Pop-up** (default): appears on the hotkey and hides on Escape or when it loses focus.
//! - **Docked quick bar**: stays visible above the taskbar, always on top, until undocked.
//!   The choice is saved in the database (`prefs.quickbar.docked`).
//!
//! The window itself is declared in `tauri.conf.json` (label `quickbox`, hidden at start);
//! this module positions it, rounds its corners through DWM, and moves focus between it and
//! the main window. Closing the main window hides Sovereign to the tray (see [`crate::tray`]);
//! a hidden Quick Box is parked so it uses no GPU memory until the hotkey brings it back.

use std::sync::Mutex;

use serde::Serialize;
use tauri::{AppHandle, Emitter, Manager, PhysicalPosition, WebviewWindow, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::db::Db;
use crate::graphics;
use crate::tray;

pub const LABEL: &str = "quickbox";
pub const MAIN: &str = "main";
/// To the main window: `{ text, deck }` to start a chat and/or open a workload deck.
pub const SUBMIT_EVENT: &str = "quickbox://submit";
/// To every window: [`QuickBoxStatus`] after a change.
pub const STATE_EVENT: &str = "quickbox://state";
/// To the Quick Box: focus and select the input.
pub const FOCUS_EVENT: &str = "quickbox://focus";

const PREF_DOCKED: &str = "quickbar.docked";
/// Tried in order; the first one Windows lets us register wins.
const HOTKEYS: &[&str] = &["Alt+Space", "Ctrl+Alt+Space"];

#[derive(Default)]
pub struct QuickBoxState(Mutex<Inner>);

#[derive(Default, Clone)]
struct Inner {
    docked: bool,
    hotkey: Option<String>,
    hotkey_error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickBoxStatus {
    pub docked: bool,
    /// The registered global shortcut, e.g. "Alt+Space".
    pub hotkey: Option<String>,
    pub hotkey_error: Option<String>,
    pub visible: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SubmitPayload {
    pub text: Option<String>,
    pub deck: Option<String>,
}

fn inner(app: &AppHandle) -> Inner {
    app.state::<QuickBoxState>().0.lock().map(|g| g.clone()).unwrap_or_default()
}

fn update(app: &AppHandle, f: impl FnOnce(&mut Inner)) {
    if let Ok(mut g) = app.state::<QuickBoxState>().0.lock() {
        f(&mut g);
    }
}

fn status(app: &AppHandle) -> QuickBoxStatus {
    let i = inner(app);
    QuickBoxStatus {
        docked: i.docked,
        hotkey: i.hotkey,
        hotkey_error: i.hotkey_error,
        visible: quickbox(app).and_then(|w| w.is_visible().ok()).unwrap_or(false),
    }
}

fn quickbox(app: &AppHandle) -> Option<WebviewWindow> {
    app.get_webview_window(LABEL)
}

/// Called once from `setup`: registers the hotkey, wires window events and restores docking.
pub fn setup(app: &AppHandle) {
    let docked = app.try_state::<Db>().and_then(|db| db.get_pref(PREF_DOCKED)).is_some_and(|v| v == "true");
    update(app, |i| i.docked = docked);

    register_hotkey(app);

    if let Some(win) = quickbox(app) {
        round_corners(&win);
        let handle = app.clone();
        win.on_window_event(move |e| {
            // Pop-up mode: clicking anywhere else dismisses it, like Windows Search.
            if let WindowEvent::Focused(false) = e
                && !inner(&handle).docked
            {
                hide(&handle);
            }
        });
        if docked {
            let _ = show(app, false);
        }
    }

    if let Some(main) = app.get_webview_window(MAIN) {
        let handle = app.clone();
        main.on_window_event(move |e| {
            if let WindowEvent::CloseRequested { api, .. } = e {
                if tray::close_main(&handle) {
                    api.prevent_close();
                } else {
                    handle.exit(0);
                }
            }
        });
    }
}

fn register_hotkey(app: &AppHandle) {
    let mut errors = Vec::new();
    for hk in HOTKEYS {
        let result = app.global_shortcut().on_shortcut(*hk, |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                let _ = toggle(app);
            }
        });
        match result {
            Ok(()) => {
                update(app, |i| {
                    i.hotkey = Some((*hk).to_string());
                    i.hotkey_error = (!errors.is_empty()).then(|| errors.join("; "));
                });
                return;
            }
            Err(e) => errors.push(format!("{hk}: {e}")),
        }
    }
    update(app, |i| i.hotkey_error = Some(format!("No global shortcut available ({})", errors.join("; "))));
}

/// Hotkey: in pop-up mode shows or hides the box; when docked, focuses it.
pub fn toggle(app: &AppHandle) -> tauri::Result<()> {
    let Some(win) = quickbox(app) else { return Ok(()) };
    let visible = win.is_visible()?;
    if visible && !inner(app).docked && win.is_focused()? {
        hide(app);
    } else {
        show(app, true)?;
    }
    let _ = app.emit(STATE_EVENT, status(app));
    Ok(())
}

fn show(app: &AppHandle, focus: bool) -> tauri::Result<()> {
    let Some(win) = quickbox(app) else { return Ok(()) };
    place(app, &win)?;
    graphics::unpark(&win);
    win.show()?;
    if focus {
        win.set_focus()?;
        let _ = win.emit_to(LABEL, FOCUS_EVENT, ());
    }
    Ok(())
}

/// Centers the box horizontally, just above the taskbar, on the monitor under the cursor.
fn place(app: &AppHandle, win: &WebviewWindow) -> tauri::Result<()> {
    let monitor = app
        .cursor_position()
        .ok()
        .and_then(|p| app.monitor_from_point(p.x, p.y).ok().flatten())
        .or(app.primary_monitor()?);
    let Some(monitor) = monitor else { return Ok(()) };
    let area = monitor.work_area();
    let size = win.outer_size()?;
    let margin = (12.0 * monitor.scale_factor()).round() as i32;
    let x = area.position.x + (area.size.width as i32 - size.width as i32) / 2;
    let y = area.position.y + area.size.height as i32 - size.height as i32 - margin;
    win.set_position(PhysicalPosition::new(x, y))
}

/// Windows 11 rounds the corners of normal windows only; ask DWM to round this one too,
/// so the acrylic backdrop follows the pill's shape.
#[cfg(windows)]
fn round_corners(win: &WebviewWindow) {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
    if let Ok(hwnd) = win.hwnd() {
        let pref = DWMWCP_ROUND;
        unsafe {
            DwmSetWindowAttribute(
                hwnd.0 as _,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                &pref as *const _ as *const core::ffi::c_void,
                std::mem::size_of_val(&pref) as u32,
            );
        }
    }
}

#[cfg(not(windows))]
fn round_corners(_: &WebviewWindow) {}

/// Hides the box and parks its webview.
fn hide(app: &AppHandle) {
    if let Some(w) = quickbox(app)
        && w.is_visible().unwrap_or(false)
    {
        let _ = w.hide();
        graphics::park(&w);
    }
}

// ---------------------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------------------

#[tauri::command]
pub fn quickbox_status(app: AppHandle) -> QuickBoxStatus {
    status(&app)
}

#[tauri::command]
pub fn quickbox_toggle(app: AppHandle) -> Result<(), String> {
    toggle(&app).map_err(|e| e.to_string())
}

/// Escape in the box: hide it (a docked bar just gives focus back).
#[tauri::command]
pub fn quickbox_hide(app: AppHandle) -> Result<(), String> {
    if !inner(&app).docked {
        hide(&app);
    }
    Ok(())
}

/// Expands into the workspace: shows the main window and hands it the question and/or deck.
#[tauri::command]
pub fn quickbox_submit(app: AppHandle, text: Option<String>, deck: Option<String>) -> Result<(), String> {
    let text = text.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
    if text.as_ref().is_some_and(|t| t.len() > 32_000) {
        return Err("That's too long for the Quick Box; paste it into the main chat.".into());
    }
    tray::show_main(&app).map_err(|e| e.to_string())?;
    app.emit_to(MAIN, SUBMIT_EVENT, SubmitPayload { text, deck }).map_err(|e| e.to_string())?;
    if !inner(&app).docked {
        hide(&app);
    }
    Ok(())
}

#[tauri::command]
pub fn set_quickbar_docked(app: AppHandle, docked: bool) -> Result<QuickBoxStatus, String> {
    update(&app, |i| i.docked = docked);
    if let Some(db) = app.try_state::<Db>() {
        db.set_pref(PREF_DOCKED, if docked { "true" } else { "false" })?;
    }
    if let Some(w) = quickbox(&app) {
        if docked {
            show(&app, false).map_err(|e| e.to_string())?;
        } else if !w.is_focused().unwrap_or(false) {
            hide(&app);
        }
    }
    tray::sync_docked(&app, docked);
    let s = status(&app);
    let _ = app.emit(STATE_EVENT, s.clone());
    Ok(s)
}
