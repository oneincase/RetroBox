//! Windows 与非 OHOS Linux 桌面端 `PlatformEnhancementHost` 实现：
//! - **Windows**：`EnumDisplaySettingsW(ENUM_CURRENT_SETTINGS)` 刷新率 + `GetSystemPowerStatus` 电源/省电模式；
//! - **Linux**：`/sys/class/drm/*/modes`（或 `RETROBOX_DISPLAY_HZ`）刷新率 + `/sys/class/power_supply` + `/sys/class/thermal/thermal_zone*/temp` 温控等级。

use super::caps::{
    PlatformLifecycleEvent, PowerMode, RefreshRange, TargetPlatform, ThermalLevel,
};
use super::traits::PlatformEnhancementHost;

#[derive(Debug, Default)]
pub struct DesktopEnhancementHost;

impl DesktopEnhancementHost {
    pub fn new() -> Self {
        Self
    }
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn parse_drm_mode_hz(modes_text: &str) -> Option<f32> {
    for line in modes_text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some((_, rhs)) = trimmed.split_once('@') {
            let digits: String = rhs
                .chars()
                .take_while(|c| c.is_ascii_digit() || *c == '.')
                .collect();
            if let Ok(hz) = digits.parse::<f32>() {
                if (24.0..=480.0).contains(&hz) {
                    return Some(hz);
                }
            }
        }
    }
    None
}

#[cfg(any(target_os = "linux", test))]
pub(crate) fn thermal_level_from_millicelsius(max_millic: i64) -> ThermalLevel {
    if max_millic >= 92_000 {
        ThermalLevel::Critical
    } else if max_millic >= 82_000 {
        ThermalLevel::Serious
    } else if max_millic >= 72_000 {
        ThermalLevel::Fair
    } else {
        ThermalLevel::Nominal
    }
}

#[cfg(any(target_os = "windows", test))]
pub(crate) fn power_mode_from_windows_status(
    ac_line_status: u8,
    system_status_flag: u8,
) -> PowerMode {
    if system_status_flag != 0 {
        PowerMode::LowPower
    } else if ac_line_status == 0 {
        PowerMode::BatteryBalanced
    } else {
        PowerMode::Plugged
    }
}

#[cfg(target_os = "windows")]
fn query_refresh_hz() -> f32 {
    use windows_sys::Win32::Graphics::Gdi::{
        EnumDisplaySettingsW, DEVMODEW, ENUM_CURRENT_SETTINGS,
    };
    let mut dm = DEVMODEW {
        dmSize: std::mem::size_of::<DEVMODEW>() as u16,
        ..Default::default()
    };
    let ok = unsafe { EnumDisplaySettingsW(std::ptr::null(), ENUM_CURRENT_SETTINGS, &mut dm) };
    if ok != 0 && (24..=480).contains(&dm.dmDisplayFrequency) {
        dm.dmDisplayFrequency as f32
    } else {
        60.0
    }
}

#[cfg(target_os = "windows")]
fn query_power_and_thermal() -> (PowerMode, ThermalLevel) {
    use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut st = SYSTEM_POWER_STATUS::default();
    if unsafe { GetSystemPowerStatus(&mut st) } == 0 {
        return (PowerMode::Plugged, ThermalLevel::Nominal);
    }
    let power = power_mode_from_windows_status(st.ACLineStatus, st.SystemStatusFlag);
    let thermal = if st.SystemStatusFlag != 0
        || (st.ACLineStatus == 0 && st.BatteryLifePercent <= 15 && st.BatteryLifePercent != 255)
    {
        ThermalLevel::Fair
    } else {
        ThermalLevel::Nominal
    };
    (power, thermal)
}

#[cfg(target_os = "linux")]
fn query_refresh_hz() -> f32 {
    if let Ok(raw) = std::env::var("RETROBOX_DISPLAY_HZ") {
        if let Ok(hz) = raw.trim().parse::<f32>() {
            if (24.0..=480.0).contains(&hz) {
                return hz;
            }
        }
    }
    let Ok(entries) = std::fs::read_dir("/sys/class/drm") else {
        return 60.0;
    };
    for entry in entries.flatten() {
        let modes = entry.path().join("modes");
        if let Ok(text) = std::fs::read_to_string(modes) {
            if let Some(hz) = parse_drm_mode_hz(&text) {
                return hz;
            }
        }
    }
    60.0
}

