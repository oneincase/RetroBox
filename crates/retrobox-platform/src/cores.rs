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
