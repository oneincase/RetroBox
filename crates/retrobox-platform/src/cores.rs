//! 模拟器核心与随仓开源 BIOS 的开发目录解析：统一收敛 `CARGO_MANIFEST_DIR`
//! 锚点（workspace 根下的 `platforms/macos/`），消除 `prototype` 与
//! `crates/retrobox-app` 之间的双份路径包装；打包运行走 App Resources 分支。

use retrobox_domain::platform::{resolve_core_path_in, PlatformProfile};
use std::path::{Path, PathBuf};

/// 开发仓内预编译 libretro 核心动态库目录（`platforms/macos/`）。
pub fn dev_core_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../platforms/macos")
}

/// 开发仓内随仓开源 NDS BIOS 播种源（`platforms/macos/freebios/`）。
pub fn dev_freebios_dir() -> PathBuf {
    dev_core_dir().join("freebios")
}

/// 核心动态库解析顺序：环境变量 → 打包 App 的 Resources/ → 开发仓 `platforms/macos/`。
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

        let dev = dev_core_dir().join(profile.default_core_file);
        if dev.exists() {
            assert_eq!(resolve_core_path(profile).unwrap(), dev);
        }
    }

    #[test]
    fn dev_core_dir_points_to_platforms_macos() {
        let dev = dev_core_dir();
        assert!(
            dev.ends_with("platforms/macos"),
            "dev_core_dir 指向错误: {}",
            dev.display()
        );
        assert!(
            dev_freebios_dir().join("bios7.bin").exists(),
            "freebios 锚点失效: {}",
            dev_freebios_dir().display()
        );
    }
}