#[cfg(target_os = "linux")]
fn query_power_and_thermal() -> (PowerMode, ThermalLevel) {
    let mut max_millic = 0i64;
    if let Ok(entries) = std::fs::read_dir("/sys/class/thermal") {
        for entry in entries.flatten() {
            if !entry
                .file_name()
                .to_string_lossy()
                .starts_with("thermal_zone")
            {
                continue;
            }
            if let Ok(raw) = std::fs::read_to_string(entry.path().join("temp")) {
                if let Ok(v) = raw.trim().parse::<i64>() {
                    max_millic = max_millic.max(v);
                }
            }
        }
    }
    let thermal = thermal_level_from_millicelsius(max_millic);

    if let Ok(profile) = std::fs::read_to_string("/sys/firmware/acpi/platform_profile") {
        if profile.trim().eq_ignore_ascii_case("low-power") {
            return (PowerMode::LowPower, thermal);
        }
    }
    let mut saw_discharging = false;
    if let Ok(entries) = std::fs::read_dir("/sys/class/power_supply") {
        for entry in entries.flatten() {
            let dir = entry.path();
            if let Ok(online) = std::fs::read_to_string(dir.join("online")) {
                if online.trim() == "1" {
                    return (PowerMode::Plugged, thermal);
                }
            }
            if let Ok(status) = std::fs::read_to_string(dir.join("status")) {
                if status.trim().eq_ignore_ascii_case("Discharging") {
                    saw_discharging = true;
                }
            }
        }
    }
    let power = if saw_discharging {
        PowerMode::BatteryBalanced
    } else {
        PowerMode::Plugged
    };
    (power, thermal)
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn query_refresh_hz() -> f32 {
    60.0
}

#[cfg(not(any(target_os = "windows", target_os = "linux")))]
fn query_power_and_thermal() -> (PowerMode, ThermalLevel) {
    (PowerMode::Plugged, ThermalLevel::Nominal)
}

const HOST_PROBE_TTL: std::time::Duration = std::time::Duration::from_secs(2);

fn cached_ttl<T: Clone>(
    slot: &std::sync::OnceLock<std::sync::Mutex<(std::time::Instant, T)>>,
    mut refresh: impl FnMut() -> T,
) -> T {
    let mutex = match slot.get() {
        Some(m) => m,
        None => slot.get_or_init(|| std::sync::Mutex::new((std::time::Instant::now(), refresh()))),
    };
    let mut guard = mutex.lock().unwrap();
    if guard.0.elapsed() >= HOST_PROBE_TTL {
        *guard = (std::time::Instant::now(), refresh());
    }
    guard.1.clone()
}

fn cached_refresh_hz() -> f32 {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<(std::time::Instant, f32)>> =
        std::sync::OnceLock::new();
    cached_ttl(&CACHE, query_refresh_hz)
}

fn cached_power_and_thermal() -> (PowerMode, ThermalLevel) {
    static CACHE: std::sync::OnceLock<
        std::sync::Mutex<(std::time::Instant, (PowerMode, ThermalLevel))>,
    > = std::sync::OnceLock::new();
    cached_ttl(&CACHE, query_power_and_thermal)
}

impl PlatformEnhancementHost for DesktopEnhancementHost {
    fn platform(&self) -> TargetPlatform {
        TargetPlatform::current()
    }

    fn display_refresh_range(&self) -> RefreshRange {
        let hz = cached_refresh_hz();
        RefreshRange {
            min_hz: 24.0_f32.min(hz),
            max_hz: hz,
            preferred_hz: hz,
        }
    }

    fn set_preferred_frame_rate(&self, _range: RefreshRange) {}

    fn thermal_status(&self) -> ThermalLevel {
        cached_power_and_thermal().1
    }

    fn power_mode(&self) -> PowerMode {
        cached_power_and_thermal().0
    }

    fn drain_lifecycle_events(&self) -> Vec<PlatformLifecycleEvent> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_drm_modes_windows_power_and_linux_thermal_thresholds() {
        assert_eq!(parse_drm_mode_hz("1920x1080\n2560x1440@144\n"), Some(144.0));
        assert_eq!(parse_drm_mode_hz("1920x1080@59.94i\n"), Some(59.94));
        assert_eq!(parse_drm_mode_hz("no-rate-here"), None);

        assert_eq!(power_mode_from_windows_status(1, 0), PowerMode::Plugged);
        assert_eq!(
            power_mode_from_windows_status(0, 0),
            PowerMode::BatteryBalanced
        );
        assert_eq!(power_mode_from_windows_status(0, 1), PowerMode::LowPower);

        assert_eq!(thermal_level_from_millicelsius(58_000), ThermalLevel::Nominal);
        assert_eq!(thermal_level_from_millicelsius(75_000), ThermalLevel::Fair);
        assert_eq!(thermal_level_from_millicelsius(84_000), ThermalLevel::Serious);
        assert_eq!(thermal_level_from_millicelsius(95_000), ThermalLevel::Critical);
    }
}
