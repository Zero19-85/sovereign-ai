//! Keeping Sovereign off the gaming GPU.
//!
//! Sovereign's UI is WebView2. Its pixels are drawn by a WebView2 **GPU process**
//! (`msedgewebview2.exe --type=gpu-process`), not by `sovereign-ai.exe`, so this module
//! works at both levels:
//!
//! - **Power-saving GPU** (`graphics.mode = power_saving`):
//!   - writes `HKCU\SOFTWARE\Microsoft\DirectX\UserGpuPreferences` for `sovereign-ai.exe`
//!     (`GpuPreference=1;`, the same value Settings › Display › Graphics writes), and
//!   - when Windows reports a power-saving adapter that differs from the high-performance
//!     one (an iGPU), starts WebView2 with `--use-adapter-luid=<high>,<low>` so its GPU
//!     process renders there too. Changing `msedgewebview2.exe`'s own preference would
//!     affect every WebView2 app on the PC, so Sovereign never does.
//! - **Software rendering** (`graphics.mode = software`): `--disable-gpu
//!   --disable-gpu-compositing`. The UI draws on the CPU and uses no dedicated VRAM, on any
//!   PC (measured: 0 MB, against about 150 MB for the WebView2 GPU process by default).
//! - **Default**: removes Sovereign's `UserGpuPreferences` value; Windows decides.
//!
//! WebView2 reads browser arguments once per process, so a mode change applies after a
//! restart. Both windows are created here (they are `create: false` in tauri.conf.json)
//! with the same arguments, which WebView2 requires of webviews that share a profile.
//!
//! **Tray parking**: when a window is hidden (closed to the tray, or the Quick Box
//! dismissed), [`park`] hides its WebView2 controller, asks WebView2 to suspend it and
//! sets its memory target to low, so hidden windows do no rendering work and their
//! renderers release memory. [`unpark`] reverses that before the window is shown again.
//! The WebView2 GPU process itself keeps its device allocations while hidden (about
//! 150 MB measured on an RTX 5070); Software rendering is the zero-VRAM option.

use std::path::{Path, PathBuf};

use serde::Serialize;
use tauri::{AppHandle, Manager, WebviewWindow, WebviewWindowBuilder};

use crate::db::Db;
use crate::hardware::{PreferredAdapter, preferred_adapters};

pub const PREF_MODE: &str = "graphics.mode";
pub const PREF_CLOSE_TO_TRAY: &str = "window.closeToTray";
/// Tauri's own defaults, which must be kept whenever arguments are set.
const DEFAULT_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection";
const GPU_PREFS_KEY: &str = r"SOFTWARE\Microsoft\DirectX\UserGpuPreferences";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GpuMode {
    Default,
    PowerSaving,
    Software,
}

impl GpuMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "default" => Some(Self::Default),
            "power_saving" => Some(Self::PowerSaving),
            "software" => Some(Self::Software),
            _ => None,
        }
    }
    fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::PowerSaving => "power_saving",
            Self::Software => "software",
        }
    }
}

/// What the windows were started with (fixed for this process).
pub struct GraphicsState {
    pub started_mode: GpuMode,
    pub started_adapter: Option<String>,
}

fn saved_mode(db: &Db) -> GpuMode {
    db.get_pref(PREF_MODE).and_then(|m| GpuMode::parse(&m)).unwrap_or(GpuMode::Default)
}

pub fn close_to_tray(app: &AppHandle) -> bool {
    app.try_state::<Db>().and_then(|db| db.get_pref(PREF_CLOSE_TO_TRAY)).is_none_or(|v| v != "false")
}

/// The power-saving adapter, only when it is a different GPU from the high-performance one.
fn power_saving_adapter() -> Option<PreferredAdapter> {
    let (low, high) = preferred_adapters()?;
    let distinct = (low.luid_high, low.luid_low) != (high.luid_high, high.luid_low) && low.name != high.name;
    distinct.then_some(low)
}

/// WebView2 browser arguments for a mode.
pub fn browser_args(mode: GpuMode, adapter: Option<&PreferredAdapter>) -> String {
    match (mode, adapter) {
        (GpuMode::Software, _) => format!("{DEFAULT_ARGS} --disable-gpu --disable-gpu-compositing"),
        // ANGLE reads the LUID as two decimal integers: <signed high>,<unsigned low>.
        (GpuMode::PowerSaving, Some(a)) => format!("{DEFAULT_ARGS} --use-adapter-luid={},{}", a.luid_high, a.luid_low),
        _ => DEFAULT_ARGS.to_string(),
    }
}

