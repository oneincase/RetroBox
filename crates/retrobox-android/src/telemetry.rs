//! Android 端性能监控采样（CPU、GPU、功耗、热状态），运行于后台线程。
use std::{
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct RawAndroidPerf {
    pub cpu_headroom_busy_pct: Option<f64>,
    pub gpu_headroom_busy_pct: Option<f64>,
    pub power_mw: Option<u64>,
    pub power_net_charging: bool,
    pub thermal_status: i32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PerfTelemetryText {
    pub cpu: String,
    pub gpu: String,
    pub power: String,
    pub thermal_warn: bool,
    pub power_charging: bool,
}

pub fn process_cpu_seconds() -> f64 {
    #[cfg(unix)]
    unsafe {
        let mut usage: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut usage) == 0 {
            usage.ru_utime.tv_sec as f64
                + usage.ru_utime.tv_usec as f64 / 1e6
                + usage.ru_stime.tv_sec as f64
                + usage.ru_stime.tv_usec as f64 / 1e6
        } else {
            0.0
        }
    }
    #[cfg(not(unix))]
    {
        0.0
    }
}

pub fn parse_jni_perf_array(raw: &[i64; 6]) -> RawAndroidPerf {
    let cpu_headroom_busy_pct = (raw[0] >= 0).then(|| (raw[0] as f64 / 1000.0).clamp(0.0, 100.0));
    let gpu_headroom_busy_pct = (raw[1] >= 0).then(|| (raw[1] as f64 / 1000.0).clamp(0.0, 100.0));
    let power_valid = (raw[3] & 1) != 0 && raw[2] >= 0;
    let power_mw = power_valid.then_some(raw[2] as u64);
    let power_net_charging = power_valid && (raw[3] & 4) != 0;
    let thermal_status = i32::try_from(raw[4]).unwrap_or(-1);
    RawAndroidPerf {
        cpu_headroom_busy_pct,
        gpu_headroom_busy_pct,
        power_mw,
        power_net_charging,
        thermal_status,
    }
}

#[cfg(target_os = "android")]
pub fn poll_jni_perf(vm: &jni::JavaVM, activity: &jni::objects::GlobalRef) -> RawAndroidPerf {
    let Ok(mut env) = vm.attach_current_thread() else {
        return RawAndroidPerf::default();
    };
    let res = env.call_method(activity, "samplePerfMetrics", "()[J", &[]);
    let out = match res {
        Ok(val) => match val.l() {
            Ok(obj) if !obj.is_null() => {
                let mut buf = [-1i64; 6];
                let arr = jni::objects::JLongArray::from(obj);
                if env.get_long_array_region(&arr, 0, &mut buf).is_ok() {
                    parse_jni_perf_array(&buf)
                } else {
                    RawAndroidPerf::default()
                }
            }
            _ => RawAndroidPerf::default(),
        },
        Err(_) => RawAndroidPerf::default(),
    };
    let _ = env.exception_clear();
    out
}

/// 低开销热状态单整数轮询：当性能面板关闭时供后台 `ThermalGovernor` 低频读取。
#[cfg(target_os = "android")]
pub fn poll_jni_thermal_status(vm: &jni::JavaVM, activity: &jni::objects::GlobalRef) -> i32 {
    let Ok(mut env) = vm.attach_current_thread() else {
        return -1;
    };
    let status = env
        .call_method(activity, "currentThermalStatus", "()I", &[])
        .and_then(|v| v.i())
        .unwrap_or(-1);
    let _ = env.exception_clear();
    status
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn map_android_thermal_level(status: i32) -> retrobox_video::enhance::ThermalLevel {
    use retrobox_video::enhance::ThermalLevel;
    match status {
        2 => ThermalLevel::Fair,
        3 => ThermalLevel::Serious,
        s if s >= 4 => ThermalLevel::Critical,
        _ => ThermalLevel::Nominal,
    }
}

pub(crate) fn parse_gpu_busy_str(raw: &str) -> Option<f64> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let head = trimmed.split(['%', '@', ' ', '\t', '\n']).next()?.trim();
    let val = head.parse::<f64>().ok()?;
    val.is_finite().then(|| val.clamp(0.0, 100.0))
}

pub(crate) fn parse_thermal_celsius(raw: &str) -> Option<f64> {
    let val = raw.trim().parse::<f64>().ok()?;
    if !val.is_finite() {
        return None;
    }
    let c = if val.abs() >= 1000.0 {
        val / 1000.0
    } else {
        val
    };
    (1.0..=130.0).contains(&c).then_some(c)
}

fn find_sysfs_gpu_busy_path(sys_root: &Path) -> Option<PathBuf> {
    for rel in [
        "class/kgsl/kgsl-3d0/gpu_busy_percentage",
        "kernel/gpu/gpu_busy",
        "class/misc/mali0/device/utilization",
    ] {
        let candidate = sys_root.join(rel);
        if let Ok(text) = fs::read_to_string(&candidate) {
            if parse_gpu_busy_str(&text).is_some() {
                return Some(candidate);
            }
        }
    }
    let devfreq_dir = sys_root.join("class/devfreq");
    if let Ok(entries) = fs::read_dir(devfreq_dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_ascii_lowercase();
            if !(name.contains("gpu") || name.contains("kgsl") || name.contains("mali")) {
                continue;
            }
            let load_path = entry.path().join("load");
            if let Ok(text) = fs::read_to_string(&load_path) {
                if parse_gpu_busy_str(&text).is_some() {
                    return Some(load_path);
                }
            }
        }
    }
    None
}

