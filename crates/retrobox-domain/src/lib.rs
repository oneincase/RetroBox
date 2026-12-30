#![deny(warnings)]

//! RetroBox 领域层：平台档案、游戏条目等稳定数据类型与纯函数。
//!
//! 依赖方向约束（见仓库改造计划「依赖边界」）：
//! - 本 crate 不依赖 Slint、wgpu、cpal、rfd、网络或文件扫描实现；
//! - 上层（library / save / sync / emulator / platform / ui / app）依赖本 crate；
//! - 对外接口优先使用明确的数据结构，不暴露内部实现。

pub mod credentials;
pub mod input;
pub mod netplay;
pub mod platform;
pub mod recent;
pub mod save;

/// 不区分大小写地查找目录下的直接子项（Windows/Linux/macOS 大小写混合镜像通用）。
pub fn find_ci_child(dir: &std::path::Path, target: &str) -> Option<std::path::PathBuf> {
    let direct = dir.join(target);
    if direct.exists() {
        return Some(direct);
    }
    std::fs::read_dir(dir)
        .ok()?
        .flatten()
        .find(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(target))
        })
        .map(|e| e.path())
}