/// Creates the windows declared in tauri.conf.json with the saved graphics mode.
/// With `main_hidden` (sign-in start) the main window is created hidden and parked.
pub fn create_windows(app: &AppHandle, main_hidden: bool) -> tauri::Result<()> {
    let mode = app.try_state::<Db>().map(|db| saved_mode(&db)).unwrap_or(GpuMode::Default);
    let adapter = (mode == GpuMode::PowerSaving).then(power_saving_adapter).flatten();
    let args = browser_args(mode, adapter.as_ref());
    app.manage(GraphicsState { started_mode: mode, started_adapter: adapter.map(|a| a.name) });

    for mut config in app.config().app.windows.clone() {
        let hide = main_hidden && config.label == crate::quickbox::MAIN;
        if hide {
            config.visible = false;
            config.focus = false;
        }
        let win = WebviewWindowBuilder::from_config(app, &config)?.additional_browser_args(&args).build()?;
        if hide {
            park(&win);
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// UserGpuPreferences
// ---------------------------------------------------------------------------------------

fn exe_path() -> Option<PathBuf> {
    std::env::current_exe().ok()
}

#[cfg(windows)]
fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

/// Reads `UserGpuPreferences\<exe>`, e.g. `GpuPreference=1;`.
#[cfg(windows)]
pub fn read_gpu_preference(exe: &Path) -> Option<String> {
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_SZ, RegGetValueW};
    let (key, name) = (wide(GPU_PREFS_KEY), wide(&exe.to_string_lossy()));
    let mut buf = [0u16; 256];
    let mut size = std::mem::size_of_val(&buf) as u32;
    let rc = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            key.as_ptr(),
            name.as_ptr(),
            RRF_RT_REG_SZ,
            std::ptr::null_mut(),
            buf.as_mut_ptr().cast(),
            &mut size,
        )
    };
    (rc == 0).then(|| String::from_utf16_lossy(&buf[..(size as usize / 2).saturating_sub(1)]))
}

/// Sets (`Some`) or removes (`None`) `UserGpuPreferences\<exe>`. HKCU only: no other user
/// or app is affected.
#[cfg(windows)]
pub fn write_gpu_preference(exe: &Path, value: Option<&str>) -> Result<(), String> {
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, REG_SZ, RegDeleteKeyValueW, RegSetKeyValueW};
    let (key, name) = (wide(GPU_PREFS_KEY), wide(&exe.to_string_lossy()));
    let rc = match value {
        Some(v) => {
            let data = wide(v);
            unsafe {
                RegSetKeyValueW(
                    HKEY_CURRENT_USER,
                    key.as_ptr(),
                    name.as_ptr(),
                    REG_SZ,
                    data.as_ptr().cast(),
                    (data.len() * 2) as u32,
                )
            }
        }
        None => match unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, key.as_ptr(), name.as_ptr()) } {
            ERROR_FILE_NOT_FOUND => 0,
            rc => rc,
        },
    };
    if rc == 0 { Ok(()) } else { Err(format!("Couldn't update the Windows graphics preference (error {rc}).")) }
}

#[cfg(not(windows))]
pub fn read_gpu_preference(_: &Path) -> Option<String> {
    None
}

#[cfg(not(windows))]
pub fn write_gpu_preference(_: &Path, _: Option<&str>) -> Result<(), String> {
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Parking hidden webviews
// ---------------------------------------------------------------------------------------

/// Hides a window's webview from the compositor, suspends it and lowers its memory target.
pub fn park(win: &WebviewWindow) {
    set_parked(win, true);
}

/// Undoes [`park`]; call before showing the window.
pub fn unpark(win: &WebviewWindow) {
    set_parked(win, false);
}

#[cfg(windows)]
fn set_parked(win: &WebviewWindow, parked: bool) {
    use webview2_com::Microsoft::Web::WebView2::Win32::{
        COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW, COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL, ICoreWebView2_3,
        ICoreWebView2_19,
    };
    use webview2_com::TrySuspendCompletedHandler;
    use windows::core::Interface;

    let _ = win.with_webview(move |webview| unsafe {
        let controller = webview.controller();
        let Ok(core) = controller.CoreWebView2() else { return };
        if parked {
            let _ = controller.SetIsVisible(false);
            if let Ok(v19) = core.cast::<ICoreWebView2_19>() {
                let _ = v19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_LOW);
            }
            if let Ok(v3) = core.cast::<ICoreWebView2_3>() {
                let _ = v3.TrySuspend(&TrySuspendCompletedHandler::create(Box::new(|_, _| Ok(()))));
            }
        } else {
            if let Ok(v3) = core.cast::<ICoreWebView2_3>() {
                let _ = v3.Resume();
            }
            if let Ok(v19) = core.cast::<ICoreWebView2_19>() {
                let _ = v19.SetMemoryUsageTargetLevel(COREWEBVIEW2_MEMORY_USAGE_TARGET_LEVEL_NORMAL);
            }
            let _ = controller.SetIsVisible(true);
        }
    });
}

#[cfg(not(windows))]
fn set_parked(_: &WebviewWindow, _: bool) {}

