//! 应用上下文组装（composition root）：数据目录、BIOS、凭据、同步引擎、
//! 游戏库、元数据队列与模拟器运行时的唯一装配点。
//!
//! 平台胶水（核心/BIOS 开发目录锚点）随组装迁入本 crate；打包运行优先从
//! 应用内置目录解析核心与开源资产，不依赖开发目录回退。

use retrobox_domain::platform::PlatformProfile;
use retrobox_emulator::libretro::{set_save_directory, set_system_directory, LibretroCore};
use retrobox_emulator::runtime::Runtime;
use retrobox_library::catalog::GameLibrary;
use retrobox_library::metadata::MetadataQueue;
use retrobox_platform::bios::BiosReport;
use retrobox_platform::cores::{dev_freebios_dir, resolve_core_path};
use retrobox_platform::credentials::{default_store, NativeCredentialStore};
use retrobox_sync::sync::{LocalFolderProvider, SyncEngine, SyncProvider};
use std::{
    cell::RefCell,
    env,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
};

/// 同步引擎类型（应用层与组合根共用）。
pub type Engine = SyncEngine<Box<dyn SyncProvider + Send + Sync>>;

/// 组装完成的应用服务集合。字段与应用层一一对应，按需解构。
pub struct AppContext<R = Rc<RefCell<Runtime>>> {
    /// 数据根目录（RETROBOX_DATA_DIR 或平台默认目录）。
    pub root: PathBuf,
    pub bios_dir: PathBuf,
    /// BIOS 目录选择持久化文件（bios-directory.txt，选择回调回写）。
    pub bios_config: PathBuf,
    pub bios_report: BiosReport,
    pub store: NativeCredentialStore,
    pub engine: Arc<Mutex<Engine>>,
    pub library: Arc<Mutex<GameLibrary>>,
    pub metadata_queue: MetadataQueue,
    pub runtime: R,
}

impl AppContext {
    pub fn assemble() -> Self {
        AppContext::prepare().expect("initialize application services").attach_runtime()
    }
}

impl AppContext<()> {
    /// 仅在启动线程装配文件、目录与后台服务，禁止将 UI 运行时跨线程移动。
    pub(crate) fn prepare() -> Result<Self, String> {
        let root = resolve_data_root();
        let bios_config = root.join("bios-directory.txt");
        let bios_dir = env::var("RETROBOX_BIOS_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .or_else(|| {
                std::fs::read_to_string(&bios_config)
                    .ok()
                    .map(|path| PathBuf::from(path.trim()))
                    .filter(|p| !p.as_os_str().is_empty())
            })
            .unwrap_or_else(|| root.join("bios"));
        std::fs::create_dir_all(&bios_dir).map_err(|e| format!("BIOS directory: {e}"))?;
        seed_bundled_bios(&bios_dir);
        let _ = std::fs::write(&bios_config, bios_dir.to_string_lossy().as_bytes());
        set_system_directory(&bios_dir)?;
        let bios_report = BiosReport::inspect(&bios_dir);
        let save_dir = env::var("RETROBOX_SAVE_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| root.join("core-saves"));
        let _ = std::fs::create_dir_all(&save_dir);
        set_save_directory(&save_dir)?;
        let store = NativeCredentialStore::new(
            "com.retrobox.sync",
            env::var("RETROBOX_DEVICE_ID").unwrap_or_else(|_| root.to_string_lossy().into_owned()),
        );
        let provider: Box<dyn SyncProvider + Send + Sync> = Box::new(
            LocalFolderProvider::new(&root)
                .map_err(|e| format!("Save directory: {e}"))?
                .with_nes_battery(root.join("sram")),
        );
        let engine = Arc::new(Mutex::new(Engine::new(provider)));
        let library = Arc::new(Mutex::new(
            GameLibrary::open(root.join("library.tsv")).map_err(|e| format!("Game library: {e}"))?,
        ));
        // 凭据经 CredentialStore 端口注入元数据服务（实现来自 retrobox-platform）；
        // 封面入队延迟到应用层读取 cover_mode 后于后台执行，避免禁用自动封面时仍误入队。
        let metadata_queue = MetadataQueue::from_env(root.join("cover-cache"), &default_store());
        Ok(Self { root, bios_dir, bios_config, bios_report, store, engine, library, metadata_queue, runtime: () })
    }

    pub(crate) fn attach_runtime(self) -> AppContext {
        let Self { root, bios_dir, bios_config, bios_report, store, engine, library, metadata_queue, .. } = self;
        let runtime = Rc::new(RefCell::new(Runtime::new(load_platform_core)));
        AppContext { root, bios_dir, bios_config, bios_report, store, engine, library, metadata_queue, runtime }
    }
}

fn non_empty_env(var: impl Fn(&str) -> Option<String>, key: &str) -> Option<PathBuf> {
    var(key)
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .map(PathBuf::from)
}

