//! 核心动态库路径解析与跨平台路径规范化纯领域规则。

use super::profiles::{core_filename_for_os, PlatformProfile};
use std::path::{Path, PathBuf};

/// 剥离 Windows `std::fs::canonicalize()` 生成的 `\\?\` / `\\?\UNC\` verbatim 前缀，
/// 避免部分 C 语言 Libretro 核心或文件管理器拒绝识别路径。非 verbatim 路径原样返回。
pub fn strip_windows_verbatim_prefix(path: &Path) -> PathBuf {
    let raw = path.to_string_lossy();
    let stripped = strip_windows_verbatim_str(&raw);
    if stripped == raw.as_ref() {
        path.to_path_buf()
    } else {
        PathBuf::from(stripped)
    }
}

fn strip_windows_verbatim_str(raw: &str) -> String {
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_owned()
    } else {
        raw.to_owned()
    }
}

/// 不同桌面操作系统放置核心动态库的推荐目录提示（供缺少核心报错与设置页展示）。
pub fn core_dir_hint_for_os(target_os: &str) -> &'static str {
    match target_os {
        "windows" => r"cores\",
        "macos" => "RetroBox.app/Contents/Resources/",
        "linux" => "lib/retrobox/cores/",
        _ => "cores/",
    }
}

/// 生成统一的可读缺少核心错误文案，包含核心文件名、放置目录提示与覆盖环境变量。
pub fn missing_core_message(profile: &PlatformProfile, target_os: &str) -> String {
    let filename = core_filename_for_os(profile.default_core_stem, target_os);
    let hint = core_dir_hint_for_os(target_os);
    format!(
        "缺少 {} 核心（{}），请放入 {} 或设置 {} / Missing {} core ({})",
        profile.display_name, filename, hint, profile.core_env_var, profile.display_name, filename
    )
}

/// 可测试的跨平台核心路径解析顺序：
/// 1. 环境变量 `RETROBOX_<P>_CORE`（非空）
/// 2. 打包目录（按平台惯例布局依次探测）：
///    - `<exe_dir>/cores/<core_file>`（Windows 便携/安装包与同目录结构）
///    - `<exe_dir>/<core_file>`（可执行文件同目录回退）
///    - `<exe_dir>/../Resources/<core_file>`（macOS App Bundle）
///    - `<exe_dir>/../lib/retrobox/cores/<core_file>`（Linux FHS / AppImage）
/// 3. 调用方给定的开发仓核心目录 `dev_core_dir/<core_file>`
pub fn resolve_core_path_with_exe(
    profile: &PlatformProfile,
    exe: Option<&Path>,
    dev_core_dir: &Path,
    target_os: &str,
) -> Option<PathBuf> {
    if let Ok(path) = std::env::var(profile.core_env_var) {
        let trimmed = path.trim();
        if !trimmed.is_empty() {
            return Some(PathBuf::from(trimmed));
        }
    }
    let filename = core_filename_for_os(profile.default_core_stem, target_os);
    if let Some(exe_dir) = exe.and_then(|p| p.parent()) {
        let candidates = [
            Some(exe_dir.join("cores").join(&filename)),
            Some(exe_dir.join(&filename)),
            exe_dir
                .parent()
                .map(|p| p.join("Resources").join(&filename)),
            exe_dir
                .parent()
                .map(|p| p.join("lib/retrobox/cores").join(&filename)),
        ];
        for candidate in candidates.into_iter().flatten() {
            if candidate.exists() {
                return Some(candidate);
            }
        }
    }
    let dev = dev_core_dir.join(&filename);
    if dev.exists() {
        return Some(dev);
    }
    // Wii U 上游源码默认产出名为 `parallel_gx2_libretro`，构建脚本重命名为 `cemu_libretro`；
    // 运行时兼容两者：先找 `cemu_libretro`，找不到时回退查找 `parallel_gx2_libretro`。
    if profile.id == "wiiu" {
        let alt = core_filename_for_os("parallel_gx2_libretro", target_os);
        if let Some(exe_dir) = exe.and_then(|p| p.parent()) {
            for candidate in [
                Some(exe_dir.join("cores").join(&alt)),
                Some(exe_dir.join(&alt)),
                exe_dir.parent().map(|p| p.join("Resources").join(&alt)),
                exe_dir
                    .parent()
                    .map(|p| p.join("lib/retrobox/cores").join(&alt)),
            ]
            .into_iter()
            .flatten()
            {
                if candidate.exists() {
                    return Some(candidate);
                }
            }
        }
        let dev_alt = dev_core_dir.join(&alt);
        if dev_alt.exists() {
            return Some(dev_alt);
        }
    }
    None
}

