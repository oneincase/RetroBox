#![allow(dead_code)]

//! 平台档案领域类型已迁移至 `retrobox-domain::platform`（ARC-001）。
//! 本文件保留为兼容 shim：`main.rs` 的 `mod platforms;` 与集成测试的
//! `#[path = "../src/platforms.rs"] mod platforms;` 继续按原模块名引用。
//!
//! `resolve_core_path` 依赖 `env!("CARGO_MANIFEST_DIR")` 定位开发仓的
//! `prototype/macos/` 核心目录，属于平台基础设施而非领域数据，因此保留
//! 在 prototype crate；后续随平台适配层迁往 `retrobox-platform`。

pub use retrobox_domain::platform::*;

use std::path::{Path, PathBuf};

/// 核心动态库解析顺序：环境变量 → 打包 App 的 Resources/ → 开发仓的 prototype/macos/。
pub fn resolve_core_path(profile: &PlatformProfile) -> Option<PathBuf> {
    if let Ok(path) = std::env::var(profile.core_env_var) {
        return Some(PathBuf::from(path));
    }
    if let Ok(executable) = std::env::current_exe() {
        let resources = executable
            .parent()?
            .parent()?
            .join("Resources")
            .join(profile.default_core_file);
        if resources.exists() {
            return Some(resources);
        }
    }
    let dev = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("macos")
        .join(profile.default_core_file);
    dev.exists().then_some(dev)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn core_resolution_prefers_env_over_bundled() {
        let profile = profile_for("gb").unwrap();
        // 环境变量优先，即使路径不存在也直接返回（交给加载器报错）
        std::env::set_var(profile.core_env_var, "/tmp/override-core.dylib");
        assert_eq!(
            resolve_core_path(profile).unwrap(),
            PathBuf::from("/tmp/override-core.dylib")
        );
        std::env::remove_var(profile.core_env_var);
        // 开发仓回退：prototype/macos/ 下存在捆绑核心时可用
        let dev = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("macos")
            .join(profile.default_core_file);
        if dev.exists() {
            assert_eq!(resolve_core_path(profile).unwrap(), dev);
        }
    }
}
