//! Hardware-agnostic telemetry: probes whatever Windows PC Sovereign runs on, so the AI and
//! the workload decks can adapt to it (a gaming rig, a home server, an editing workstation,
//! a thin laptop).
//!
//! - **GPUs** come from DXGI, which reports real dedicated VRAM (WMI's `AdapterRAM` is a
//!   32-bit field and tops out at 4 GB). Driver versions are matched in from WMI.
//! - **CPU, memory modules, machine and OS** come from WMI (`root\cimv2`).
//! - **Physical disks** (NVMe / SSD / HDD, bus, health) come from the Storage WMI namespace
//!   (`MSFT_PhysicalDisk`), and volumes are mapped to their disk through `MSFT_Partition`.
//! - **Volumes and live metrics** (CPU load, memory in use, free space) use plain Win32 calls;
//!   GPU load comes from the "GPU Engine" performance counters, the same source as Task Manager.
//!
//! Every section is probed on its own: a failure is recorded in `errors` and the rest of the
//! profile is still returned. Probing is read-only.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Serialize;
use tauri::State;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HardwareProfile {
    pub machine: MachineInfo,
    pub os: OsInfo,
    pub cpu: CpuInfo,
    pub gpus: Vec<GpuInfo>,
    pub memory: MemoryInfo,
    pub disks: Vec<DiskInfo>,
    pub volumes: Vec<VolumeInfo>,
    /// Sections that could not be probed, with the reason.
    pub errors: Vec<String>,
    pub probe_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineInfo {
    pub manufacturer: String,
    pub model: String,
    /// Laptop or tablet (`PCSystemType` mobile, or a battery is present).
    pub is_portable: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OsInfo {
    pub caption: String,
    pub version: String,
    pub build: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CpuInfo {
    pub name: String,
    /// "Intel", "AMD", "Qualcomm", or the raw manufacturer string.
    pub vendor: String,
    pub sockets: u32,
    pub cores: u32,
    pub threads: u32,
    pub max_clock_mhz: u32,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuInfo {
    pub name: String,
    /// "NVIDIA", "AMD", "Intel", "Qualcomm", "Microsoft" or "Other".
    pub vendor: String,
    pub vendor_id: u32,
    pub dedicated_vram_bytes: u64,
    pub shared_memory_bytes: u64,
    pub driver_version: Option<String>,
    /// `YYYY-MM-DD`.
    pub driver_date: Option<String>,
    /// Integrated GPUs have little or no dedicated VRAM.
    pub integrated: bool,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MemoryInfo {
    pub total_bytes: u64,
    pub modules: u32,
    pub speed_mhz: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskInfo {
    pub number: u32,
    pub model: String,
    /// "NVMe SSD", "SSD", "HDD", "SCM" or "Unknown".
    pub kind: String,
    /// "NVMe", "SATA", "USB", "SAS", "RAID", "Virtual", ...
    pub bus: String,
    pub size_bytes: u64,
    /// "Healthy", "Warning", "Unhealthy" or "Unknown".
    pub health: String,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumeInfo {
    /// `C:`
    pub letter: String,
    pub label: String,
    pub filesystem: String,
    pub total_bytes: u64,
    pub free_bytes: u64,
    pub removable: bool,
    pub disk_number: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LiveMetrics {
    pub cpu_percent: f32,
    /// Busiest GPU engine, as Task Manager shows it. None when the GPU counters are unavailable.
    pub gpu_percent: Option<f32>,
    pub memory_load_percent: u32,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
    pub volumes: Vec<VolumeInfo>,
}

/// The probed profile, cached for the session (hardware rarely changes while running).
#[derive(Default)]
pub struct HardwareState(Mutex<Option<HardwareProfile>>);

impl HardwareState {
    pub fn cached(&self) -> Option<HardwareProfile> {
        self.0.lock().ok().and_then(|g| g.clone())
    }

    fn store(&self, p: HardwareProfile) {
        if let Ok(mut g) = self.0.lock() {
            *g = Some(p);
        }
    }
}

#[tauri::command]
pub async fn get_hardware_profile(state: State<'_, HardwareState>, refresh: Option<bool>) -> Result<HardwareProfile, String> {
    if !refresh.unwrap_or(false)
        && let Some(p) = state.cached() {
            return Ok(p);
        }
    let profile = probe_async().await?;
    state.store(profile.clone());
    Ok(profile)
}

#[tauri::command]
pub async fn get_live_metrics() -> Result<LiveMetrics, String> {
    tokio::task::spawn_blocking(|| live_metrics(Duration::from_millis(300)))
        .await
        .map_err(|e| e.to_string())
}

/// Probes on a blocking thread (WMI and DXGI are synchronous COM calls).
pub async fn probe_async() -> Result<HardwareProfile, String> {
    tokio::task::spawn_blocking(probe).await.map_err(|e| e.to_string())
}

/// Warms the cache in the background at startup, so the first chat already knows the rig.
pub fn warm_cache(app: &tauri::AppHandle) {
    use tauri::Manager;
    let app = app.clone();
    tauri::async_runtime::spawn(async move {
        if let Ok(p) = probe_async().await {
            app.state::<HardwareState>().store(p);
        }
    });
}

pub fn probe() -> HardwareProfile {
    let started = Instant::now();
    let mut p = HardwareProfile::default();

    match wmi::WMIConnection::new() {
        Ok(con) => {
            let mut section = |name: &str, r: Result<(), String>| {
                if let Err(e) = r {
                    p.errors.push(format!("{name}: {e}"));
                }
            };
            let mut cpu = CpuInfo::default();
            section("CPU", probe_cpu(&con, &mut cpu));
            let mut machine = MachineInfo::default();
            let mut os = OsInfo::default();
            let mut memory = MemoryInfo::default();
            section("Machine", probe_machine(&con, &mut machine));
            section("OS", probe_os(&con, &mut os));
            section("Memory", probe_memory_modules(&con, &mut memory));
            let drivers = video_drivers(&con).unwrap_or_default();
            let controllers = controller_counts(&con).unwrap_or_default();
            p.cpu = cpu;
            p.machine = machine;
            p.os = os;
            p.memory = memory;
            match dxgi_gpus() {
                Ok(gpus) => {
                    let mut gpus = dedupe_gpus(gpus, &controllers);
                    for g in &mut gpus {
                        if let Some((ver, date)) = drivers.get(&g.name.to_ascii_lowercase()) {
                            g.driver_version = ver.clone();
                            g.driver_date = date.clone();
                        }
                    }
                    p.gpus = gpus;
                }
                Err(e) => {
                    p.errors.push(format!("GPU (DXGI): {e}"));
                    p.gpus = wmi_gpus_fallback(&con);
                }
            }
        }
        Err(e) => p.errors.push(format!("WMI: {e}")),
    }

    if let Some(status) = memory_status() {
        p.memory.total_bytes = status.ullTotalPhys;
    }

    let mut partitions = HashMap::new();
    match wmi::WMIConnection::with_namespace_path(r"ROOT\Microsoft\Windows\Storage") {
        Ok(storage) => {
            match physical_disks(&storage) {
                Ok(d) => p.disks = d,
                Err(e) => p.errors.push(format!("Disks: {e}")),
            }
            partitions = drive_letter_disks(&storage).unwrap_or_default();
        }
        Err(e) => p.errors.push(format!("Storage WMI: {e}")),
    }
    p.volumes = volumes(&partitions);
    p.probe_ms = started.elapsed().as_millis() as u64;
    p
}

// ---------------------------------------------------------------------------------------
// WMI sections
// ---------------------------------------------------------------------------------------

type Row = HashMap<String, wmi::Variant>;

fn query(con: &wmi::WMIConnection, wql: &str) -> Result<Vec<Row>, String> {
    con.raw_query::<Row>(wql).map_err(|e| e.to_string())
}

fn text(row: &Row, key: &str) -> String {
    match row.get(key) {
        Some(wmi::Variant::String(s)) => s.trim().to_string(),
        Some(v) => num_of(v).map(|n| n.to_string()).unwrap_or_default(),
        None => String::new(),
    }
}

fn num(row: &Row, key: &str) -> Option<u64> {
    row.get(key).and_then(num_of)
}

/// WMI returns 64-bit integers as strings; everything else as a numeric variant.
fn num_of(v: &wmi::Variant) -> Option<u64> {
    use wmi::Variant as V;
    match v {
        V::String(s) => s.trim().parse().ok(),
        V::UI1(n) => Some(*n as u64),
        V::UI2(n) => Some(*n as u64),
        V::UI4(n) => Some(*n as u64),
        V::UI8(n) => Some(*n),
        V::I1(n) => u64::try_from(*n).ok(),
        V::I2(n) => u64::try_from(*n).ok(),
        V::I4(n) => u64::try_from(*n).ok(),
        V::I8(n) => u64::try_from(*n).ok(),
        V::Bool(b) => Some(*b as u64),
        _ => None,
    }
}

fn probe_cpu(con: &wmi::WMIConnection, cpu: &mut CpuInfo) -> Result<(), String> {
    let rows = query(con, "SELECT Name, Manufacturer, NumberOfCores, NumberOfLogicalProcessors, MaxClockSpeed FROM Win32_Processor")?;
    let first = rows.first().ok_or("no processor reported")?;
    cpu.name = collapse_spaces(&text(first, "Name"));
    cpu.vendor = cpu_vendor(&text(first, "Manufacturer"), &cpu.name);
    cpu.sockets = rows.len() as u32;
    cpu.cores = rows.iter().filter_map(|r| num(r, "NumberOfCores")).sum::<u64>() as u32;
    cpu.threads = rows.iter().filter_map(|r| num(r, "NumberOfLogicalProcessors")).sum::<u64>() as u32;
    cpu.max_clock_mhz = num(first, "MaxClockSpeed").unwrap_or(0) as u32;
    if cpu.threads == 0 {
        cpu.threads = std::thread::available_parallelism().map(|n| n.get() as u32).unwrap_or(0);
    }
    Ok(())
}

fn probe_machine(con: &wmi::WMIConnection, m: &mut MachineInfo) -> Result<(), String> {
    let rows = query(con, "SELECT Manufacturer, Model, PCSystemType FROM Win32_ComputerSystem")?;
    if let Some(r) = rows.first() {
        m.manufacturer = text(r, "Manufacturer");
        m.model = text(r, "Model");
        // 2 = Mobile, 8 = Slate.
        m.is_portable = matches!(num(r, "PCSystemType"), Some(2) | Some(8));
    }
    if !m.is_portable {
        m.is_portable = query(con, "SELECT Name FROM Win32_Battery").map(|b| !b.is_empty()).unwrap_or(false);
    }
    Ok(())
}

fn probe_os(con: &wmi::WMIConnection, os: &mut OsInfo) -> Result<(), String> {
    let rows = query(con, "SELECT Caption, Version, BuildNumber FROM Win32_OperatingSystem")?;
    if let Some(r) = rows.first() {
        os.caption = text(r, "Caption");
        os.version = text(r, "Version");
        os.build = text(r, "BuildNumber");
    }
    Ok(())
}

fn probe_memory_modules(con: &wmi::WMIConnection, mem: &mut MemoryInfo) -> Result<(), String> {
    let rows = query(con, "SELECT Capacity, Speed, ConfiguredClockSpeed FROM Win32_PhysicalMemory")?;
    mem.modules = rows.len() as u32;
    mem.speed_mhz = rows
        .iter()
        .filter_map(|r| num(r, "ConfiguredClockSpeed").filter(|n| *n > 0).or_else(|| num(r, "Speed")))
        .max()
        .map(|n| n as u32);
    let sum: u64 = rows.iter().filter_map(|r| num(r, "Capacity")).sum();
    if sum > 0 {
        mem.total_bytes = sum;
    }
    Ok(())
}

/// Driver version and date per adapter name (lowercase).
/// Driver version and date, keyed by lowercase adapter name.
type DriverInfo = HashMap<String, (Option<String>, Option<String>)>;

fn video_drivers(con: &wmi::WMIConnection) -> Result<DriverInfo, String> {
    let rows = query(con, "SELECT Name, DriverVersion, DriverDate FROM Win32_VideoController")?;
    Ok(rows
        .iter()
        .map(|r| {
            let ver = Some(text(r, "DriverVersion")).filter(|v| !v.is_empty());
            let date = cim_date(&text(r, "DriverDate"));
            (text(r, "Name").to_ascii_lowercase(), (ver, date))
        })
        .collect())
}

/// How many physical controllers WMI reports per adapter name (lowercase).
fn controller_counts(con: &wmi::WMIConnection) -> Result<HashMap<String, usize>, String> {
    let mut counts = HashMap::new();
    for r in query(con, "SELECT Name FROM Win32_VideoController")? {
        *counts.entry(text(&r, "Name").to_ascii_lowercase()).or_insert(0) += 1;
    }
    Ok(counts)
}

/// DXGI can list one physical GPU more than once (for example when a virtual or indirect
/// display renders through it). Keep at most as many same-named adapters as WMI has
/// controllers with that name, so two identical cards still show as two.
fn dedupe_gpus(gpus: Vec<GpuInfo>, controllers: &HashMap<String, usize>) -> Vec<GpuInfo> {
    let mut seen: HashMap<String, usize> = HashMap::new();
    gpus.into_iter()
        .filter(|g| {
            let key = g.name.to_ascii_lowercase();
            let n = seen.entry(key.clone()).or_insert(0);
            *n += 1;
            *n <= controllers.get(&key).copied().unwrap_or(1).max(1)
        })
        .collect()
}

/// Used only if DXGI fails; VRAM above 4 GB is under-reported here.
fn wmi_gpus_fallback(con: &wmi::WMIConnection) -> Vec<GpuInfo> {
    query(con, "SELECT Name, AdapterRAM, DriverVersion, DriverDate, PNPDeviceID FROM Win32_VideoController")
        .unwrap_or_default()
        .iter()
        .map(|r| {
            let pnp = text(r, "PNPDeviceID").to_ascii_uppercase();
            let vendor_id = pnp
                .split("VEN_")
                .nth(1)
                .and_then(|s| u32::from_str_radix(s.get(..4)?, 16).ok())
                .unwrap_or(0);
            let vram = num(r, "AdapterRAM").unwrap_or(0);
            GpuInfo {
                name: text(r, "Name"),
                vendor: gpu_vendor(vendor_id).into(),
                vendor_id,
                dedicated_vram_bytes: vram,
                shared_memory_bytes: 0,
                driver_version: Some(text(r, "DriverVersion")).filter(|v| !v.is_empty()),
                driver_date: cim_date(&text(r, "DriverDate")),
                integrated: vram < 512 * MIB,
            }
        })
        .collect()
}

fn physical_disks(storage: &wmi::WMIConnection) -> Result<Vec<DiskInfo>, String> {
    let rows = query(storage, "SELECT DeviceId, FriendlyName, MediaType, BusType, Size, HealthStatus FROM MSFT_PhysicalDisk")?;
    let mut disks: Vec<DiskInfo> = rows
        .iter()
        .map(|r| {
            let bus = bus_type(num(r, "BusType").unwrap_or(0));
            DiskInfo {
                number: text(r, "DeviceId").parse().unwrap_or(u32::MAX),
                model: text(r, "FriendlyName"),
                kind: disk_kind(num(r, "MediaType").unwrap_or(0), bus).into(),
                bus: bus.into(),
                size_bytes: num(r, "Size").unwrap_or(0),
                health: match num(r, "HealthStatus") {
                    Some(0) => "Healthy",
                    Some(1) => "Warning",
                    Some(2) => "Unhealthy",
                    _ => "Unknown",
                }
                .into(),
            }
        })
        .collect();
    disks.sort_by_key(|d| d.number);
    Ok(disks)
}

/// Drive letter (`C`) → disk number.
fn drive_letter_disks(storage: &wmi::WMIConnection) -> Result<HashMap<char, u32>, String> {
    let rows = query(storage, "SELECT DiskNumber, DriveLetter FROM MSFT_Partition")?;
    Ok(rows
        .iter()
        .filter_map(|r| {
            let letter = num(r, "DriveLetter").and_then(|n| char::from_u32(n as u32)).filter(|c| c.is_ascii_alphabetic())?;
            Some((letter.to_ascii_uppercase(), num(r, "DiskNumber")? as u32))
        })
        .collect())
}

// ---------------------------------------------------------------------------------------
// DXGI
// ---------------------------------------------------------------------------------------

const MIB: u64 = 1024 * 1024;

#[cfg(windows)]
fn dxgi_gpus() -> Result<Vec<GpuInfo>, String> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_ERROR_NOT_FOUND, IDXGIFactory1,
    };

    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.map_err(|e| e.to_string())?;
    let mut gpus = Vec::new();
    let mut luids = Vec::new();
    for i in 0.. {
        let adapter = match unsafe { factory.EnumAdapters1(i) } {
            Ok(a) => a,
            Err(e) if e.code() == DXGI_ERROR_NOT_FOUND => break,
            Err(e) => return Err(e.to_string()),
        };
        let desc = unsafe { adapter.GetDesc1() }.map_err(|e| e.to_string())?;
        // Skip the Microsoft Basic Render Driver and other software adapters.
        if desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 || desc.VendorId == 0x1414 {
            continue;
        }
        let luid = (desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart);
        if luids.contains(&luid) {
            continue;
        }
        luids.push(luid);
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        let dedicated = desc.DedicatedVideoMemory as u64;
        gpus.push(GpuInfo {
            name: String::from_utf16_lossy(&desc.Description[..len]).trim().to_string(),
            vendor: gpu_vendor(desc.VendorId).into(),
            vendor_id: desc.VendorId,
            dedicated_vram_bytes: dedicated,
            shared_memory_bytes: desc.SharedSystemMemory as u64,
            driver_version: None,
            driver_date: None,
            integrated: dedicated < 512 * MIB,
        });
    }
    // Discrete GPUs first, largest VRAM first.
    gpus.sort_by_key(|g| std::cmp::Reverse(g.dedicated_vram_bytes));
    Ok(gpus)
}

#[cfg(not(windows))]
fn dxgi_gpus() -> Result<Vec<GpuInfo>, String> {
    Err("DXGI is Windows-only".into())
}

/// A GPU Windows would pick for a graphics preference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreferredAdapter {
    pub name: String,
    pub luid_high: i32,
    pub luid_low: u32,
}

/// The adapters Windows picks for "Power saving" and "High performance" (the same query
/// Settings › Display › Graphics uses). On a PC with one GPU they are the same adapter.
#[cfg(windows)]
pub fn preferred_adapters() -> Option<(PreferredAdapter, PreferredAdapter)> {
    use windows::Win32::Graphics::Dxgi::{
        CreateDXGIFactory1, DXGI_GPU_PREFERENCE, DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE,
        DXGI_GPU_PREFERENCE_MINIMUM_POWER, IDXGIAdapter1, IDXGIFactory6,
    };
    let factory: IDXGIFactory6 = unsafe { CreateDXGIFactory1() }.ok()?;
    let pick = |pref: DXGI_GPU_PREFERENCE| -> Option<PreferredAdapter> {
        let adapter: IDXGIAdapter1 = unsafe { factory.EnumAdapterByGpuPreference(0, pref) }.ok()?;
        let desc = unsafe { adapter.GetDesc1() }.ok()?;
        let len = desc.Description.iter().position(|&c| c == 0).unwrap_or(desc.Description.len());
        Some(PreferredAdapter {
            name: String::from_utf16_lossy(&desc.Description[..len]).trim().to_string(),
            luid_high: desc.AdapterLuid.HighPart,
            luid_low: desc.AdapterLuid.LowPart,
        })
    };
    Some((pick(DXGI_GPU_PREFERENCE_MINIMUM_POWER)?, pick(DXGI_GPU_PREFERENCE_HIGH_PERFORMANCE)?))
}

#[cfg(not(windows))]
pub fn preferred_adapters() -> Option<(PreferredAdapter, PreferredAdapter)> {
    None
}

// ---------------------------------------------------------------------------------------
// Win32: memory, CPU load, volumes
// ---------------------------------------------------------------------------------------

#[cfg(windows)]
fn memory_status() -> Option<windows_sys::Win32::System::SystemInformation::MEMORYSTATUSEX> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = std::mem::size_of::<MEMORYSTATUSEX>() as u32;
    (unsafe { GlobalMemoryStatusEx(&mut m) } != 0).then_some(m)
}

#[cfg(windows)]
fn cpu_times() -> Option<(u64, u64)> {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::GetSystemTimes;
    let mut idle: FILETIME = unsafe { std::mem::zeroed() };
    let mut kernel = idle;
    let mut user = idle;
    if unsafe { GetSystemTimes(&mut idle, &mut kernel, &mut user) } == 0 {
        return None;
    }
    let t = |f: FILETIME| ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64;
    // Kernel time includes idle time.
    Some((t(idle), t(kernel) + t(user)))
}

/// Overall GPU load measured the way Task Manager does it: for each engine of each adapter
/// (3D, copy, video encode/decode, compute…) add up every process's share over the sample
/// window, then report the busiest engine. Read-only; nothing is installed or changed.
#[cfg(windows)]
struct GpuSampler {
    query: windows_sys::Win32::System::Performance::PDH_HQUERY,
    counter: windows_sys::Win32::System::Performance::PDH_HCOUNTER,
}

#[cfg(windows)]
impl GpuSampler {
    /// Opens the counters and takes the first sample (rates need two).
    fn start() -> Option<Self> {
        use windows_sys::Win32::System::Performance::{PdhAddEnglishCounterW, PdhCollectQueryData, PdhOpenQueryW};
        let mut query = std::ptr::null_mut();
        if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
            return None;
        }
        let mut s = Self { query, counter: std::ptr::null_mut() };
        let path: Vec<u16> = "\\GPU Engine(*)\\Utilization Percentage\0".encode_utf16().collect();
        if unsafe { PdhAddEnglishCounterW(s.query, path.as_ptr(), 0, &mut s.counter) } != 0 {
            return None;
        }
        (unsafe { PdhCollectQueryData(s.query) } == 0).then_some(s)
    }

    /// Takes the second sample and returns the busiest engine's load, 0–100.
    fn finish(self) -> Option<f32> {
        use windows_sys::Win32::System::Performance::{
            PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_MORE_DATA,
            PdhCollectQueryData, PdhGetFormattedCounterArrayW,
        };
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        let (mut size, mut count) = (0u32, 0u32);
        let r = unsafe { PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, std::ptr::null_mut()) };
        if r != PDH_MORE_DATA {
            return None;
        }
        // `size` is in bytes and also covers the instance-name strings stored after the items.
        let slots = (size as usize).div_ceil(std::mem::size_of::<PDH_FMT_COUNTERVALUE_ITEM_W>());
        let mut items: Vec<PDH_FMT_COUNTERVALUE_ITEM_W> = (0..slots).map(|_| Default::default()).collect();
        let r = unsafe { PdhGetFormattedCounterArrayW(self.counter, PDH_FMT_DOUBLE, &mut size, &mut count, items.as_mut_ptr()) };
        if r != 0 {
            return None;
        }
        let mut engines: HashMap<String, f64> = HashMap::new();
        for item in items.iter().take(count as usize) {
            let status = item.FmtValue.CStatus;
            if status != PDH_CSTATUS_VALID_DATA && status != PDH_CSTATUS_NEW_DATA {
                continue;
            }
            // "pid_1234_luid_0x…_0x…_phys_0_eng_3_engtype_3D": group by adapter + engine.
            let name = unsafe { wide_str(item.szName) };
            let engine = name.find("luid_").map_or(name.as_str(), |i| &name[i..]).to_string();
            *engines.entry(engine).or_default() += unsafe { item.FmtValue.Anonymous.doubleValue };
        }
        engines.values().copied().reduce(f64::max).map(|v| v.clamp(0.0, 100.0) as f32)
    }
}

#[cfg(windows)]
impl Drop for GpuSampler {
    fn drop(&mut self) {
        unsafe { windows_sys::Win32::System::Performance::PdhCloseQuery(self.query) };
    }
}

/// Reads a NUL-terminated UTF-16 string.
#[cfg(windows)]
unsafe fn wide_str(p: *const u16) -> String {
    if p.is_null() {
        return String::new();
    }
    let mut len = 0;
    while unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

#[cfg(not(windows))]
struct GpuSampler;

#[cfg(not(windows))]
impl GpuSampler {
    fn start() -> Option<Self> {
        None
    }
    fn finish(self) -> Option<f32> {
        None
    }
}

/// Samples CPU and GPU load over `window`, plus memory and volume usage.
pub fn live_metrics(window: Duration) -> LiveMetrics {
    let gpu = GpuSampler::start();
    let before = cpu_times();
    std::thread::sleep(window);
    let after = cpu_times();
    let gpu_percent = gpu.and_then(GpuSampler::finish);
    let cpu_percent = match (before, after) {
        (Some((i0, t0)), Some((i1, t1))) if t1 > t0 => {
            let busy = (t1 - t0).saturating_sub(i1 - i0);
            (busy as f64 * 100.0 / (t1 - t0) as f64).clamp(0.0, 100.0) as f32
        }
        _ => 0.0,
    };
    let mut m = LiveMetrics { cpu_percent, gpu_percent, volumes: volumes(&HashMap::new()), ..Default::default() };
    if let Some(s) = memory_status() {
        m.memory_load_percent = s.dwMemoryLoad;
        m.memory_total_bytes = s.ullTotalPhys;
        m.memory_used_bytes = s.ullTotalPhys.saturating_sub(s.ullAvailPhys);
    }
    m
}

#[cfg(windows)]
fn volumes(disk_of: &HashMap<char, u32>) -> Vec<VolumeInfo> {
    use windows_sys::Win32::Storage::FileSystem::{
        GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
    };
    const DRIVE_REMOVABLE: u32 = 2;
    const DRIVE_FIXED: u32 = 3;

    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i as u8) as char;
        let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain([0]).collect();
        let kind = unsafe { GetDriveTypeW(root.as_ptr()) };
        if kind != DRIVE_FIXED && kind != DRIVE_REMOVABLE {
            continue;
        }
        let (mut free, mut total) = (0u64, 0u64);
        // Fails for empty card readers and locked BitLocker volumes; skip those.
        if unsafe { GetDiskFreeSpaceExW(root.as_ptr(), &mut free, &mut total, std::ptr::null_mut()) } == 0 {
            continue;
        }
        let mut label = [0u16; 261];
        let mut fs = [0u16; 261];
        let ok = unsafe {
            GetVolumeInformationW(
                root.as_ptr(),
                label.as_mut_ptr(),
                label.len() as u32,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                fs.as_mut_ptr(),
                fs.len() as u32,
            )
        } != 0;
        let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        out.push(VolumeInfo {
            letter: format!("{letter}:"),
            label: if ok { s(&label) } else { String::new() },
            filesystem: if ok { s(&fs) } else { String::new() },
            total_bytes: total,
            free_bytes: free,
            removable: kind == DRIVE_REMOVABLE,
            disk_number: disk_of.get(&letter).copied(),
        });
    }
    out
}

#[cfg(not(windows))]
fn memory_status() -> Option<()> {
    None
}
#[cfg(not(windows))]
fn cpu_times() -> Option<(u64, u64)> {
    None
}
#[cfg(not(windows))]
fn volumes(_: &HashMap<char, u32>) -> Vec<VolumeInfo> {
    Vec::new()
}

// ---------------------------------------------------------------------------------------
// Classification helpers
// ---------------------------------------------------------------------------------------

pub fn gpu_vendor(vendor_id: u32) -> &'static str {
    match vendor_id {
        0x10DE => "NVIDIA",
        0x1002 | 0x1022 => "AMD",
        0x8086 => "Intel",
        0x5143 | 0x4D4F4351 => "Qualcomm",
        0x1414 => "Microsoft",
        _ => "Other",
    }
}

