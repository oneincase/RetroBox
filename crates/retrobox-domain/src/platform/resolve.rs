//! 核心动态库路径解析的纯领域规则（调用方传入开发目录锚点）。

use super::profiles::PlatformProfile;
use std::path::{Path, PathBuf};

/// 核心动态库解析顺序：环境变量 → 打包 App 的 Resources/ → 调用方给定的
/// 开发目录。原为 prototype 的 `resolve_core_path`（CARGO_MANIFEST_DIR 锚定
/// prototype/macos）；拆分后由各调用方传入自己的开发目录锚点，纯路径逻辑
/// 下沉领域层（ARC-003 阶段拆分，行为逐行保留）。
pub fn resolve_core_path_in(
    profile: &PlatformProfile,
    dev_core_dir: &Path,
) -> Option<PathBuf> {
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
    let dev = dev_core_dir.join(profile.default_core_file);
    dev.exists().then_some(dev)
}