fn find_sysfs_gpu_temp_path(sys_root: &Path) -> Option<PathBuf> {
    let thermal_dir = sys_root.join("class/thermal");
    let entries = fs::read_dir(thermal_dir).ok()?;
    for entry in entries.flatten() {
        let zdir = entry.path();
        let Ok(kind) = fs::read_to_string(zdir.join("type")) else {
            continue;
        };
        let lower = kind.trim().to_ascii_lowercase();
        if lower.starts_with("gpuss") || lower == "gpu" || lower.contains("gpu-therm") {
            let temp_path = zdir.join("temp");
            if let Ok(raw) = fs::read_to_string(&temp_path) {
                if parse_thermal_celsius(&raw).is_some() {
                    return Some(temp_path);
                }
            }
        }
    }
    None
}

pub struct SystemTelemetry {
    last_cpu_s: f64,
    last_at: Instant,
    cores: f64,
    gpu_busy_path: Option<PathBuf>,
    gpu_temp_path: Option<PathBuf>,
    probed_sysfs: bool,
    last_sampled_sys: Instant,
    cached_raw: RawAndroidPerf,
    cached_text: PerfTelemetryText,
}

impl SystemTelemetry {
    pub fn new() -> Self {
        let cores = std::thread::available_parallelism()
            .map(|n| n.get() as f64)
            .unwrap_or(1.0)
            .max(1.0);
        let now = Instant::now();
        Self {
            last_cpu_s: process_cpu_seconds(),
            last_at: now,
            cores,
            gpu_busy_path: None,
            gpu_temp_path: None,
            probed_sysfs: false,
            last_sampled_sys: now - std::time::Duration::from_secs(10),
            cached_raw: RawAndroidPerf::default(),
            cached_text: PerfTelemetryText::default(),
        }
    }

    #[cfg_attr(not(target_os = "android"), allow(dead_code))]
    pub fn last_thermal_status(&self) -> i32 {
        self.cached_raw.thermal_status
    }

