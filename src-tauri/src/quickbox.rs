//! The Quick Box: a frameless, acrylic, Windows 11 search-style pill that floats just above
//! the taskbar. **Alt + Space** (or Ctrl + Alt + Space if another app, such as PowerToys
//! Run, already owns Alt + Space) toggles it from anywhere. Typing a question and pressing
//! Enter expands it into the full Sovereign workspace with that question as a new chat.
//!
//! The hotkey can be changed in Drawer › System (`set_quickbox_hotkey`); the choice is saved
//! as `prefs.quickbox.hotkey`. A new combination is registered before the old one is released,
//! so a combination another app owns is refused and the old hotkey keeps working.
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
use tauri_plugin_global_shortcut::{Code, GlobalShortcutExt, Modifiers, Shortcut, ShortcutState};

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
/// The user's own hotkey, if they picked one.
const PREF_HOTKEY: &str = "quickbox.hotkey";
/// Tried in order (after the user's own, if any); the first one Windows lets us register wins.
const HOTKEYS: &[&str] = &["Alt+Space", "Ctrl+Alt+Space"];

#[derive(Default)]
pub struct QuickBoxState(Mutex<Inner>);

#[derive(Default, Clone)]
struct Inner {
    docked: bool,
    hotkey: Option<String>,
    hotkey_error: Option<String>,
    /// The registered hotkey is the user's own choice, not a default.
    hotkey_custom: bool,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct QuickBoxStatus {
    pub docked: bool,
    /// The registered global shortcut, e.g. "Alt+Space".
    pub hotkey: Option<String>,
    pub hotkey_error: Option<String>,
    /// `hotkey` is one the user picked (so "Reset to default" means something).
    pub hotkey_custom: bool,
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
        hotkey_custom: i.hotkey_custom,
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

    let saved = app.try_state::<Db>().and_then(|db| db.get_pref(PREF_HOTKEY));
    register_hotkey(app, saved.as_deref());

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

/// Registers `preferred` (the user's saved hotkey) if Windows allows it, else the first free default.
fn register_hotkey(app: &AppHandle, preferred: Option<&str>) {
    let mut errors = Vec::new();
    let candidates = preferred.into_iter().map(|p| (p, true)).chain(HOTKEYS.iter().map(|d| (*d, false)));
    for (hk, custom) in candidates {
        let result = parse_hotkey(hk).and_then(|s| bind(app, s).map(|()| s));
        match result {
            Ok(s) => {
                update(app, |i| {
                    i.hotkey = Some(label(&s));
                    i.hotkey_custom = custom;
                    i.hotkey_error = (!errors.is_empty()).then(|| errors.join("; "));
                });
                return;
            }
            Err(e) => errors.push(format!("{hk}: {e}")),
        }
    }
    update(app, |i| {
        i.hotkey = None;
        i.hotkey_custom = false;
        i.hotkey_error = Some(format!("No global shortcut available ({})", errors.join("; ")));
    });
}

fn bind(app: &AppHandle, shortcut: Shortcut) -> Result<(), String> {
    app.global_shortcut()
        .on_shortcut(shortcut, |app, _shortcut, event| {
            if event.state == ShortcutState::Pressed {
                let _ = toggle(app);
            }
        })
        .map_err(|e| e.to_string())
}

fn unbind(app: &AppHandle, hotkey: &str) {
    if let Ok(s) = parse_hotkey(hotkey) {
        let _ = app.global_shortcut().unregister(s);
    }
}

/// Parses "Ctrl+Alt+K"-style text. Accepts Win / Windows / Meta for the Windows key.
fn parse_hotkey(text: &str) -> Result<Shortcut, String> {
    let words: Vec<String> = text
        .split('+')
        .map(|w| match w.trim().to_ascii_lowercase().as_str() {
            "win" | "windows" | "meta" => "Super".to_string(),
            _ => w.trim().to_string(),
        })
        .collect();
    words.join("+").parse::<Shortcut>().map_err(|_| format!("\"{text}\" isn't a key combination Sovereign understands"))
}

/// The display (and saved) form: "Ctrl+Alt+Shift+Win+Key", which [`parse_hotkey`] reads back.
fn label(s: &Shortcut) -> String {
    let mut out = String::new();
    for (m, name) in [(Modifiers::CONTROL, "Ctrl+"), (Modifiers::ALT, "Alt+"), (Modifiers::SHIFT, "Shift+"), (Modifiers::SUPER, "Win+")] {
        if s.mods.contains(m) {
            out.push_str(name);
        }
    }
    let key = s.key.to_string();
    let key = key.strip_prefix("Key").or_else(|| key.strip_prefix("Digit")).filter(|k| k.len() == 1).map(str::to_string).unwrap_or(key);
    out.push_str(&key);
    out
}

/// Checks a hotkey the user typed and returns its canonical label. Refuses combinations that
/// would take a basic Windows or editing shortcut away from every other app.
pub fn validate_hotkey(text: &str) -> Result<String, String> {
    let s = parse_hotkey(text)?;
    let label = label(&s);
    let main_mods = Modifiers::CONTROL | Modifiers::ALT | Modifiers::SUPER;
    let high_f = matches!(
        s.key,
        Code::F13 | Code::F14 | Code::F15 | Code::F16 | Code::F17 | Code::F18 | Code::F19 | Code::F20 | Code::F21 | Code::F22 | Code::F23 | Code::F24
    );
    if !s.mods.intersects(main_mods) && !high_f {
        return Err(format!("{label} would block that key in every app. Add Ctrl, Alt or Win."));
    }
    const RESERVED: &[(&str, &str)] = &[
        ("Alt+F4", "closes windows"),
        ("Alt+Tab", "switches windows"),
        ("Alt+Escape", "switches windows"),
        ("Ctrl+Escape", "opens Start"),
        ("Ctrl+Shift+Escape", "opens Task Manager"),
        ("Ctrl+Alt+Delete", "is the Windows security screen"),
        ("Ctrl+Alt+Shift+W", "is reserved for the desktop-shell failsafe"),
    ];
    if let Some((_, why)) = RESERVED.iter().find(|(r, _)| parse_hotkey(r).is_ok_and(|r| r.id() == s.id())) {
        return Err(format!("{label} {why}; pick another combination."));
    }
    let is_char = s.key.to_string().starts_with("Key") || s.key.to_string().starts_with("Digit");
    if s.mods == Modifiers::CONTROL && is_char {
        return Err(format!("{label} would take that shortcut (copy, paste, save…) away from every app. Add Alt or Shift."));
    }
    Ok(label)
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

/// Changes the Quick Box hotkey; `None` (or "") goes back to the default. The new combination
/// is registered before the old one is released, so a refused change leaves the old one working.
#[tauri::command]
pub fn set_quickbox_hotkey(app: AppHandle, hotkey: Option<String>) -> Result<QuickBoxStatus, String> {
    let current = inner(&app).hotkey;
    let db = app.try_state::<Db>();
    match hotkey.as_deref().map(str::trim).filter(|h| !h.is_empty()) {
        Some(text) => {
            let wanted = validate_hotkey(text)?;
            let same = current.as_deref().and_then(|c| parse_hotkey(c).ok()).map(|c| c.id()) == parse_hotkey(&wanted).ok().map(|w| w.id());
            if !same {
                bind(&app, parse_hotkey(&wanted)?)
                    .map_err(|_| format!("{wanted} is already taken by Windows or another app. Try a different combination."))?;
            }
            if let Some(db) = &db
                && let Err(e) = db.set_pref(PREF_HOTKEY, &wanted)
            {
                if !same {
                    unbind(&app, &wanted);
                }
                return Err(e);
            }
            if !same && let Some(old) = &current {
                unbind(&app, old);
            }
            update(&app, |i| {
                i.hotkey = Some(wanted);
                i.hotkey_custom = true;
                i.hotkey_error = None;
            });
        }
        None => {
            if let Some(db) = &db {
                db.delete_pref(PREF_HOTKEY)?;
            }
            if let Some(old) = &current {
                unbind(&app, old);
            }
            register_hotkey(&app, None);
        }
    }
    let s = status(&app);
    let _ = app.emit(STATE_EVENT, s.clone());
    Ok(s)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_canonical_and_round_trip() {
        assert_eq!(validate_hotkey("alt+space").unwrap(), "Alt+Space");
        assert_eq!(validate_hotkey("Shift+Ctrl+KeyK").unwrap(), "Ctrl+Shift+K");
        assert_eq!(validate_hotkey("Ctrl+Alt+Digit1").unwrap(), "Ctrl+Alt+1");
        assert_eq!(validate_hotkey("Win+Alt+Backquote").unwrap(), "Alt+Win+Backquote");
        assert_eq!(validate_hotkey("F13").unwrap(), "F13");
        for text in ["Alt+Space", "Ctrl+Alt+Space", "Ctrl+Shift+K", "Alt+Win+Backquote", "Ctrl+Alt+Numpad1", "Alt+ArrowUp", "Ctrl+Alt+F5"] {
            let a = parse_hotkey(text).unwrap();
            let b = parse_hotkey(&label(&a)).unwrap();
            assert_eq!(a.id(), b.id(), "{text} -> {}", label(&a));
        }
    }

    #[test]
    fn refuses_combinations_that_break_other_apps() {
        for bad in ["K", "Shift+K", "Space", "Ctrl+C", "Ctrl+V", "Alt+F4", "Alt+Tab", "Ctrl+Shift+Escape", "Ctrl+Alt+Shift+W", "Ctrl+Alt+Nope", ""] {
            assert!(validate_hotkey(bad).is_err(), "{bad} should be refused");
        }
        for ok in ["Ctrl+Shift+C", "Alt+Q", "Ctrl+Space", "Ctrl+Alt+W"] {
            assert!(validate_hotkey(ok).is_ok(), "{ok} should be allowed");
        }
    }
}
