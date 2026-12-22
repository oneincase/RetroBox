//! 应用上下文组装（composition root）：数据目录、BIOS、凭据、同步引擎、
//! 游戏库、元数据队列与模拟器运行时的唯一装配点。
//!
//! 平台胶水（核心/BIOS 开发目录锚点）随组装迁入本 crate：crate 位于
//! workspace 的 crates/ 下，`CARGO_MANIFEST_DIR/../../platforms/macos`
//! （向上两级到仓库根）与迁移前 prototype 侧锚点解析到同一目录；打包
//! 运行走 App Resources 分支，不依赖开发目录回退。

use retrobox_domain::platform::{resolve_core_path_in, PlatformProfile};
use retrobox_emulator::libretro::{set_system_directory, LibretroCore};
use retrobox_emulator::runtime::Runtime;
use retrobox_library::catalog::GameLibrary;
use retrobox_library::metadata::MetadataQueue;
use retrobox_platform::bios::BiosReport;
use retrobox_platform::credentials::{default_store, NativeCredentialStore};
use retrobox_sync::sync::{LocalFolderProvider, SyncEngine, SyncProvider};
use std::{
    cell::RefCell,
    env,
    path::{Path, PathBuf},
    rc::Rc,
    sync::{Arc, Mutex},
};

/// 同步引擎类型（与 prototype 应用层的 `Engine` 别名同型）。
pub type Engine = SyncEngine<Box<dyn SyncProvider + Send + Sync>>;

/// 组装完成的应用服务集合。字段与应用层一一对应，按需解构。
pub struct AppContext {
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
    pub runtime: Rc<RefCell<Runtime>>,
}

impl AppContext {
    /// 读取环境与本地配置，装配全部应用服务（无 UI 副作用）。
    pub fn assemble() -> Self {
        let root = env::var("RETROBOX_DATA_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|_| default_data_dir());
        let bios_config = root.join("bios-directory.txt");
        let bios_dir = env::var("RETROBOX_BIOS_DIR")
            .map(PathBuf::from)
            .or_else(|_| {
                std::fs::read_to_string(&bios_config)
                    .ok()
                    .map(|path| PathBuf::from(path.trim()))
                    .ok_or(())
            })
            .unwrap_or_else(|_| root.join("bios"));
        std::fs::create_dir_all(&bios_dir).expect("cannot create BIOS directory");
        seed_bundled_bios(&bios_dir);
        let _ = std::fs::write(&bios_config, bios_dir.to_string_lossy().as_bytes());
        set_system_directory(&bios_dir).expect("cannot configure BIOS directory");
        let bios_report = BiosReport::inspect(&bios_dir);
        let store = NativeCredentialStore::new(
            "com.retrobox.sync",
            env::var("RETROBOX_DEVICE_ID").unwrap_or_else(|_| root.to_string_lossy().into_owned()),
        );
        let provider: Box<dyn SyncProvider + Send + Sync> =
            Box::new(LocalFolderProvider::new(&root).expect("cannot initialize local save provider"));
        let engine = Arc::new(Mutex::new(Engine::new(provider)));
        let library = Arc::new(Mutex::new(
            GameLibrary::open(root.join("library.tsv")).expect("cannot open game library"),
        ));
        // 凭据经 CredentialStore 端口注入元数据服务（实现来自 retrobox-platform）
        let metadata_queue = MetadataQueue::from_env(root.join("cover-cache"), &default_store());
        if metadata_queue.enabled() {
            for entry in library.lock().unwrap().entries().iter().cloned() {
                metadata_queue.enqueue(entry);
            }
        }
        let runtime = Rc::new(RefCell::new(Runtime::new(load_platform_core)));
        Self { root, bios_dir, bios_config, bios_report, store, engine, library, metadata_queue, runtime }
    }
}

fn default_data_dir() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Ok(home) = env::var("HOME") {
            return PathBuf::from(home).join("Library/Application Support/RetroBox");
        }
    }
    env::current_dir()
        .unwrap_or_else(|_| PathBuf::from("."))
        .join(".retrobox-data")
}

/// 开发目录锚点：`crates/retrobox-app/../../platforms/macos`（打包运行走
/// Resources 分支）。注意必须向上两级：上一级是 crates/，不是仓库根。
fn dev_core_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../platforms/macos")
}

