//! 一次装卡一个进程。控制通道与核心自己的 stdout/stderr 分离。
//! 所有父进程请求在 UiIo 的串行工作线程上执行。
use retrobox_domain::platform as platforms;
use std::{
    io::{self, Read, Write},
    path::Path,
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
}
pub struct Remote {
    pub identity: String,
    pub rate: f64,
    channel: Mutex<Stream>,
    child: Child,
}

impl Remote {
    #[cfg(unix)]
    pub fn start(exe: &Path, rom: &Path, bios: &Path, platform: &str) -> io::Result<Self> {
        use std::{
            os::fd::OwnedFd,
            process::{Command, Stdio},
        };
        let (socket, client) = Stream::pair()?;
        socket.set_read_timeout(Some(Duration::from_secs(10)))?;
        socket.set_write_timeout(Some(Duration::from_secs(10)))?;
        let child = Command::new(exe)
            .arg(FLAG)
            .arg(rom)
            .arg(bios)
            .arg(platform)
            .stdin(Stdio::from(OwnedFd::from(client)))
            .spawn()?;
        let mut remote = Self {
            identity: String::new(),
            rate: 0.,
            channel: Mutex::new(socket),
            child,
        };
        let socket = remote.channel.get_mut().unwrap();
        remote.identity = String::from_utf8(receive(socket, 4096)?).map_err(|_| invalid())?;
        remote.rate = number(socket)? as f64;
        if remote.identity.is_empty() || !(4000.0..=384000.0).contains(&remote.rate) {
            return Err(invalid());
        }
        Ok(remote)
    }
    #[cfg(not(unix))]
    pub fn start(_: &Path, _: &Path, _: &Path) -> io::Result<Self> {
        Err(io::ErrorKind::Unsupported.into())
    }
    pub fn save(&self) -> io::Result<Vec<u8>> {
        let mut stream = self.channel.lock().unwrap();
        stream.write_all(&[SAVE])?;
        let bytes = receive(&mut *stream, LIMIT)?;
        if bytes.is_empty() {
            return Err(invalid());
        }
        Ok(bytes)
    }
    pub fn restore(&self, state: Option<&[u8]>) -> io::Result<()> {
        let mut stream = self.channel.lock().unwrap();
        if let Some(data) = state {
            if data.is_empty() || data.len() > LIMIT {
                return Err(invalid());
            }
            stream.write_all(&[LOAD])?;
            send(&mut *stream, data)?;
        } else {
            stream.write_all(&[RESET])?;
        }
        let mut result = [0];
        stream.read_exact(&mut result)?;
        if result[0] != 1 {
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
            (1..=4096, 1..=4096) => {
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
        let audio = bytes
            .chunks_exact(2)
            .map(|v| i16::from_le_bytes([v[0], v[1]]))
            .collect();
        Ok(Output { image, audio })
    }
}

impl Drop for Remote {
    fn drop(&mut self) {
        if let Ok(s) = self.channel.get_mut() {
            let _ = s.write_all(&[QUIT]);
        }
        let until = Instant::now() + Duration::from_millis(500);
        while Instant::now() < until {
            if let Ok(Some(_)) = self.child.try_wait() {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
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
    // 开发目录锚点：本 crate 位于 workspace 的 crates/ 下，向上两级回到
    // 仓库根再进 platforms/macos（平台资源目录，阶段 E 自 prototype/macos
    // 迁入）；打包运行走上面的 Resources 分支，不依赖此回退。
    let dev_core_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../platforms/macos");
    let path = retrobox_domain::platform::resolve_core_path_in(profile, &dev_core_dir)
        .ok_or_else(invalid)?;
    // 无论正常退出还是协议错误都不能走不安全的卸卡/析构路径。
    let mut core = std::mem::ManuallyDrop::new(
        unsafe { crate::libretro::LibretroCore::load(path, profile) }.map_err(io::Error::other)?,
    );
    unsafe { core.load_rom(rom) }.map_err(io::Error::other)?;
    let boot = unsafe { core.serialize_state() }.ok();
    send(&mut s, core.identity.as_bytes())?;
    let rate = core
        .av_info()
        .map(|a| a.sample_rate)
        .filter(|r| *r >= 4000.)
        .unwrap_or(profile.fallback_sample_rate);
    s.write_all(&(rate as u32).to_le_bytes())?;
    loop {
        let mut op = [0];
        if s.read(&mut op)? == 0 {
            return Ok(());
        }
        match op[0] {
            QUIT => return Ok(()),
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
            }
            _ => return Err(invalid()),
        }
    }
}