    pub fn sample_with<F>(&mut self, jni_fn: F) -> PerfTelemetryText
    where
        F: FnOnce() -> RawAndroidPerf,
    {
        let now = Instant::now();
        let sys_elapsed = now.duration_since(self.last_sampled_sys).as_secs_f64();
        if sys_elapsed < 0.95 && !self.cached_text.cpu.is_empty() {
            return self.cached_text.clone();
        }
        self.last_sampled_sys = now;
        if !self.probed_sysfs {
            self.probed_sysfs = true;
            let sys_root = Path::new("/sys");
            self.gpu_busy_path = find_sysfs_gpu_busy_path(sys_root);
            self.gpu_temp_path = find_sysfs_gpu_temp_path(sys_root);
        }

        let cpu_now = process_cpu_seconds();
        let cpu_elapsed = now.duration_since(self.last_at).as_secs_f64().max(0.05);
        let proc_cpu_pct = (((cpu_now - self.last_cpu_s) / (cpu_elapsed * self.cores)) * 100.0)
            .clamp(0.0, 100.0);
        self.last_cpu_s = cpu_now;
        self.last_at = now;

        let raw = jni_fn();
        self.cached_raw = raw;

        let sysfs_gpu_pct = self
            .gpu_busy_path
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| parse_gpu_busy_str(&s));
        let sysfs_gpu_temp = self
            .gpu_temp_path
            .as_ref()
            .and_then(|p| fs::read_to_string(p).ok())
            .and_then(|s| parse_thermal_celsius(&s));

        self.cached_text =
            format_telemetry_display(proc_cpu_pct, sysfs_gpu_pct, sysfs_gpu_temp, raw);
        self.cached_text.clone()
    }
}

