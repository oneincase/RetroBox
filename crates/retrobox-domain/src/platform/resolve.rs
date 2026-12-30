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

/// 返回目标平台 / 架构对应的核心子目录名（如 `macos`、`windows-x86_64`、`linux-x86_64`）。
pub fn dev_core_subdir(target_os: &str, target_arch: &str) -> &'static str {
    match (target_os, target_arch) {
        ("macos", _) => "macos",
        ("windows", "aarch64") => "windows-aarch64",
        ("windows", _) => "windows-x86_64",
        ("linux", "aarch64") => "linux-aarch64",
        ("linux", _) => "linux-x86_64",
        _ => "macos",
    }
}

fn sibling_retrobox_core_root(repo_root: &Path) -> Option<PathBuf> {
    let canonical = std::fs::canonicalize(repo_root).ok();
    let base = canonical.as_deref().unwrap_or(repo_root);
    let sibling = base.parent()?.join("RetroBoxCore");
    sibling.is_dir().then_some(sibling)
}

/// 可测试的开发仓核心目录解析：优先 `RETROBOX_CORE_DIR` 环境变量，其次同级 `../RetroBoxCore/dist/<subdir>`，
/// 最后回退到当前仓库内的 `platforms/<subdir>`。
pub fn dev_core_dir_for_workspace_with_env(
    repo_root: &Path,
    target_os: &str,
    target_arch: &str,
    env_core_dir: Option<&str>,
) -> PathBuf {
    let subdir = dev_core_subdir(target_os, target_arch);
    if let Some(explicit) = env_core_dir.map(str::trim).filter(|s| !s.is_empty()) {
        return PathBuf::from(explicit).join("dist").join(subdir);
    }
    let in_repo = repo_root.join("platforms").join(subdir);
    if let Some(sibling) = sibling_retrobox_core_root(repo_root) {
        let external = sibling.join("dist").join(subdir);
        if external.is_dir() || (!in_repo.is_dir() && sibling.join("manifests/cores.json").is_file()) {
            return external;
        }
    }
    in_repo
}

/// 解析当前开发工作区的预编译 libretro 核心目录（`RETROBOX_CORE_DIR` → 同级 `RetroBoxCore/dist/<os>` → `platforms/<os>`）。
pub fn dev_core_dir_for_workspace(
    repo_root: &Path,
    target_os: &str,
    target_arch: &str,
) -> PathBuf {
    let env_core_dir = std::env::var("RETROBOX_CORE_DIR").ok();
    dev_core_dir_for_workspace_with_env(repo_root, target_os, target_arch, env_core_dir.as_deref())
}

/// 可测试的开发仓随仓开源 NDS BIOS 目录解析：优先 `RETROBOX_CORE_DIR`、其次同级 `RetroBoxCore/assets/freebios`，
/// 回退到仓内 `platforms/common/freebios/` 与 `platforms/macos/freebios/`。
pub fn dev_freebios_dir_for_workspace_with_env(
    repo_root: &Path,
    env_core_dir: Option<&str>,
) -> PathBuf {
    if let Some(explicit) = env_core_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let root = PathBuf::from(explicit);
        let assets = root.join("assets/freebios");
        if assets.is_dir() {
            return assets;
        }
        let dist = root.join("dist/macos/freebios");
        if dist.is_dir() {
            return dist;
        }
        return assets;
    }
    if let Some(sibling) = sibling_retrobox_core_root(repo_root) {
        let assets = sibling.join("assets/freebios");
        if assets.is_dir() {
            return assets;
        }
    }
    let platforms_root = repo_root.join("platforms");
    let common = platforms_root.join("common/freebios");
    if common.exists() {
        common
    } else {
        platforms_root.join("macos/freebios")
    }
}

/// 解析当前开发工作区的随仓开源 NDS BIOS 播种源目录。
pub fn dev_freebios_dir_for_workspace(repo_root: &Path) -> PathBuf {
    let env_core_dir = std::env::var("RETROBOX_CORE_DIR").ok();
    dev_freebios_dir_for_workspace_with_env(repo_root, env_core_dir.as_deref())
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
    fn workspace_core_and_freebios_prefer_env_then_sibling_then_in_repo() {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrobox-core-ws-{stamp}"));
        let retrobox = root.join("RetroBox");
        let core_repo = root.join("RetroBoxCore");
        std::fs::create_dir_all(retrobox.join("platforms/macos/freebios")).unwrap();

        // 1. 仅 RetroBox 仓存在：回退到 platforms/<subdir>
        assert_eq!(
            dev_core_dir_for_workspace_with_env(&retrobox, "macos", "aarch64", None),
            retrobox.join("platforms/macos")
        );
        assert_eq!(
            dev_freebios_dir_for_workspace_with_env(&retrobox, None),
            retrobox.join("platforms/macos/freebios")
        );

        // 2. 同级 RetroBoxCore 就绪：优先 RetroBoxCore/dist/<subdir> 与 assets/freebios
        //    同时验证含未规范化 `..` 的 CARGO_MANIFEST_DIR 风格路径也能正确定位同级目录
        std::fs::create_dir_all(core_repo.join("dist/macos")).unwrap();
        std::fs::create_dir_all(core_repo.join("assets/freebios")).unwrap();
        std::fs::create_dir_all(retrobox.join("crates/retrobox-platform")).unwrap();
        let nested_repo_root = retrobox.join("crates/retrobox-platform/../..");
        let expected_core_dir = std::fs::canonicalize(core_repo.join("dist/macos")).unwrap();
        let expected_bios_dir = std::fs::canonicalize(core_repo.join("assets/freebios")).unwrap();
        assert_eq!(
            dev_core_dir_for_workspace_with_env(&nested_repo_root, "macos", "aarch64", None),
            expected_core_dir
        );
        assert_eq!(
            dev_freebios_dir_for_workspace_with_env(&nested_repo_root, None),
            expected_bios_dir
        );

        // 3. RETROBOX_CORE_DIR 显式覆盖最高优先级
        let custom = root.join("CustomCore");
        assert_eq!(
            dev_core_dir_for_workspace_with_env(
                &retrobox,
                "linux",
                "x86_64",
                Some(custom.to_str().unwrap())
            ),
            custom.join("dist/linux-x86_64")
        );

        let _ = std::fs::remove_dir_all(&root);
    }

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