/// 核心动态库解析入口：环境变量 → 当前可执行文件对应的三端打包布局 → 开发目录锚点。
pub fn resolve_core_path_in(
    profile: &PlatformProfile,
    dev_core_dir: &Path,
) -> Option<PathBuf> {
    let exe = std::env::current_exe().ok();
    resolve_core_path_with_exe(profile, exe.as_deref(), dev_core_dir, std::env::consts::OS)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::platform::profile_for;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn strip_windows_verbatim_handles_drive_unc_and_regular_paths() {
        assert_eq!(
            strip_windows_verbatim_str(r"\\?\C:\Users\Player\ROMs"),
            r"C:\Users\Player\ROMs"
        );
        assert_eq!(
            strip_windows_verbatim_str(r"\\?\UNC\nas\share\roms"),
            r"\\nas\share\roms"
        );
        assert_eq!(strip_windows_verbatim_str("/Users/test/roms"), "/Users/test/roms");
        assert_eq!(
            strip_windows_verbatim_prefix(Path::new("/tmp/plain")),
            PathBuf::from("/tmp/plain")
        );
    }

    #[test]
    fn core_filename_matches_desktop_platform_suffixes() {
        assert_eq!(core_filename_for_os("fceumm_libretro", "windows"), "fceumm_libretro.dll");
        assert_eq!(core_filename_for_os("fceumm_libretro", "linux"), "fceumm_libretro.so");
        assert_eq!(core_filename_for_os("fceumm_libretro", "macos"), "fceumm_libretro.dylib");

        let nes = profile_for("nes").unwrap();
        let win_msg = missing_core_message(nes, "windows");
        assert!(win_msg.contains("NES"));
        assert!(win_msg.contains("fceumm_libretro.dll"));
        assert!(win_msg.contains(r"cores\"));
        assert!(win_msg.contains("RETROBOX_NES_CORE"));
    }

    #[test]
    fn resolve_core_path_supports_windows_linux_and_macos_layouts() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrobox-core-resolve-{stamp}"));
        let gb = profile_for("gb").unwrap();
        let prev = std::env::var_os(gb.core_env_var);
        std::env::remove_var(gb.core_env_var);

        // Windows portable / installed: <exe_dir>/cores/<stem>.dll
        let win_dir = root.join("win");
        std::fs::create_dir_all(win_dir.join("cores")).unwrap();
        let win_exe = win_dir.join("retrobox.exe");
        let win_core = win_dir.join("cores/gambatte_libretro.dll");
        std::fs::write(&win_exe, b"").unwrap();
        std::fs::write(&win_core, b"").unwrap();
        assert_eq!(
            resolve_core_path_with_exe(gb, Some(&win_exe), &root.join("dev"), "windows"),
            Some(win_core)
        );

        // Linux AppImage / FHS: <exe_dir>/../lib/retrobox/cores/<stem>.so
        let linux_bin = root.join("usr/bin");
        let linux_cores = root.join("usr/lib/retrobox/cores");
        std::fs::create_dir_all(&linux_bin).unwrap();
        std::fs::create_dir_all(&linux_cores).unwrap();
        let linux_exe = linux_bin.join("retrobox");
        let linux_core = linux_cores.join("gambatte_libretro.so");
        std::fs::write(&linux_exe, b"").unwrap();
        std::fs::write(&linux_core, b"").unwrap();
        assert_eq!(
            resolve_core_path_with_exe(gb, Some(&linux_exe), &root.join("dev"), "linux"),
            Some(linux_core)
        );

        // macOS App Bundle: <exe_dir>/../Resources/<stem>.dylib
        let mac_bin = root.join("RetroBox.app/Contents/MacOS");
        let mac_res = root.join("RetroBox.app/Contents/Resources");
        std::fs::create_dir_all(&mac_bin).unwrap();
        std::fs::create_dir_all(&mac_res).unwrap();
        let mac_exe = mac_bin.join("retrobox");
        let mac_core = mac_res.join("gambatte_libretro.dylib");
        std::fs::write(&mac_exe, b"").unwrap();
        std::fs::write(&mac_core, b"").unwrap();
        assert_eq!(
            resolve_core_path_with_exe(gb, Some(&mac_exe), &root.join("dev"), "macos"),
            Some(mac_core)
        );

        if let Some(v) = prev {
            std::env::set_var(gb.core_env_var, v);
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wiiu_resolves_cemu_with_parallel_gx2_fallback() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrobox-wiiu-core-{stamp}"));
        let dev = root.join("dev");
        std::fs::create_dir_all(&dev).unwrap();
        let wiiu = profile_for("wiiu").unwrap();
        let prev = std::env::var_os(wiiu.core_env_var);
        std::env::remove_var(wiiu.core_env_var);

        let pgx = dev.join("parallel_gx2_libretro.dylib");
        std::fs::write(&pgx, b"").unwrap();
        assert_eq!(
            resolve_core_path_with_exe(wiiu, None, &dev, "macos"),
            Some(pgx)
        );

        let cemu = dev.join("cemu_libretro.dylib");
        std::fs::write(&cemu, b"").unwrap();
        assert_eq!(
            resolve_core_path_with_exe(wiiu, None, &dev, "macos"),
            Some(cemu)
        );

        if let Some(v) = prev {
            std::env::set_var(wiiu.core_env_var, v);
        }
        let _ = std::fs::remove_dir_all(&root);
    }
}