fn cpu_vendor(manufacturer: &str, name: &str) -> String {
    let both = format!("{manufacturer} {name}").to_ascii_lowercase();
    if both.contains("intel") {
        "Intel".into()
    } else if both.contains("amd") {
        "AMD".into()
    } else if both.contains("qualcomm") || both.contains("snapdragon") {
        "Qualcomm".into()
    } else {
        manufacturer.to_string()
    }
}

/// `MSFT_PhysicalDisk.BusType`.
fn bus_type(n: u64) -> &'static str {
    match n {
        1 => "SCSI",
        3 => "ATA",
        6 => "Fibre Channel",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        14 | 15 => "Virtual",
        16 => "Storage Spaces",
        17 => "NVMe",
        _ => "Unknown",
    }
}

/// `MSFT_PhysicalDisk.MediaType` (3 HDD, 4 SSD, 5 SCM), refined by bus.
fn disk_kind(media: u64, bus: &str) -> &'static str {
    match (media, bus) {
        (_, "NVMe") => "NVMe SSD",
        (4, _) => "SSD",
        (3, _) => "HDD",
        (5, _) => "SCM",
        _ => "Unknown",
    }
}

/// CIM datetime `20240115000000.000000-000` → `2024-01-15`.
fn cim_date(s: &str) -> Option<String> {
    let d = s.get(..8)?;
    d.chars().all(|c| c.is_ascii_digit()).then(|| format!("{}-{}-{}", &d[..4], &d[4..6], &d[6..8]))
}

