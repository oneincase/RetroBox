//! macOS 平台差异：MoltenVK loader 路径、instance 扩展、Apple GPU 偏好。

/// macOS 的 MoltenVK 搜索路径（计划 §6.1），按优先级排序。
///
/// 除了计划列出的四条，还追加 Homebrew 的通用 `lib` 目录（`/opt/homebrew/lib`）
/// 作为最后兜底，因为本机 MoltenVK 就是通过该目录提供的。
pub fn search_paths() -> Vec<String> {
    let mut out = Vec::new();
    if let Some(exe) = std::env::current_exe().ok() {
        // .../App.app/Contents/MacOS/retrobox -> .../App.app/Contents/Frameworks
        if let Some(contents) = exe.parent().and_then(|p| p.parent()) {
            out.push(
                contents
                    .join("Frameworks/libMoltenVK.dylib")
                    .to_string_lossy()
                    .into_owned(),
            );
            out.push(
                contents
                    .join("Resources/libMoltenVK.dylib")
                    .to_string_lossy()
                    .into_owned(),
            );
        }
    }
    // 开发仓或同级 RetroBoxCore 的 MoltenVK：与 Citra core 的 @loader_path 引用共用
    // 同一份副本，避免同进程加载两份 MoltenVK 触发 ObjC 类重复警告
    // （objc: Class MVKBlockObserver is implemented in both ...，2026-12-23）。
    // 打包后该编译期路径不存在，自动落到下一个候选。
    let manifest_dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    if let Some(core_dir) = std::env::var_os("RETROBOX_CORE_DIR")
        .filter(|v| !v.is_empty())
        .map(std::path::PathBuf::from)
    {
        out.push(
            core_dir
                .join("dist/macos/libMoltenVK.dylib")
                .to_string_lossy()
                .into_owned(),
        );
    }
    out.push(
        manifest_dir
            .join("../../../RetroBoxCore/dist/macos/libMoltenVK.dylib")
            .to_string_lossy()
            .into_owned(),
    );
    out.push(
        manifest_dir
            .join("../../platforms/macos/libMoltenVK.dylib")
            .to_string_lossy()
            .into_owned(),
    );
    out.push("/opt/homebrew/opt/molten-vk/lib/libMoltenVK.dylib".to_owned());
    out.push("/usr/local/opt/molten-vk/lib/libMoltenVK.dylib".to_owned());
    out.push("/opt/homebrew/lib/libMoltenVK.dylib".to_owned());
    out.push("/usr/local/lib/libMoltenVK.dylib".to_owned());
    out
}

/// macOS 需要启用的 instance 扩展（计划 §8.1）。
pub const INSTANCE_EXTENSIONS: &[&str] = &[
    "VK_KHR_surface",
    "VK_EXT_metal_surface",
    "VK_KHR_portability_enumeration",
    // validation 层发现：PPSSPP 的 create_device 会启用依赖它的 device 扩展
    // (VK_KHR_present_id / VK_EXT_provoking_vertex)。启用它。
    "VK_KHR_get_physical_device_properties2",
];

/// 创建 instance 的 flag：portability enumeration 允许枚举未通过官方认证的
/// 设备/扩展（MoltenVK 必需）。
pub const INSTANCE_FLAGS: ash::vk::InstanceCreateFlags =
    ash::vk::InstanceCreateFlags::ENUMERATE_PORTABILITY_KHR;

/// 设备级扩展：MoltenVK 作为 portability subset 实现方要求启用。
pub const DEVICE_EXTENSIONS: &[&str] = &["VK_KHR_portability_subset"];
