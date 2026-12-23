//! 一次装卡一个进程。控制通道与核心自己的 stdout/stderr 分离。
//! 所有父进程请求在 UiIo 的串行工作线程上执行。
use retrobox_domain::platform as platforms;
use std::{
    io::{self, Read, Write},
    path::{Path, PathBuf},
    process::Child,
    sync::Mutex,
    time::{Duration, Instant},
};

#[cfg(unix)]
use std::os::unix::net::UnixStream as Stream;
#[cfg(not(unix))]
type Stream = std::io::Cursor<Vec<u8>>;

pub const FLAG: &str = "--retrobox-core-worker";
const FRAME: u8 = 1;
const SAVE: u8 = 2;
const LOAD: u8 = 3;
const RESET: u8 = 4;
const QUIT: u8 = 5;
const LIMIT: usize = 128 * 1024 * 1024;

fn invalid() -> io::Error {
    io::Error::other("invalid core packet")
}
fn send(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    if bytes.len() > LIMIT {
        return Err(invalid());
    }
    out.write_all(&(bytes.len() as u32).to_le_bytes())?;
    out.write_all(bytes)
}
fn number(input: &mut impl Read) -> io::Result<u32> {
    let mut b = [0; 4];
    input.read_exact(&mut b)?;
    Ok(u32::from_le_bytes(b))
}
fn receive(input: &mut impl Read, max: usize) -> io::Result<Vec<u8>> {
    let len = number(input)? as usize;
    if len > max {
        return Err(invalid());
    }
    let mut data = vec![0; len];
    input.read_exact(&mut data)?;
    Ok(data)
}

pub struct Output {
    pub image: Option<(Vec<u8>, u32, u32)>,
    pub audio: Vec<i16>,
    pub aspect: f32,
}
pub struct Remote {
    pub identity: String,
    pub rate: f64,
    pub fps: Option<f64>,
    pub supports_save_state: bool,
    channel: Mutex<Stream>,
    child: Child,
}

#[cfg(unix)]
unsafe extern "C" {
    fn _exit(status: std::ffi::c_int) -> !;
}

/// 以绕过 C/C++ `atexit` / `__cxa_finalize` 析构函数的方式立即结束 worker 进程，
/// 避免 `dlopen` 进来的 cores（如 Flycast / Citra / melonDS）在进程退出阶段死锁或崩溃。
pub fn exit_worker(status: i32) -> ! {
    #[cfg(unix)]
    unsafe {
        _exit(status);
    }
    #[cfg(not(unix))]
    std::process::exit(status);
}

/// 是否使用 `--retrobox-core-worker` 独立子进程隔离加载。
/// - `nds`（melonDS）、`dreamcast`（Flycast / parallel-dc）：卸载/重载与退出析构均不安全；
/// - `3ds`（Citra + Dynarmic + MoltenVK）：`Dynarmic::MachHandler` 会接管进程级 Mach 异常端口，
///   且未打包核心自带 `@loader_path/libMoltenVK.dylib`，放进独立子进程可彻底隔离 UI 进程。
pub fn uses_isolated_worker(platform: &str) -> bool {
    cfg!(unix) && matches!(platform, "nds" | "dreamcast" | "3ds")
}

fn dev_core_dir() -> PathBuf {
    // 开发目录锚点：本 crate 位于 workspace 的 crates/ 下，向上两级回到
    // 仓库根再进 platforms/macos（平台资源目录，阶段 E 自 prototype/macos
    // 迁入）；打包运行走上面的 Resources 分支，不依赖此回退。
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../platforms/macos")
}

/// 按子进程 `exe` 解析该核心预期加载路径旁边的 `libMoltenVK.dylib` sidecar，
/// 使子进程 `ash` 与核心 `@loader_path/libMoltenVK.dylib` 共享同一份动态库镜像。
pub fn resolve_sidecar_vulkan_library_in(
    exe: &Path,
    profile: &platforms::PlatformProfile,
    dev_dir: &Path,
) -> Option<PathBuf> {
    let core_path = if let Ok(path) = std::env::var(profile.core_env_var) {
        PathBuf::from(path)
    } else if let Some(resources) = exe
        .parent()
        .and_then(|p| p.parent())
        .map(|p| p.join("Resources").join(profile.default_core_file))
        .filter(|p| p.exists())
    {
        resources
    } else {
        dev_dir.join(profile.default_core_file)
    };
    let sidecar = core_path.parent()?.join("libMoltenVK.dylib");
    sidecar.exists().then_some(sidecar)
}