fn default_data_dir_with(
    exe: Option<&Path>,
    target_os: &str,
    env_lookup: impl Fn(&str) -> Option<String>,
) -> PathBuf {
    if let Some(exe_dir) = exe.and_then(|p| p.parent()) {
        if exe_dir.join("portable.txt").exists() {
            return exe_dir.join("data");
        }
    }
    match target_os {
        "macos" => {
            if let Some(home) = non_empty_env(&env_lookup, "HOME") {
                return home.join("Library/Application Support/RetroBox");
            }
        }
        "windows" => {
            if let Some(local) = non_empty_env(&env_lookup, "LOCALAPPDATA") {
                return local.join("RetroBox");
            }
            if let Some(roaming) = non_empty_env(&env_lookup, "APPDATA") {
                return roaming.join("RetroBox");
            }
            if let Some(profile) = non_empty_env(&env_lookup, "USERPROFILE") {
                return profile.join(".retrobox-data");
            }
        }
        "linux" => {
            if let Some(xdg) = non_empty_env(&env_lookup, "XDG_DATA_HOME") {
                return xdg.join("retrobox");
            }
            if let Some(home) = non_empty_env(&env_lookup, "HOME") {
                return home.join(".local/share/retrobox");
            }
        }
        _ => {}
    }
    env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".retrobox-data")
}