/// 惰性核心加载器：按平台档案解析核心路径（环境变量 → App Resources →
/// 开发仓 platforms/macos/），首次用到该平台时才加载，缺失不阻断启动。
pub fn load_platform_core(profile: &PlatformProfile) -> Result<LibretroCore, String> {
    // 3DS（Citra libretro）需要 OpenGL 硬件渲染前端；retrobox-video 仅实现
    // Vulkan hw render，核心请求 SET_HW_RENDER（OpenGL）被拒后以"拒绝 ROM"
    // 失败（2026-12-23 实测，kickoff v0.5.31）。前端补齐 GL 支持前明确提示。
    if profile.id == "3ds" {
        return Err(
            "3DS 暂不可用：Citra 核心需要 OpenGL 硬件渲染前端，当前前端仅支持 Vulkan".into(),
        );
    }
    // mupen64plus-next 同为 OpenGL 系核心（实测 core 日志
    // "libretro frontend doesn't have OpenGL support" ×3 → 加载失败），
    // 前端补齐 GL hw render 前明确提示（2026-12-23 实测，kickoff 问题清单）。
    if profile.id == "n64" {
        return Err(
            "N64 暂不可用：mupen64plus-next 核心需要 OpenGL 硬件渲染前端，当前前端仅支持 Vulkan".into(),
        );
    }
    // mupen64plus-next 同为 OpenGL 系核心（实测 core 日志
    // "libretro frontend doesn't have OpenGL support" ×3 → 加载失败），
    // 前端补齐 GL hw render 前明确提示（2026-12-23 实测，kickoff 问题清单）。
    if profile.id == "n64" {
        return Err(
            "N64 暂不可用：mupen64plus-next 核心需要 OpenGL 硬件渲染前端，当前前端仅支持 Vulkan".into(),
        );
    }
    let path = resolve_core_path_in(profile, &dev_core_dir())
        .ok_or_else(|| format!("core dylib not found: {}", profile.default_core_file))?;
    unsafe { LibretroCore::load(path, profile) }
}

/// 开源 BIOS 播种：打包 App 的 Resources/bios → 开发仓 platforms/macos/freebios
/// （cargo run 没有 Resources 目录，此前开发模式永远不播种，NDS 无法启动）。
fn seed_bundled_bios(destination: &std::path::Path) {
    let mut source = None;
    if let Ok(executable) = env::current_exe() {
        let candidate = executable
            .parent()
            .and_then(|path| path.parent())
            .map(|path| path.join("Resources/bios"));
        if let Some(candidate) = candidate {
            if candidate.exists() {
                source = Some(candidate);
            }
        }
    }
    let source = source
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../platforms/macos/freebios")
        });
    for name in ["bios7.bin", "bios9.bin", "README.txt"] {
        let from = source.join(name);
        let to = destination.join(name);
        if !to.exists() {
            let _ = std::fs::copy(from, to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 防回归：dev_core_dir 必须指向仓库根的 platforms/macos（曾错写一级
    /// `../` 解析到 crates/platforms/，所有平台核心回退全断，GC 启动报
    /// "core dylib not found"）。dylib 由用户构建提供，缺失时跳过。
    #[test]
    fn dev_core_dir_resolves_bundled_cores() {
        let dev = dev_core_dir();
        assert!(
            dev.ends_with("platforms/macos"),
            "dev_core_dir 指向错误: {}",
            dev.display()
        );
        let profile = retrobox_domain::platform::profile_for("gc").unwrap();
        if dev.join(profile.default_core_file).exists() {
            let resolved = resolve_core_path_in(profile, &dev);
            assert_eq!(
                resolved.as_deref(),
                Some(dev.join(profile.default_core_file).as_path()),
                "GC 核心应可经开发目录锚点解析"
            );
        }
    }

    #[test]
    fn n64_platform_reports_gl_frontend_gap() {
        let profile = retrobox_domain::platform::profile_for("n64").unwrap();
        let error = match load_platform_core(profile) {
            Err(error) => error,
            Ok(_) => panic!("N64 应在 GL 前端缺口检查处失败"),
        };
        assert!(error.contains("OpenGL"), "N64 错误提示应说明 GL 前端缺口: {error}");
    }

    #[test]
    fn citra_platform_reports_gl_frontend_gap() {
        let profile = retrobox_domain::platform::profile_for("3ds").unwrap();
        let error = match load_platform_core(profile) {
            Err(error) => error,
            Ok(_) => panic!("3DS 应在 GL 前端缺口检查处失败"),
        };
        assert!(error.contains("OpenGL"), "3DS 错误提示应说明 GL 前端缺口: {error}");
    }

    #[test]
    fn freebios_seed_source_exists_in_dev_workspace() {
        // freebios 随仓库入库；锚点错误时播种源不存在，NDS 开发模式无法启动
        let freebios = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../platforms/macos/freebios");
        assert!(freebios.join("bios7.bin").exists(), "freebios 锚点失效: {}", freebios.display());
    }
}