impl Remote {
    #[cfg(unix)]
    pub fn start(exe: &Path, rom: &Path, bios: &Path, platform: &str) -> io::Result<Self> {
        use std::{
            os::fd::OwnedFd,
            process::{Command, Stdio},
        };
        if platform == "3ds" && !crate::libretro::three_ds_vulkan_requested() {
            return Err(io::Error::other(
                "3DS 实验路径要求 Vulkan 后端；请移除 RETROBOX_3DS_BACKEND=opengl 后重试",
            ));
        }
        let profile = platforms::profile_for(platform).ok_or_else(invalid)?;
        let (socket, client) = Stream::pair()?;
        socket.set_read_timeout(Some(Duration::from_secs(20)))?;
        socket.set_write_timeout(Some(Duration::from_secs(10)))?;
        let mut cmd = Command::new(exe);
        cmd.arg(FLAG)
            .arg(rom)
            .arg(bios)
            .arg(platform)
            .stdin(Stdio::from(OwnedFd::from(client)));
        if cfg!(target_os = "macos") && std::env::var_os("RETROBOX_VULKAN_LIBRARY").is_none() {
            if let Some(sidecar) = resolve_sidecar_vulkan_library_in(exe, profile, &dev_core_dir()) {
                cmd.env("RETROBOX_VULKAN_LIBRARY", sidecar);
            }
        }
        let child = cmd.spawn()?;
        let mut remote = Self {
            identity: String::new(),
            rate: 0.,
            fps: None,
            supports_save_state: false,
            channel: Mutex::new(socket),
            child,
        };
        let socket = remote.channel.get_mut().unwrap();
        remote.identity = String::from_utf8(receive(socket, 4096)?).map_err(|_| invalid())?;
        remote.rate = number(socket)? as f64;
        let fps_milli = number(socket)?;
        remote.fps = (fps_milli > 0)
            .then_some(fps_milli as f64 / 1000.0)
            .filter(|fps| *fps > 1.0 && *fps < 1000.0);
        let mut can_save = [0u8; 1];
        socket.read_exact(&mut can_save)?;
        remote.supports_save_state = can_save[0] != 0;
        socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        if remote.identity.is_empty() || !(4000.0..=384000.0).contains(&remote.rate) {
            return Err(invalid());
        }
        Ok(remote)
    }
    #[cfg(not(unix))]
    pub fn start(_: &Path, _: &Path, _: &Path, _: &str) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
    fn with_transfer_timeout<T>(
        stream: &mut Stream,
        op: impl FnOnce(&mut Stream) -> io::Result<T>,
    ) -> io::Result<T> {
        let _ = stream.set_read_timeout(Some(Duration::from_secs(30)));
        let res = op(stream);
        let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
        res
    }
    pub fn save(&self) -> io::Result<Vec<u8>> {
        let mut stream = self.channel.lock().unwrap();
        let bytes = Self::with_transfer_timeout(&mut stream, |s| {
            s.write_all(&[SAVE])?;
            receive(&mut *s, LIMIT)
        })?;
        if bytes.is_empty() {
            return Err(invalid());
        }
        Ok(bytes)
    }
    pub fn restore(&self, state: Option<&[u8]>) -> io::Result<()> {
        let mut stream = self.channel.lock().unwrap();
        let result = Self::with_transfer_timeout(&mut stream, |s| {
            if let Some(data) = state {
                if data.is_empty() || data.len() > LIMIT {
                    return Err(invalid());
                }
                s.write_all(&[LOAD])?;
                send(&mut *s, data)?;
            } else {
                s.write_all(&[RESET])?;
            }
            let mut result = [0];
            s.read_exact(&mut result)?;
            Ok(result[0])
        })?;
        if result != 1 {
            return Err(invalid());
        }
        Ok(())
    }
    pub fn frame(&self, buttons: u16, point: Option<(i16, i16)>) -> io::Result<Output> {
        let mut s = self.channel.lock().unwrap();
        let mut request = [FRAME, 0, 0, point.is_some() as u8, 0, 0, 0, 0];
        request[1..3].copy_from_slice(&buttons.to_le_bytes());
        if let Some((x, y)) = point {
            request[4..6].copy_from_slice(&x.to_le_bytes());
            request[6..].copy_from_slice(&y.to_le_bytes());
        }
        s.write_all(&request)?;
        let w = number(&mut *s)?;
        let h = number(&mut *s)?;
        let image = match (w, h) {
            (0, 0) => None,
            (1..=8192, 1..=8192)
                if u64::from(w) * u64::from(h) * 4 <= 64 * 1024 * 1024 =>
            {
                let mut pixels = vec![0; (w * h * 4) as usize];
                s.read_exact(&mut pixels)?;
                Some((pixels, w, h))
            }
            _ => return Err(invalid()),
        };
        let bytes = receive(&mut *s, 1024 * 1024)?;
        if bytes.len() % 2 != 0 {
            return Err(invalid());
        }
        let mut aspect_bits = [0u8; 4];
        s.read_exact(&mut aspect_bits)?;
        let aspect = f32::from_le_bytes(aspect_bits);
        let audio = bytes
            .chunks_exact(2)
            .map(|v| i16::from_le_bytes([v[0], v[1]]))
            .collect();
        Ok(Output {
            image,
            audio,
            aspect,
        })
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        let s = match self.channel.get_mut() {
            Ok(s) => s,
            Err(poisoned) => poisoned.into_inner(),
        };
        let _ = s.write_all(&[QUIT]);
        #[cfg(unix)]
        let _ = s.shutdown(std::net::Shutdown::Both);
        let until = Instant::now() + Duration::from_millis(150);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(unix)]
pub fn worker() -> io::Result<()> {
    use std::os::fd::AsFd;
    let mut s = Stream::from(io::stdin().as_fd().try_clone_to_owned()?);
    let mut args = std::env::args_os().skip(2);
    let rom = args.next().ok_or_else(invalid)?;
    crate::libretro::set_system_directory(args.next().ok_or_else(invalid)?)
        .map_err(io::Error::other)?;
    // 一次装卡一个进程适用于任何「卸载/重载不安全」的核心（melonDS、
    // Flycast 等）；平台 id 由前端随启动参数传入。
    let platform = args.next().ok_or_else(invalid)?;
    let platform = platform.to_string_lossy().into_owned();
    let profile = platforms::profile_for(&platform).ok_or_else(invalid)?;
    if profile.id == "3ds" && !crate::libretro::three_ds_vulkan_requested() {
        return Err(io::Error::other(
            "3DS 实验路径要求 Vulkan 后端；请移除 RETROBOX_3DS_BACKEND=opengl 后重试",
        ));
    }
    let dev_core_dir = dev_core_dir();
    let path = retrobox_domain::platform::resolve_core_path_in(profile, &dev_core_dir)
        .ok_or_else(invalid)?;
    // 无论正常退出还是协议错误都不能走不安全的卸卡/析构路径。
    let mut core = std::mem::ManuallyDrop::new(
        unsafe { crate::libretro::LibretroCore::load(path, profile) }.map_err(io::Error::other)?,
    );
    unsafe { core.load_rom(rom) }.map_err(io::Error::other)?;
    if profile.id == "3ds" {
        let _ = crate::libretro::set_core_option("citra_use_hw_shaders", "disabled");
    }
    let supports_save = unsafe { core.supports_save_state() };
    let boot = if supports_save {
        unsafe { core.serialize_state() }
            .ok()
            .filter(|bytes| !bytes.is_empty())
    } else {
        None
    };
    send(&mut s, core.identity.as_bytes())?;
    let rate = core
        .av_info()
        .map(|a| a.sample_rate)
        .filter(|r| *r >= 4000.)
        .unwrap_or(profile.fallback_sample_rate);
    s.write_all(&(rate as u32).to_le_bytes())?;
    let fps_milli = core
        .av_info()
        .map(|a| a.fps)
        .filter(|fps| *fps > 1.0 && *fps < 1000.0)
        .map(|fps| (fps * 1000.0).round() as u32)
        .unwrap_or(0);
    s.write_all(&fps_milli.to_le_bytes())?;
    s.write_all(&[supports_save as u8])?;
    let _ = s.flush();
    loop {
        let mut op = [0];
        if s.read(&mut op)? == 0 {
            return Ok(());
        }
        match op[0] {
            QUIT => {
                drop(s);
                return Ok(());
            }
            SAVE => send(
                &mut s,
                &unsafe { core.serialize_state() }.unwrap_or_default(),
            )?,
            LOAD | RESET => {
                let data;
                let state = if op[0] == LOAD {
                    data = receive(&mut s, LIMIT)?;
                    Some(data.as_slice())
                } else {
                    boot.as_deref()
                };
                let ok = state.is_some_and(|b| unsafe { core.unserialize_state(b) }.is_ok());
                s.write_all(&[ok as u8])?;
            }
            FRAME => {
                let mut b = [0; 7];
                s.read_exact(&mut b)?;
                core.set_input(u16::from_le_bytes([b[0], b[1]]));
                core.set_pointer((b[2] != 0).then(|| {
                    (
                        i16::from_le_bytes([b[3], b[4]]),
                        i16::from_le_bytes([b[5], b[6]]),
                    )
                }));
                let (frame, audio) = unsafe { core.run_frame() };
                let base_aspect = core.av_info().map_or(0., |info| info.aspect_ratio);
                let aspect = frame
                    .as_ref()
                    .map(|f| {
                        if f.rotation % 2 == 1 && base_aspect > 0. {
                            1. / base_aspect
                        } else {
                            base_aspect
                        }
                    })
                    .unwrap_or(0.);
                let (rgba, w, h) = frame.as_ref().map(super::frame_to_rgba).unwrap_or_default();
                s.write_all(&w.to_le_bytes())?;
                s.write_all(&h.to_le_bytes())?;
                s.write_all(&rgba)?;
                let bytes: Vec<_> = audio
                    .samples
                    .into_iter()
                    .flat_map(i16::to_le_bytes)
                    .collect();
                send(&mut s, &bytes)?;
                s.write_all(&aspect.to_bits().to_le_bytes())?;
            }
            _ => return Err(invalid()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn isolated_worker_routing_covers_nds_dreamcast_and_3ds() {
        assert_eq!(uses_isolated_worker("nds"), cfg!(unix));
        assert_eq!(uses_isolated_worker("dreamcast"), cfg!(unix));
        assert_eq!(uses_isolated_worker("3ds"), cfg!(unix));
        assert!(!uses_isolated_worker("nes"));
        assert!(!uses_isolated_worker("psp"));
        assert!(!uses_isolated_worker("ps1"));
    }

    #[test]
    fn sidecar_vulkan_library_prefers_bundled_resources_and_dev_fallback() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root = std::env::temp_dir().join(format!("retrobox-mvk-test-{stamp}"));
        let macos = root.join("RetroBox.app/Contents/MacOS");
        let resources = root.join("RetroBox.app/Contents/Resources");
        let dev_dir = root.join("platforms/macos");
        std::fs::create_dir_all(&macos).unwrap();
        std::fs::create_dir_all(&resources).unwrap();
        std::fs::create_dir_all(&dev_dir).unwrap();

        let exe = macos.join("retrobox");
        std::fs::write(&exe, b"").unwrap();
        std::fs::write(dev_dir.join("libMoltenVK.dylib"), b"dev").unwrap();

        let three_ds = platforms::profile_for("3ds").unwrap();
        // 3DS 核心未打包在 Resources 中 -> 走 dev_dir sidecar
        assert_eq!(
            resolve_sidecar_vulkan_library_in(&exe, three_ds, &dev_dir).as_deref(),
            Some(dev_dir.join("libMoltenVK.dylib").as_path())
        );

        // 若核心及 MoltenVK 都在 Resources 下 -> 优先用 Resources 中的 sidecar
        let dc = platforms::profile_for("dreamcast").unwrap();
        std::fs::write(resources.join(dc.default_core_file), b"dc").unwrap();
        std::fs::write(resources.join("libMoltenVK.dylib"), b"res").unwrap();
        assert_eq!(
            resolve_sidecar_vulkan_library_in(&exe, dc, &dev_dir).as_deref(),
            Some(resources.join("libMoltenVK.dylib").as_path())
        );

        let _ = std::fs::remove_dir_all(&root);
    }
}