/// 解析应用数据根目录（`RETROBOX_DATA_DIR` 或平台默认目录）。
pub(crate) fn resolve_data_root() -> PathBuf {
    env::var("RETROBOX_DATA_DIR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(default_data_dir)
}

fn default_data_dir() -> PathBuf {
    let exe = env::current_exe().ok();
    default_data_dir_with(exe.as_deref(), env::consts::OS, |key| env::var(key).ok())
}

/// 惰性核心加载器：按平台档案解析核心路径（环境变量 → 打包内置目录 →
/// 开发仓 `platforms/<os>/`），首次用到该平台时才加载，缺失不阻断启动。
pub fn load_platform_core(profile: &PlatformProfile) -> Result<LibretroCore, String> {
    // 3DS（Citra libretro）：macOS 默认走 Vulkan（MoltenVK）——补丁版核心已随仓
    // 显式退回 GL（RETROBOX_3DS_BACKEND=opengl 等）时：Citra 的 shader 需要
    // OpenGL 4.3（GLSL 430），macOS OpenGL 上限 4.1 → 核心断言 abort，前置拦截。
    if cfg!(target_os = "macos")
        && profile.id == "3ds"
        && !retrobox_emulator::libretro::three_ds_vulkan_requested()
    {
        return Err(
            "3DS 已禁用 Vulkan 后端（RETROBOX_3DS_BACKEND=opengl）：Citra 的 shader 需要 OpenGL 4.3（GLSL 430），macOS 仅支持 OpenGL 4.1。去掉该变量即走默认 Vulkan 路径"
                .into(),
        );
    }
    let path = resolve_core_path(profile)
        .ok_or_else(|| retrobox_platform::cores::missing_core_message(profile, env::consts::OS))?;
    unsafe { LibretroCore::load(path, profile) }
}

fn bundled_bios_source_with(exe: Option<&Path>, dev_freebios: PathBuf) -> PathBuf {
    if let Some(exe_dir) = exe.and_then(|p| p.parent()) {
        let candidates = [
            Some(exe_dir.join("bios")),
            Some(exe_dir.join("assets/bios")),
            exe_dir.parent().map(|p| p.join("Resources/bios")),
            exe_dir.parent().map(|p| p.join("share/retrobox/bios")),
        ];
        for candidate in candidates.into_iter().flatten() {
            if candidate.exists() {
                return candidate;
            }
        }
    }
    dev_freebios
}

fn copy_missing_tree(source: &Path, destination: &Path) {
    let Ok(entries) = std::fs::read_dir(source) else {
        return;
    };
    let _ = std::fs::create_dir_all(destination);
    for entry in entries.flatten() {
        let from = entry.path();
        let to = destination.join(entry.file_name());
        if from.is_dir() {
            copy_missing_tree(&from, &to);
        } else if from.is_file() && !to.exists() {
            let _ = std::fs::copy(from, to);
        }
    }
}

/// 开源 BIOS 与内置核心运行资产播种：优先读取打包内置 `bios/` 目录，
/// 否则回退到开发仓 `platforms/common/freebios` / `platforms/macos/freebios`。
fn seed_bundled_bios(destination: &Path) {
    let exe = env::current_exe().ok();
    let source = bundled_bios_source_with(exe.as_deref(), dev_freebios_dir());
    copy_missing_tree(&source, destination);
}

#[cfg(test)]
mod tests {
    use super::*;
    use retrobox_platform::cores::dev_core_dir;
    use std::collections::HashMap;

    /// 防回归：dev_core_dir 必须指向同级 `RetroBoxCore/dist/<os>` 或仓内 `platforms/<os>` 目录。
    /// 二进制核心由用户构建提供，缺失时跳过加载断言。
    #[test]
    fn dev_core_dir_resolves_bundled_cores() {
        let dev = dev_core_dir();
        assert!(
            dev.parent().is_some_and(|p| {
                p.ends_with("platforms")
                    || (p.ends_with("dist")
                        && p.parent()
                            .is_some_and(|r| r.ends_with("RetroBoxCore")))
                    || std::env::var_os("RETROBOX_CORE_DIR").is_some_and(|_| p.ends_with("dist"))
            }),
            "dev_core_dir 指向错误: {}",
            dev.display()
        );
        let profile = retrobox_domain::platform::profile_for("gc").unwrap();
        if dev.join(profile.default_core_filename()).exists() {
            let resolved = resolve_core_path(profile);
            assert_eq!(
                resolved.as_deref(),
                Some(dev.join(profile.default_core_filename()).as_path()),
                "GC 核心应可经开发目录锚点解析"
            );
        }
    }

    #[test]
    fn freebios_seed_source_exists_in_dev_workspace() {
        // freebios 随仓库入库；锚点错误时播种源不存在，NDS 开发模式无法启动
        let freebios = dev_freebios_dir();
        assert!(freebios.join("bios7.bin").exists(), "freebios 锚点失效: {}", freebios.display());
    }

    #[test]
    fn default_data_dir_maps_windows_linux_macos_and_portable_mode() {
        let empty: HashMap<&str, &str> = HashMap::new();
        fn lookup<'a>(map: &'a HashMap<&'a str, &'a str>) -> impl Fn(&str) -> Option<String> + 'a {
            move |k: &str| map.get(k).map(|v| (*v).to_owned())
        }

        let win_env = HashMap::from([("LOCALAPPDATA", r"C:\Users\Alice\AppData\Local")]);
        assert_eq!(
            default_data_dir_with(None, "windows", lookup(&win_env)),
            PathBuf::from(r"C:\Users\Alice\AppData\Local").join("RetroBox")
        );

        let linux_xdg = HashMap::from([
            ("XDG_DATA_HOME", "/home/alice/.xdg-data"),
            ("HOME", "/home/alice"),
        ]);
        assert_eq!(
            default_data_dir_with(None, "linux", lookup(&linux_xdg)),
            PathBuf::from("/home/alice/.xdg-data/retrobox")
        );

        let linux_home = HashMap::from([("HOME", "/home/alice")]);
        assert_eq!(
            default_data_dir_with(None, "linux", lookup(&linux_home)),
            PathBuf::from("/home/alice/.local/share/retrobox")
        );

        let mac_home = HashMap::from([("HOME", "/Users/alice")]);
        assert_eq!(
            default_data_dir_with(None, "macos", lookup(&mac_home)),
            PathBuf::from("/Users/alice/Library/Application Support/RetroBox")
        );

        // 便携模式优先级高于系统目录
        let root = std::env::temp_dir().join(format!("retrobox-portable-{}", rand::random::<u64>()));
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join("retrobox.exe");
        std::fs::write(&exe, b"").unwrap();
        std::fs::write(root.join("portable.txt"), b"").unwrap();
        assert_eq!(
            default_data_dir_with(Some(&exe), "windows", lookup(&empty)),
            root.join("data")
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bundled_bios_seeding_copies_nested_assets_without_overwriting_existing() {
        let root = std::env::temp_dir().join(format!("retrobox-seed-{}", rand::random::<u64>()));
        let bin = root.join("bin");
        let bundled = root.join("share/retrobox/bios");
        let dest = root.join("user-bios");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::create_dir_all(bundled.join("PPSSPP/assets")).unwrap();
        std::fs::create_dir_all(&dest).unwrap();

        let exe = bin.join("retrobox");
        std::fs::write(&exe, b"").unwrap();
        std::fs::write(bundled.join("bios7.bin"), b"seed-bios7").unwrap();
        std::fs::write(bundled.join("PPSSPP/assets/ppge_atlas.zim"), b"atlas").unwrap();
        std::fs::write(dest.join("bios7.bin"), b"user-custom").unwrap();

        let chosen = bundled_bios_source_with(Some(&exe), root.join("fallback"));
        assert_eq!(chosen, bundled);
        copy_missing_tree(&chosen, &dest);

        assert_eq!(std::fs::read(dest.join("bios7.bin")).unwrap(), b"user-custom");
        assert_eq!(
            std::fs::read(dest.join("PPSSPP/assets/ppge_atlas.zim")).unwrap(),
            b"atlas"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