pub fn format_telemetry_display(
    proc_cpu_pct: f64,
    sysfs_gpu_pct: Option<f64>,
    sysfs_gpu_temp_c: Option<f64>,
    raw: RawAndroidPerf,
) -> PerfTelemetryText {
    let cpu_pct = proc_cpu_pct.clamp(0.0, 100.0);
    let thermal_warn = raw.thermal_status >= 2;
    let cpu = if thermal_warn {
        format!("CPU {cpu_pct:.0}%·热")
    } else {
        format!("CPU {cpu_pct:.0}%")
    };

    let gpu_pct = raw.gpu_headroom_busy_pct.or(sysfs_gpu_pct);
    let gpu = if let Some(pct) = gpu_pct {
        format!("GPU {pct:.0}%")
    } else if let Some(temp) = sysfs_gpu_temp_c {
        format!("GPU {temp:.0}°C")
    } else {
        "GPU --".to_owned()
    };

    let power = if let Some(mw) = raw.power_mw {
        let watts = mw as f64 / 1000.0;
        if raw.power_net_charging {
            format!("+{watts:.1}W")
        } else {
            format!("{watts:.1}W")
        }
    } else {
        "--W".to_owned()
    };

    PerfTelemetryText {
        cpu,
        gpu,
        power,
        thermal_warn,
        power_charging: raw.power_net_charging,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sysfs_gpu_busy_and_thermal_strings() {
        assert_eq!(parse_gpu_busy_str(" 67 %\n"), Some(67.0));
        assert_eq!(parse_gpu_busy_str("42@600000000\n"), Some(42.0));
        assert_eq!(parse_gpu_busy_str("120"), Some(100.0));
        assert_eq!(parse_gpu_busy_str(""), None);

        assert_eq!(parse_thermal_celsius("51700\n"), Some(51.7));
        assert_eq!(parse_thermal_celsius("48.5"), Some(48.5));
        assert_eq!(parse_thermal_celsius("-9"), None);
    }

    #[test]
    fn maps_android_thermal_statuses_into_governor_tiers() {
        use retrobox_video::enhance::{EnhanceTier, PowerMode, ThermalGovernor, ThermalLevel, ThermalPolicy};
        assert_eq!(map_android_thermal_level(-1), ThermalLevel::Nominal);
        assert_eq!(map_android_thermal_level(1), ThermalLevel::Nominal);
        assert_eq!(map_android_thermal_level(2), ThermalLevel::Fair);
        assert_eq!(map_android_thermal_level(3), ThermalLevel::Serious);
        assert_eq!(map_android_thermal_level(4), ThermalLevel::Critical);

        let mut gov = ThermalGovernor::new(10_000);
        assert_eq!(
            gov.evaluate(map_android_thermal_level(3), PowerMode::BatteryBalanced, ThermalPolicy::AutoAdapt, 0.8, 1_000),
            EnhanceTier::Lightweight
        );
        assert_eq!(
            gov.evaluate(map_android_thermal_level(4), PowerMode::BatteryBalanced, ThermalPolicy::AutoAdapt, 0.8, 2_000),
            EnhanceTier::SafeBaseline
        );
    }

    #[test]
    fn parses_jni_metrics_and_formats_priority_tiers() {
        let raw = parse_jni_perf_array(&[42_500, 68_200, 4_650, 1, 0, 7]);
        assert_eq!(raw.cpu_headroom_busy_pct, Some(42.5));
        assert_eq!(raw.gpu_headroom_busy_pct, Some(68.2));
        assert_eq!(raw.power_mw, Some(4_650));
        assert!(!raw.power_net_charging);
        assert_eq!(raw.thermal_status, 0);

        let full = format_telemetry_display(38.4, Some(50.0), Some(51.7), raw);
        assert_eq!(
            full,
            PerfTelemetryText {
                cpu: "CPU 38%".to_owned(),
                gpu: "GPU 68%".to_owned(),
                power: "4.7W".to_owned(),
                thermal_warn: false,
                power_charging: false,
            }
        );

        let charging_sysfs = format_telemetry_display(
            24.0,
            Some(54.0),
            Some(51.7),
            RawAndroidPerf {
                cpu_headroom_busy_pct: None,
                gpu_headroom_busy_pct: None,
                power_mw: Some(3_210),
                power_net_charging: true,
                thermal_status: 2,
            },
        );
        assert_eq!(
            charging_sysfs,
            PerfTelemetryText {
                cpu: "CPU 24%·热".to_owned(),
                gpu: "GPU 54%".to_owned(),
                power: "+3.2W".to_owned(),
                thermal_warn: true,
                power_charging: true,
            }
        );

        let temp_fallback = format_telemetry_display(
            12.0,
            None,
            Some(51.7),
            RawAndroidPerf::default(),
        );
        assert_eq!(temp_fallback.gpu, "GPU 52°C");
        assert_eq!(temp_fallback.power, "--W");

        let minimal = format_telemetry_display(8.0, None, None, RawAndroidPerf::default());
        assert_eq!(minimal.gpu, "GPU --");
        assert_eq!(minimal.power, "--W");
    }

    #[test]
    fn sysfs_probes_discover_mock_kgsl_and_thermal_zones() {
        let dir = tempfile::tempdir().unwrap();
        let kgsl = dir.path().join("class/kgsl/kgsl-3d0");
        fs::create_dir_all(&kgsl).unwrap();
        fs::write(kgsl.join("gpu_busy_percentage"), " 55 %\n").unwrap();
        assert_eq!(
            find_sysfs_gpu_busy_path(dir.path()),
            Some(kgsl.join("gpu_busy_percentage"))
        );

        let tz = dir.path().join("class/thermal/thermal_zone23");
        fs::create_dir_all(&tz).unwrap();
        fs::write(tz.join("type"), "gpuss-0\n").unwrap();
        fs::write(tz.join("temp"), "52300\n").unwrap();
        assert_eq!(
            find_sysfs_gpu_temp_path(dir.path()),
            Some(tz.join("temp"))
        );
    }

    #[test]
    fn system_telemetry_caches_samples_within_one_second_interval() {
        let mut t = SystemTelemetry::new();
        assert!(process_cpu_seconds() >= 0.0);
        let mut calls = 0usize;
        let first = t.sample_with(|| {
            calls += 1;
            RawAndroidPerf {
                cpu_headroom_busy_pct: Some(25.0),
                gpu_headroom_busy_pct: Some(41.0),
                power_mw: Some(3_900),
                power_net_charging: false,
                thermal_status: 0,
            }
        });
        let second = t.sample_with(|| {
            calls += 1;
            RawAndroidPerf::default()
        });
        assert_eq!(calls, 1);
        assert_eq!(first, second);
        assert_eq!(first.gpu, "GPU 41%");
        assert_eq!(first.power, "3.9W");
    }
}
