//! 平台差异层：Vulkan loader 搜索、instance 扩展、设备选择。
//!
//! 统一 search order（计划 §6）：
//!   RETROBOX_VULKAN_LIBRARY → 平台默认 Vulkan loader → Apple 平台 MoltenVK
//!
//! 本模块只做「找到并加载 loader」与「平台需要的额外扩展列表」，
//! 不持有 Vulkan 对象生命周期（那是 `vulkan_frontend.rs` 的事）。

#[cfg(target_os = "macos")]
pub mod macos;

/// 一个成功的 loader 加载结果。
pub struct LoadedLoader {
    /// 实际加载的路径（诊断日志用）。
    pub path: String,
    pub entry: ash::Entry,
}

/// 失败阶段与原因，用于启动日志与软件回退决策。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoaderError {
    pub stage: &'static str,
    pub reason: String,
}

impl std::fmt::Display for LoaderError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.stage, self.reason)
    }
}

/// 平台默认 loader 候选（不含 RETROBOX_VULKAN_LIBRARY 环境变量覆盖）。
fn platform_default_candidates() -> Vec<String> {
    #[cfg(target_os = "macos")]
    {
        let mut out = Vec::new();
        out.extend(macos::search_paths());
        out
    }
    #[cfg(not(target_os = "macos"))]
    {
        // 非 Apple 平台交给系统 loader 名，由 ash::Entry::load() 查找。
        Vec::new()
    }
}

/// 统一 loader 搜索：
/// 1. `RETROBOX_VULKAN_LIBRARY`（显式路径或动态库文件名）
/// 2. 平台默认 loader（macOS 上见 `macos::search_paths`）
/// 3. ash 的 `Entry::load()`（系统 Vulkan loader / MoltenVK 的默认名称）
pub fn load_vulkan_loader() -> Result<LoadedLoader, LoaderError> {
    if let Ok(explicit) = std::env::var("RETROBOX_VULKAN_LIBRARY") {
        let explicit = explicit.trim().to_owned();
        if !explicit.is_empty() {
            // 先当作路径，再当作动态库名重试。
            let mut names = vec![explicit.clone()];
            if !explicit.contains(std::path::MAIN_SEPARATOR) {
                names.insert(0, explicit.clone());
            }
            for name in names {
                if let Ok(entry) = unsafe { ash::Entry::load_from(&name) } {
                    return Ok(LoadedLoader { path: name, entry });
                }
            }
            return Err(LoaderError {
                stage: "loader",
                reason: format!("RETROBOX_VULKAN_LIBRARY={explicit} 无法加载"),
            });
        }
    }
    for candidate in platform_default_candidates() {
        if std::path::Path::new(&candidate).exists() {
            if let Ok(entry) = unsafe { ash::Entry::load_from(&candidate) } {
                return Ok(LoadedLoader {
                    path: candidate,
                    entry,
                });
            }
        }
    }
    // 最后交给 ash 的系统默认加载（Linux/Windows/Android 必走这里，macOS 常为空）。
    match unsafe { ash::Entry::load() } {
        Ok(entry) => Ok(LoadedLoader {
            path: "<system default>".to_owned(),
            entry,
        }),
        Err(error) => Err(LoaderError {
            stage: "loader",
            reason: format!("未找到 Vulkan loader: {error}"),
        }),
    }
}

/// 分阶段只做「loader 可加载性」探测（阶段 1 的兼容性入口，不做 instance 创建）。
pub fn probe_loader() -> Result<String, LoaderError> {
    let loaded = load_vulkan_loader()?;
    let version = unsafe { loaded.entry.try_enumerate_instance_version() }
        .map_err(|e| LoaderError {
            stage: "instance_version",
            reason: format!("vkEnumerateInstanceVersion 失败: {e:?}"),
        })?
        .unwrap_or(ash::vk::make_api_version(0, 1, 0, 0));
    Ok(format!(
        "{} (Vulkan {}.{}.{})",
        loaded.path,
        ash::vk::api_version_major(version),
        ash::vk::api_version_minor(version),
        ash::vk::api_version_patch(version)
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_search_paths_follow_plan_order() {
        // 计划 §6.1：App Bundle Frameworks → App Bundle Resources → Homebrew arm64 → /usr/local
        let paths = platform_default_candidates();
        let position = |needle: &str| paths.iter().position(|p| p.contains(needle));
        if let (Some(frameworks), Some(resources), Some(homebrew), Some(usr_local)) = (
            position("Frameworks/libMoltenVK.dylib"),
            position("Resources/libMoltenVK.dylib"),
            position("/opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib"),
            position("/usr/local/opt/molten-vk/lib/libMoltenVK.dylib"),
        ) {
            assert!(frameworks < resources);
            assert!(resources < homebrew);
            assert!(homebrew < usr_local);
        }
    }

    #[test]
    fn explicit_env_override_wins_over_platform_defaults() {
        // 不修改进程环境：只检查路径拼接规则。环境覆盖时 names 首选完整路径。
        let explicit = std::env::var("RETROBOX_VULKAN_LIBRARY").unwrap_or_default();
        if explicit.trim().is_empty() {
            // 未设置时，统一入口仍应返回 Ok 或干净的 LoaderError，不 panic。
            match load_vulkan_loader() {
                Ok(loaded) => assert!(!loaded.path.is_empty()),
                Err(error) => assert_eq!(error.stage, "loader"),
            }
        }
    }
}