// ---------------------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphicsStatus {
    /// The saved mode (applies at next start).
    pub mode: GpuMode,
    /// The mode this session's windows were started with.
    pub active_mode: GpuMode,
    pub restart_required: bool,
    /// An integrated / power-saving GPU distinct from the high-performance one, if any.
    pub power_saving_gpu: Option<String>,
    pub high_performance_gpu: Option<String>,
    /// The GPU WebView2 was pointed at this session (power-saving mode only).
    pub active_adapter: Option<String>,
    /// Sovereign's current `UserGpuPreferences` value, e.g. `GpuPreference=1;`.
    pub user_gpu_preference: Option<String>,
    pub close_to_tray: bool,
    /// The sign-in task ([`crate::autostart`]).
    pub autostart: crate::autostart::AutostartStatus,
}

fn status(app: &AppHandle) -> GraphicsStatus {
    let mode = app.try_state::<Db>().map(|db| saved_mode(&db)).unwrap_or(GpuMode::Default);
    let (active_mode, active_adapter) = app
        .try_state::<GraphicsState>()
        .map(|s| (s.started_mode, s.started_adapter.clone()))
        .unwrap_or((GpuMode::Default, None));
    let adapters = preferred_adapters();
    GraphicsStatus {
        mode,
        active_mode,
        restart_required: mode != active_mode,
        power_saving_gpu: power_saving_adapter().map(|a| a.name),
        high_performance_gpu: adapters.map(|(_, high)| high.name),
        active_adapter,
        user_gpu_preference: exe_path().and_then(|p| read_gpu_preference(&p)),
        close_to_tray: close_to_tray(app),
        autostart: crate::autostart::status(),
    }
}

#[tauri::command]
pub fn graphics_status(app: AppHandle) -> GraphicsStatus {
    status(&app)
}

#[tauri::command]
pub fn set_graphics_mode(app: AppHandle, mode: String) -> Result<GraphicsStatus, String> {
    let mode = GpuMode::parse(&mode).ok_or_else(|| format!("Unknown graphics mode \"{mode}\"."))?;
    let exe = exe_path().ok_or("Couldn't find Sovereign's own path.")?;
    write_gpu_preference(&exe, (mode == GpuMode::PowerSaving).then_some("GpuPreference=1;"))?;
    app.state::<Db>().set_pref(PREF_MODE, mode.as_str())?;
    Ok(status(&app))
}

#[tauri::command]
pub fn set_close_to_tray(app: AppHandle, enabled: bool) -> Result<GraphicsStatus, String> {
    app.state::<Db>().set_pref(PREF_CLOSE_TO_TRAY, if enabled { "true" } else { "false" })?;
    Ok(status(&app))
}

#[tauri::command]
pub fn set_autostart(app: AppHandle, enabled: bool) -> Result<GraphicsStatus, String> {
    crate::autostart::set_enabled(enabled)?;
    Ok(status(&app))
}

#[tauri::command]
pub fn restart_app(app: AppHandle) {
    app.restart();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_args_keep_tauri_defaults() {
        let igpu = PreferredAdapter { name: "Intel(R) UHD Graphics".into(), luid_high: 0, luid_low: 74565 };
        assert_eq!(browser_args(GpuMode::Default, None), DEFAULT_ARGS);
        assert_eq!(
            browser_args(GpuMode::PowerSaving, Some(&igpu)),
            format!("{DEFAULT_ARGS} --use-adapter-luid=0,74565")
        );
        // No iGPU: power-saving only sets the Windows preference.
        assert_eq!(browser_args(GpuMode::PowerSaving, None), DEFAULT_ARGS);
        let sw = browser_args(GpuMode::Software, Some(&igpu));
        assert!(sw.starts_with(DEFAULT_ARGS) && sw.contains("--disable-gpu ") && !sw.contains("luid"));
        assert_eq!(GpuMode::parse("power_saving"), Some(GpuMode::PowerSaving));
        assert_eq!(GpuMode::parse("turbo"), None);
    }

    /// Writes, reads back and removes a UserGpuPreferences value for a made-up exe path,
    /// so the real entry for Sovereign is never touched.
    #[cfg(windows)]
    #[test]
    fn gpu_preference_round_trip() {
        let exe = std::env::temp_dir().join(format!("sovereign-gpu-pref-test-{}.exe", std::process::id()));
        write_gpu_preference(&exe, Some("GpuPreference=1;")).unwrap();
        assert_eq!(read_gpu_preference(&exe).as_deref(), Some("GpuPreference=1;"));
        write_gpu_preference(&exe, None).unwrap();
        assert_eq!(read_gpu_preference(&exe), None);
        write_gpu_preference(&exe, None).unwrap(); // removing twice is fine
    }

    #[cfg(windows)]
    #[test]
    fn finds_preferred_adapters() {
        let (low, high) = preferred_adapters().expect("DXGI adapters");
        println!("power saving: {low:?}\nhigh performance: {high:?}\ndistinct iGPU: {:?}", power_saving_adapter());
        assert!(!high.name.is_empty());
    }
}
