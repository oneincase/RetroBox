//! 模拟器核心与随仓开源 BIOS 的开发目录解析：优先 `RETROBOX_CORE_DIR` 与同级
//! `../RetroBoxCore/dist/<os>/`，缺失时回退仓内 `platforms/<os>/`，打包运行走应用内置目录分支。

use retrobox_domain::platform::{
    dev_core_dir_for_workspace, dev_freebios_dir_for_workspace, resolve_core_path_in,
    PlatformProfile,
};
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// 按目标 OS / 架构解析开发仓预编译核心目录。
pub fn dev_core_dir_for(target_os: &str, target_arch: &str) -> PathBuf {
    dev_core_dir_for_workspace(&repo_root(), target_os, target_arch)
}

/// 开发仓内预编译 libretro 核心动态库目录（优先 `RETROBOX_CORE_DIR` / `../RetroBoxCore/dist/<os>/`，回退 `platforms/<os>/`）。
pub fn dev_core_dir() -> PathBuf {
    dev_core_dir_for(std::env::consts::OS, std::env::consts::ARCH)
}

/// 开发仓内随仓开源 NDS BIOS 播种源（优先 `RETROBOX_CORE_DIR` / `../RetroBoxCore/assets/freebios/`，回退 `platforms/`）。
pub fn dev_freebios_dir() -> PathBuf {
    dev_freebios_dir_for_workspace(&repo_root())
}

/// 核心动态库解析顺序：环境变量 → 打包内置核心目录 → `../RetroBoxCore` / `platforms/<os>/`。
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
        let mac = dev_core_dir_for("macos", "aarch64");
        let win = dev_core_dir_for("windows", "x86_64");
        let linux = dev_core_dir_for("linux", "x86_64");
        assert!(mac.ends_with("macos"), "unexpected mac dir: {}", mac.display());
        assert!(
            win.ends_with("windows-x86_64"),
            "unexpected win dir: {}",
            win.display()
        );
        assert!(
            linux.ends_with("linux-x86_64"),
            "unexpected linux dir: {}",
            linux.display()
        );
        assert!(
            dev_freebios_dir().join("bios7.bin").exists(),
            "freebios 锚点失效: {}",
            dev_freebios_dir().display()
        );
    }
}
