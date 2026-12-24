//! 模拟器核心与随仓开源 BIOS 的开发目录解析：按目标平台与架构统一收敛
//! `CARGO_MANIFEST_DIR` 锚点（`platforms/<os>/`），打包运行走应用内置目录分支。

use retrobox_domain::platform::{resolve_core_path_in, PlatformProfile};
use std::path::{Path, PathBuf};

/// 按目标 OS / 架构解析开发仓预编译核心目录名。
pub fn dev_core_dir_for(target_os: &str, target_arch: &str) -> PathBuf {
    let subdir = match (target_os, target_arch) {
        ("macos", _) => "macos",
        ("windows", "aarch64") => "windows-aarch64",
        ("windows", _) => "windows-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("linux", _) => "linux-x86_64",
        _ => "macos",
    };
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../platforms")
        .join(subdir)
}

/// 开发仓内预编译 libretro 核心动态库目录（`platforms/<os>/`）。
pub fn dev_core_dir() -> PathBuf {
    dev_core_dir_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// 开发仓内随仓开源 NDS BIOS 播种源（优先 `platforms/common/freebios/`，回退 `platforms/macos/freebios/`）。
pub fn dev_freebios_dir() -> PathBuf {
    let platforms_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../platforms");
    let common = platforms_root.join("common/freebios");
    if common.exists() {
        common
    } else {
        platforms_root.join("macos/freebios")
    }
}

/// 核心动态库解析顺序：环境变量 → 打包内置核心目录 → 开发仓 `platforms/<os>/`。
pub fn resolve_core_path(profile: &PlatformProfile) -> Option<PathBuf> {
    resolve_core_path_in(profile, &dev_core_dir())
}

pub use retrobox_domain::platform::{core_dir_hint_for_os, missing_core_message};

/// 单个平台的核心就绪检查结果（供 UI 展示与设置页核心列表消费）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreFileReport {
    pub platform: &'static str,
    pub display_name: &'static str,
    pub filename: String,
    pub env_var: &'static str,
    pub path: Option<PathBuf>,
    pub available: bool,
}

/// 巡检全部平台的核心动态库是否就绪（只做轻量 env/stat 检查）。
pub fn inspect_cores() -> Vec<CoreFileReport> {
    retrobox_domain::platform::PROFILES
        .iter()
        .map(|profile| {
            let path = resolve_core_path(profile);
            let available = path.is_some();
            CoreFileReport {
                platform: profile.id,
                display_name: profile.display_name,
                filename: profile.default_core_filename(),
                env_var: profile.core_env_var,
                path,
                available,
            }
        })
        .collect()
}

/// 提取缺少核心动态库的平台 ID 集合（小写 ID，如 `"nes"`）。
pub fn missing_core_platforms(cores: &[CoreFileReport]) -> std::collections::HashSet<String> {
    cores
        .iter()
        .filter(|core| !core.available)
        .map(|core| core.platform.to_owned())
        .collect()
}

/// 返回本机放置第三方核心的本地目录，供设置页「打开核心目录」使用。
pub fn preferred_core_dir() -> PathBuf {
    let target_os = std::env::consts::OS;
    if let Ok(exe) = std::env::current_exe() {
        if let Some(exe_dir) = exe.parent() {
            let packaged = match target_os {
                "macos" => exe_dir
                    .parent()
                    .filter(|p| p.file_name().is_some_and(|n| n == "Contents"))
                    .map(|p| p.join("Resources")),
                "linux" => exe_dir
                    .parent()
                    .map(|p| p.join("lib/retrobox/cores"))
                    .filter(|p| p.exists()),
                _ => Some(exe_dir.join("cores")),
            };
            if let Some(dir) = packaged {
                return dir;
            }
        }
    }
    dev_core_dir()
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_domain::platform::profile_for;
    use std::sync::Mutex;

    // 修改环境变量的测试串行化，避免并行测试彼此干扰。
    static ENV_LOCK: Mutex<()> = Mutex::new(());

    #[test]
    fn core_resolution_prefers_env_over_bundled() {
        let _guard = ENV_LOCK.lock().unwrap();
        let profile = profile_for("gb").unwrap();
        let prev = std::env::var_os(profile.core_env_var);
        std::env::set_var(profile.core_env_var, "/tmp/override-core.dylib");
        assert_eq!(
            resolve_core_path(profile).unwrap(),
            PathBuf::from("/tmp/override-core.dylib")
        );
        match prev {
            Some(v) => std::env::set_var(profile.core_env_var, v),
            None => std::env::remove_var(profile.core_env_var),
        }

        let dev = dev_core_dir().join(profile.default_core_filename());
        if dev.exists() {
            assert_eq!(resolve_core_path(profile).unwrap(), dev);
        }
    }

    #[test]
    fn dev_core_dir_maps_desktop_platforms_and_freebios_anchor() {
        assert!(dev_core_dir_for("macos", "aarch64").ends_with("platforms/macos"));
        assert!(dev_core_dir_for("windows", "x86_64").ends_with("platforms/windows-x86_64"));
        assert!(dev_core_dir_for("linux", "x86_64").ends_with("platforms/linux-x86_64"));
        assert!(
            dev_freebios_dir().join("bios7.bin").exists(),
            "freebios 锚点失效: {}",
            dev_freebios_dir().display()
        );
    }
}