fn collapse_spaces(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn gib(bytes: u64) -> String {
    let g = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if g >= 10.0 { format!("{g:.0} GB") } else { format!("{g:.1} GB") }
}

/// A compact description of the PC for the AI's system prompt.
pub fn summary_for_ai(p: &HardwareProfile) -> String {
    let mut lines = Vec::new();
    if !p.os.caption.is_empty() {
        lines.push(format!("OS: {} (build {})", p.os.caption, p.os.build));
    }
    if !p.machine.model.is_empty() {
        let kind = if p.machine.is_portable { "laptop/portable" } else { "desktop" };
        lines.push(format!("Machine: {} {} ({kind})", p.machine.manufacturer, p.machine.model));
    }
    if !p.cpu.name.is_empty() {
        lines.push(format!("CPU: {} · {} cores / {} threads", p.cpu.name, p.cpu.cores, p.cpu.threads));
    }
    for g in &p.gpus {
        let vram = if g.integrated { "integrated".to_string() } else { format!("{} VRAM", gib(g.dedicated_vram_bytes)) };
        let driver = g.driver_version.as_deref().map(|v| format!(", driver {v}")).unwrap_or_default();
        lines.push(format!("GPU: {} ({}, {vram}{driver})", g.name, g.vendor));
    }
    if p.memory.total_bytes > 0 {
        let speed = p.memory.speed_mhz.map(|s| format!(" @ {s} MT/s")).unwrap_or_default();
        lines.push(format!("RAM: {}{speed}", gib(p.memory.total_bytes)));
    }
    for d in &p.disks {
        lines.push(format!("Disk {}: {} · {} · {} · {}", d.number, d.model, d.kind, gib(d.size_bytes), d.health));
    }
    for v in &p.volumes {
        lines.push(format!(
            "Volume {} {}: {} free of {}{}",
            v.letter,
            v.filesystem,
            gib(v.free_bytes),
            gib(v.total_bytes),
            if v.removable { " (removable)" } else { "" }
        ));
    }
    lines.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn duplicate_dxgi_adapters_collapse_to_the_physical_count() {
        let gpu = |name: &str| GpuInfo { name: name.into(), ..Default::default() };
        let one = HashMap::from([("nvidia geforce rtx 5070".to_string(), 1)]);
        let got = dedupe_gpus(vec![gpu("NVIDIA GeForce RTX 5070"), gpu("NVIDIA GeForce RTX 5070")], &one);
        assert_eq!(got.len(), 1);
        let two = HashMap::from([("nvidia rtx a4000".to_string(), 2)]);
        assert_eq!(dedupe_gpus(vec![gpu("NVIDIA RTX A4000"), gpu("NVIDIA RTX A4000")], &two).len(), 2);
    }

    #[test]
    fn classifies_vendors_buses_and_media() {
        assert_eq!(gpu_vendor(0x10DE), "NVIDIA");
        assert_eq!(gpu_vendor(0x1002), "AMD");
        assert_eq!(gpu_vendor(0x8086), "Intel");
        assert_eq!(disk_kind(4, bus_type(17)), "NVMe SSD");
        assert_eq!(disk_kind(4, bus_type(11)), "SSD");
        assert_eq!(disk_kind(3, bus_type(11)), "HDD");
        assert_eq!(cim_date("20240115000000.000000-000").as_deref(), Some("2024-01-15"));
        assert_eq!(cim_date(""), None);
    }

    /// Probes this machine for real: every Windows PC has a CPU, memory and a system volume.
    #[cfg(windows)]
    #[test]
    fn probes_this_pc() {
        let p = probe();
        assert!(p.cpu.threads > 0, "{:?}", p.errors);
        assert!(!p.cpu.name.is_empty(), "{:?}", p.errors);
        assert!(p.memory.total_bytes > 512 * MIB);
        assert!(p.volumes.iter().any(|v| v.letter == "C:" && v.total_bytes > 0));
        let summary = summary_for_ai(&p);
        assert!(summary.contains("CPU:") && summary.contains("RAM:"), "{summary}");
        println!("{summary}\nerrors: {:?}\nprobe: {} ms", p.errors, p.probe_ms);
    }

    #[cfg(windows)]
    #[test]
    fn live_metrics_are_sane() {
        let started = Instant::now();
        let m = live_metrics(Duration::from_millis(100));
        assert!((0.0..=100.0).contains(&m.cpu_percent));
        if let Some(g) = m.gpu_percent {
            assert!((0.0..=100.0).contains(&g), "gpu {g}");
        }
        println!("cpu {:.1}% gpu {:?} in {:?}", m.cpu_percent, m.gpu_percent, started.elapsed());
        assert!(m.memory_used_bytes > 0 && m.memory_used_bytes <= m.memory_total_bytes);
    }
}
