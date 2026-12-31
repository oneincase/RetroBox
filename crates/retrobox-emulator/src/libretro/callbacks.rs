//! Libretro 前端全局回调（视频刷新、音频采样、输入轮询、硬件渲染状态与异常标记）。

use super::context::session;
use super::ffi::{
    AvInfo, ControllerInput, CoreControllerType, CoreInputDescriptor, CoreMessage, GameGeometry,
    HwFrame, PixelFormat, PointerInput, SensorState, SystemAvInfo, VideoFrame, DEVICE_ANALOG,
    DEVICE_ID_JOYPAD_MASK, DEVICE_JOYPAD, DEVICE_MOUSE, DEVICE_POINTER, MAX_CONTROLLER_PORTS,
    PIXEL_RGB565, RETRO_DEVICE_ID_ANALOG_BUTTON, RETRO_DEVICE_ID_ANALOG_LEFT,
    RETRO_DEVICE_ID_ANALOG_RIGHT, RETRO_DEVICE_ID_ANALOG_X, RETRO_DEVICE_ID_ANALOG_Y,
    RETRO_HW_CONTEXT_METAL, RETRO_HW_CONTEXT_OPENGL, RETRO_HW_CONTEXT_OPENGLES2,
    RETRO_HW_CONTEXT_OPENGLES3, RETRO_HW_CONTEXT_OPENGLES_VERSION, RETRO_HW_CONTEXT_OPENGL_CORE, RETRO_LOG_ERROR, RETRO_LOG_WARN,
    RETRO_RUMBLE_STRONG, RETRO_RUMBLE_WEAK,
};
use std::ffi::{c_char, c_void, CString};
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Mutex;

/// Reset cached per-port rumble motor strengths `(strong, weak)` to `(0, 0)`.
pub fn reset_rumble() {
    session().reset_rumble();
}

static WARMUP_PROGRESS_HOOK: Mutex<Option<Box<dyn Fn(u32, u32, u32) + Send + Sync>>> =
    Mutex::new(None);

/// 注册全局热身阶段回调（如 Cemu 着色器预编译进度，供无子进程的移动端会话更新 UI）。
pub fn set_warmup_progress_hook(cb: Option<Box<dyn Fn(u32, u32, u32) + Send + Sync>>) {
    if let Ok(mut guard) = WARMUP_PROGRESS_HOOK.lock() {
        *guard = cb;
    }
}

pub(crate) fn report_warmup(stage: u32, done: u32, total: u32) {
    if let Ok(guard) = WARMUP_PROGRESS_HOOK.lock() {
        if let Some(cb) = guard.as_ref() {
            cb(stage, done, total);
        }
    }
}

/// Latest port-0 rumble motor strengths `(strong, weak)` reported by the core.
pub fn rumble_state() -> (u16, u16) {
    let packed = session().port_rumble[0].load(Ordering::Relaxed);
    ((packed >> 16) as u16, packed as u16)
}

/// 全 4 个玩家端口的最新震动强度 `(strong, weak)`。
pub fn port_rumble_states() -> [(u16, u16); MAX_CONTROLLER_PORTS] {
    std::array::from_fn(|i| {
        let packed = session().port_rumble[i].load(Ordering::Relaxed);
        ((packed >> 16) as u16, packed as u16)
    })
}

#[inline]
fn update_rumble_bits(slot: &std::sync::atomic::AtomicU32, keep_mask: u32, shift: u32, strength: u16) {
    let mut cur = slot.load(Ordering::Relaxed);
    loop {
        let next = (cur & keep_mask) | (u32::from(strength) << shift);
        match slot.compare_exchange_weak(cur, next, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => break,
            Err(prev) => cur = prev,
        }
    }
}

pub(super) unsafe extern "C" fn set_rumble_state(
    port: u32,
    effect: u32,
    strength: u16,
) -> bool {
    let Some(slot) = session().port_rumble.get(port as usize) else {
        return false;
    };
    match effect {
        RETRO_RUMBLE_STRONG => {
            update_rumble_bits(slot, 0x0000_FFFF, 16, strength);
            true
        }
        RETRO_RUMBLE_WEAK => {
            update_rumble_bits(slot, 0xFFFF_0000, 0, strength);
            true
        }
        _ => false,
    }
}

pub fn captured_input_descriptors() -> Vec<CoreInputDescriptor> {
    session().input_descriptors.lock().unwrap().clone()
}

pub fn captured_controller_info() -> [Vec<CoreControllerType>; MAX_CONTROLLER_PORTS] {
    session().controller_info.lock().unwrap().clone()
}

/// 当前核心是否已因 C++ 异常（如 Vulkan device lost）失效。
pub fn core_lost() -> bool {
    session().core_lost.load(Ordering::Relaxed)
}

/// C 日志垫片（log_shim.c）把每条核心日志文本交过来：Citra 的 VulkanWorker
/// 线程 device lost 被补丁 catch 后只打 critical 日志（不经过 retro_run 的
/// 异常守卫 — 它在 worker 线程抛，守卫抓不到），这里据此置 CORE_LOST。
#[no_mangle]
pub extern "C" fn retrobox_note_core_log(level: u32, text: *const c_char) {
    if text.is_null() {
        return;
    }
    let Ok(message) = (unsafe { std::ffi::CStr::from_ptr(text) }).to_str() else {
        return;
    };
    let lower = message.to_ascii_lowercase();
    if lower.contains("device lost")
        || lower.contains("devicelost")
        || lower.contains("vulkanworker exception")
    {
        session().core_lost.store(true, Ordering::Relaxed);
    }
    if level >= RETRO_LOG_ERROR {
        record_core_message(level, message.to_owned());
    }
}

#[derive(Default, Debug)]
pub(super) struct CallbackState {
    pub(super) frame: Option<VideoFrame>,
    /// 复用软件帧原始像素暂存缓冲，避免每帧 video_refresh 重复分配释放 Vec<u8>。
    pub(super) sw_scratch: Vec<u8>,
    /// 最近一次 SW 帧元信息 `(width, height, pitch, format, rotation)`（供零拷贝直写 SHM 与 dupe 复用）。
    pub(super) sw_pending: Option<(u32, u32, usize, PixelFormat, u32)>,
    pub(super) last_sw_meta: Option<(u32, u32, usize, PixelFormat, u32)>,
    /// 最近一次已转换的软件渲染帧 `(pixels, width, height)`（供 dupe/去重 O(1) Arc 复用）。
    pub(super) last_sw_rgba: Option<(std::sync::Arc<Vec<u8>>, u32, u32)>,
    pub(super) audio_samples: Vec<i16>,
    psp_audio: super::psp_audio::PspAudio,
    pub(super) ports: [ControllerInput; MAX_CONTROLLER_PORTS],
    /// Wii U 的十字键有独立用途，禁止将其复制到居中的左摇杆。
    independent_dpad: bool,
    pub(super) pointer: Option<PointerInput>,
    pub(super) frame_dims: (u32, u32),
    pub(super) mouse_pos: (i32, i32),
    pub(super) mouse_delta: (i32, i32),
    pub(super) hw_frame: Option<HwFrame>,
    /// 最近一次 HW 帧回读的 RGBA（仅进程内 run_frame dupe 复用，使用 Arc 避免正常帧拷贝）。
    pub(super) last_hw_rgba: Option<(std::sync::Arc<Vec<u8>>, u32, u32)>,
    /// 进程内 Vulkan 回读复用缓冲池，避免每帧 1280×720 分配引发 Android bionic scudo mmap/零页缺页开销。
    pub(super) hw_buf_pool: Vec<std::sync::Arc<Vec<u8>>>,
    /// 最近一次 HW 帧尺寸与旋转元信息 `(width, height, rotation)`（worker 进程 dupe 零拷贝复用）。
    pub(super) last_hw_meta: Option<(u32, u32, u32)>,
    /// 最近一次 macOS Metal `IOSurface` 零拷贝帧 ID（dupe 帧复用）。
    pub(super) last_hw_iosurface: Option<(u32, u32, u32)>,
    /// 最近一次 Android Vulkan AHardwareBuffer 零拷贝句柄与租约（dupe 帧复用）。
    pub(super) last_hw_ahb: Option<(
        usize,
        std::sync::Arc<retrobox_video::enhance::NativeSurfaceLease>,
        u32,
        u32,
    )>,
    /// 软件渲染核心经 GET_CAN_DUPE 发送 `NULL` 时标记重复上一帧。
    pub(super) sw_duped: bool,
}

impl CallbackState {
    pub(super) fn take_audio(&mut self, profile: &str) -> Vec<i16> {
        let mut samples = std::mem::take(&mut self.audio_samples);
        if profile == "psp" {
            self.psp_audio.process(&mut samples);
        }
        samples
    }

    pub(super) fn clear_audio(&mut self) {
        self.audio_samples.clear();
        self.psp_audio = Default::default();
    }


    // sw_scratch 在下一次有效软件帧回调前保留原始像素，重复帧只需重新读取。
    pub(super) fn software_frame(&self) -> Option<VideoFrame> {
        let (width, height, pitch, format, rotation) = self.last_sw_meta?;
        Some(VideoFrame {
            width,
            height,
            pitch,
            format,
            rotation,
            pixels: self.sw_scratch.clone(),
            io_surface_id: 0,
        })
    }

    pub(super) fn set_ports(
        &mut self,
        profile: &str,
        ports: &[ControllerInput; MAX_CONTROLLER_PORTS],
    ) {
        self.independent_dpad = profile == "wiiu";
        self.ports = *ports;
    }
}

/// 将屏幕显示坐标逆旋转回核心原始帧坐标系（匹配 SET_ROTATION 的逆时针旋转角度）。
fn inverse_rotate_pointer(p: PointerInput, rotation: u32) -> PointerInput {
    let (x, y) = match rotation & 3 {
        0 => (p.x, p.y),
        1 => (p.y.saturating_neg(), p.x),
        2 => (p.x.saturating_neg(), p.y.saturating_neg()),
        3 => (p.y, p.x.saturating_neg()),
        _ => (p.x, p.y),
    };
    PointerInput {
        x,
        y,
        pressed: p.pressed,
    }
}

/// 更新绝对指针与相对鼠标累计位移：Ruffle/FreeJ2ME Mouse 等仅读取 RETRO_DEVICE_MOUSE
/// 增量的核心借此可将绝对点击/悬停坐标精确映射到对应像素位置。
pub(super) fn apply_pointer_state(point: Option<PointerInput>) {
    let rot = *session().rotation.lock().unwrap();
    let rotated = point.map(|p| inverse_rotate_pointer(p, rot));
    let mut state = callbacks().lock().unwrap();
    state.pointer = rotated;
    let (w, h) = state.frame_dims;
    if let (Some(ptr), true) = (rotated, w > 0 && h > 0) {
        let nx = ((f32::from(ptr.x) + 32767.0) / 65534.0).clamp(0.0, 1.0);
        let ny = ((f32::from(ptr.y) + 32767.0) / 65534.0).clamp(0.0, 1.0);
        let tx = (nx * w.saturating_sub(1) as f32).round() as i32;
        let ty = (ny * h.saturating_sub(1) as f32).round() as i32;
        state.mouse_delta.0 = state.mouse_delta.0.saturating_add(tx - state.mouse_pos.0);
        state.mouse_delta.1 = state.mouse_delta.1.saturating_add(ty - state.mouse_pos.1);
        state.mouse_pos = (tx, ty);
    }
}

/// `RETRO_HW_FRAME_BUFFER_VALID` == (void*)-1。
fn hw_frame_buffer_valid(data: *const c_void) -> bool {
    data == retrobox_video::vulkan_context::RETRO_HW_FRAME_BUFFER_VALID
}

/// 当前已注册的多碟光盘状态（当前盘序号, 总盘数）；非多碟或未注册时为 None。
pub fn disc_status() -> Option<(u32, u32)> {
    let dc = (*session().disk_control.lock().ok()?)?;
    let get_num = dc.get_num_images?;
    let get_idx = dc.get_image_index?;
    let num = unsafe { get_num() };
    if num <= 1 {
        return None;
    }
    let idx = unsafe { get_idx() };
    Some((idx.min(num.saturating_sub(1)), num))
}

/// 切换多碟光盘镜像索引（自动弹出托盘 -> 换碟 -> 关托盘）。
pub fn set_disc_index(index: u32) -> Result<(), String> {
    let dc = (*session().disk_control.lock().unwrap())
        .ok_or_else(|| "当前核心未注册换碟接口".to_owned())?;
    let (Some(set_eject), Some(get_eject), Some(set_idx), Some(get_num)) = (
        dc.set_eject_state,
        dc.get_eject_state,
        dc.set_image_index,
        dc.get_num_images,
    ) else {
        return Err("换碟接口不完整".to_owned());
    };
    let num = unsafe { get_num() };
    if index >= num {
        return Err("目标光盘索引越界".to_owned());
    }
    unsafe {
        if !get_eject() && !set_eject(true) {
            return Err("无法打开虚拟光驱托盘".to_owned());
        }
        if !set_idx(index) {
            let _ = set_eject(false);
            return Err("切换光盘镜像失败".to_owned());
        }
        let _ = set_eject(false);
    }
    Ok(())
}

pub(super) fn callbacks() -> &'static Mutex<CallbackState> {
    &session().callbacks
}

/// Sets the Libretro system directory used for BIOS and firmware lookup.
/// The CString is kept alive for the lifetime of the process because cores may
/// retain the pointer returned by the environment callback.
pub fn set_system_directory(path: impl Into<PathBuf>) -> Result<(), String> {
    let path = path.into();
    let value = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| "BIOS directory contains NUL".to_owned())?;
    *session()
        .system_directory
        .lock()
        .map_err(|_| "system directory lock poisoned".to_owned())? = value;
    Ok(())
}

/// Returns the configured Libretro system directory as a Rust `PathBuf`, if set.
pub(super) fn system_directory_path() -> Option<PathBuf> {
    let guard = session().system_directory.lock().ok()?;
    let raw = guard.to_str().ok()?;
    if raw.is_empty() || raw == "." {
        None
    } else {
        Some(PathBuf::from(raw))
    }
}

/// Returns the C-string pointer for the configured Libretro system/assets directory.
pub(super) fn system_directory_ptr() -> *const c_char {
    let s = session();
    let guard = s.system_directory.lock().unwrap();
    s.pin_cstr(guard.as_c_str())
}

/// Sets the isolated Libretro save directory (`RETRO_ENVIRONMENT_GET_SAVE_DIRECTORY`).
/// Used by multi-file core directories such as Wii U `mlc01/` and PSV `ux0/savedata` so they
/// remain strictly separate from `bios_dir`.
pub fn set_save_directory(path: impl Into<PathBuf>) -> Result<(), String> {
    let path = path.into();
    let value = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| "save directory contains NUL".to_owned())?;
    let s = session();
    *s.save_directory
        .lock()
        .map_err(|_| "save directory lock poisoned".to_owned())? = value;
    s.save_directory_set.store(true, Ordering::Release);
    Ok(())
}

/// Returns the active save directory path (falls back to system directory when not explicitly set).
pub fn save_directory() -> PathBuf {
    let s = session();
    if s.save_directory_set.load(Ordering::Acquire) {
        if let Ok(guard) = s.save_directory.lock() {
            return PathBuf::from(guard.to_string_lossy().as_ref());
        }
    }
    PathBuf::from(
        s.system_directory
            .lock()
            .unwrap()
            .to_string_lossy()
            .as_ref(),
    )
}

pub(super) fn save_directory_ptr() -> *const c_char {
    let s = session();
    if s.save_directory_set.load(Ordering::Acquire) {
        let guard = s.save_directory.lock().unwrap();
        return s.pin_cstr(guard.as_c_str());
    }
    system_directory_ptr()
}

pub fn core_shutdown_requested() -> bool {
    session().shutdown_requested.load(Ordering::Acquire)
}

pub fn hw_shared_context_requested() -> bool {
    session().hw_shared_context.load(Ordering::Acquire)
}

pub(super) fn clear_session_env_state() {
    session().clear_session_env_state();
}

fn compute_aspect(base_width: u32, base_height: u32, aspect_ratio: f32) -> f32 {
    if aspect_ratio > 0.0 {
        aspect_ratio
    } else if base_height > 0 {
        base_width as f32 / base_height as f32
    } else {
        0.0
    }
}

pub(super) fn normalize_profile_fps(profile_id: &str, fps: f64) -> f64 {
    if matches!(profile_id, "gc" | "wii") && fps > 75.0 && fps <= 150.0 {
        // Dolphin 部分 NTSC 游戏在启动早期经 SET_SYSTEM_AV_INFO 报告 119.88 Hz（场频），
        // 若直接采用会导致前端 2× 抽帧/音频快放；规范化回 59.94 FPS（100% 原速）。
        fps * 0.5
    } else {
        fps
    }
}

pub(super) fn seed_initial_av_info(info: AvInfo) {
    let profile_id = session().current_profile.lock().unwrap().clone();
    let normalized_fps = normalize_profile_fps(&profile_id, info.fps);
    let mut live = session().live_av_info.lock().unwrap();
    let prev = *live;
    let merged = match prev {
        // 如果 load_game 期间已经经 SET_GEOMETRY 更新了分辨率/长宽比，保留新几何尺寸而补全时机参数。
        Some(existing) if existing.base_width > 0 && existing.base_height > 0 => AvInfo {
            base_width: existing.base_width,
            base_height: existing.base_height,
            aspect_ratio: compute_aspect(
                existing.base_width,
                existing.base_height,
                existing.aspect_ratio,
            ),
            fps: if normalized_fps > 1.0 {
                normalized_fps
            } else {
                existing.fps
            },
            sample_rate: if info.sample_rate >= 4000.0 {
                info.sample_rate
            } else {
                existing.sample_rate
            },
        },
        _ => AvInfo {
            fps: normalized_fps,
            ..info
        },
    };
    *live = Some(merged);
}

pub fn live_av_info() -> Option<AvInfo> {
    *session().live_av_info.lock().unwrap()
}

pub(super) fn apply_geometry_update(geom: GameGeometry) {
    let aspect = compute_aspect(geom.base_width, geom.base_height, geom.aspect_ratio);
    {
        let mut live = session().live_av_info.lock().unwrap();
        let (fps, sample_rate) = live
            .map(|prev| (prev.fps, prev.sample_rate))
            .unwrap_or((60.0, 48000.0));
        *live = Some(AvInfo {
            base_width: geom.base_width,
            base_height: geom.base_height,
            aspect_ratio: aspect,
            fps,
            sample_rate,
        });
    }
    if geom.base_width > 0 && geom.base_height > 0 {
        if let Ok(mut st) = callbacks().lock() {
            st.frame_dims = (geom.base_width, geom.base_height);
        }
        if hw_render_is_gl() && retrobox_video::gl_frontend::frontend_ready() {
            let (depth, stencil) = hw_render_callback()
                .map(|cb| (cb.depth, cb.stencil))
                .unwrap_or((false, false));
            retrobox_video::gl_frontend::request_fbo_size(
                geom.base_width,
                geom.base_height,
                depth,
                stencil,
            );
        }
    }
}

pub(super) fn apply_system_av_info_update(info: SystemAvInfo) {
    let profile_id = session().current_profile.lock().unwrap().clone();
    let normalized_fps = normalize_profile_fps(&profile_id, info.fps);
    let aspect = compute_aspect(info.base_width, info.base_height, info.aspect_ratio);
    {
        let mut live = session().live_av_info.lock().unwrap();
        *live = Some(AvInfo {
            base_width: info.base_width,
            base_height: info.base_height,
            aspect_ratio: aspect,
            fps: normalized_fps,
            sample_rate: info.sample_rate,
        });
    }
    if info.base_width > 0 && info.base_height > 0 {
        if let Ok(mut st) = callbacks().lock() {
            st.frame_dims = (info.base_width, info.base_height);
        }
        if hw_render_is_gl() && retrobox_video::gl_frontend::frontend_ready() {
            let (depth, stencil) = hw_render_callback()
                .map(|cb| (cb.depth, cb.stencil))
                .unwrap_or((false, false));
            retrobox_video::gl_frontend::request_fbo_size(
                info.base_width,
                info.base_height,
                depth,
                stencil,
            );
        }
    }
}

// Both pinned arcade cores can overwrite the useful filename with a generic
// failure before retro_load_game returns. Collect only names on the loader thread.
thread_local! {
    static ARCADE_MISSING: std::cell::RefCell<Option<Vec<String>>> = const { std::cell::RefCell::new(None) };
}

pub fn capture_arcade_load<T>(load: impl FnOnce() -> T) -> (T, Vec<String>) {
    ARCADE_MISSING.with(|v| v.replace(Some(Vec::new())));
    let result = load();
    (result, ARCADE_MISSING.with(|v| v.take().unwrap_or_default()))
}

fn missing_arcade_file(text: &str) -> Option<&str> {
    let name = if let Some(msg) = text.strip_prefix("[MAME 2003+] ") {
        msg.strip_suffix("NOT FOUND")?.trim()
    } else {
        let msg = text.strip_prefix("[FBNeo] ROM at index ")?.strip_suffix(" is required")?;
        msg.split_once(" with name ")?.1.split_once(" and CRC ")?.0
    };
    (!name.is_empty() && name.len() <= 100 && !name.contains("..")
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b" ._-()".contains(&b))).then_some(name)
}

pub(super) fn record_core_message(level: u32, text: String) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    if level >= RETRO_LOG_ERROR {
        ARCADE_MISSING.with(|slot| {
            if let Some(names) = slot.borrow_mut().as_mut() {
                if let Some(name) = missing_arcade_file(trimmed) {
                    if names.len() < 6 && !names.iter().any(|s| s == name) {
                        names.push(name.to_owned());
                    }
                }
            }
        });
    }
    if level >= RETRO_LOG_WARN {
        eprintln!("[core-msg level={level}] {trimmed}");
    }
    *session().last_core_message.lock().unwrap() = Some(CoreMessage {
        level,
        text: trimmed.to_owned(),
    });
}

pub fn take_core_message() -> Option<CoreMessage> {
    session().last_core_message.lock().unwrap().take()
}

pub(super) fn peek_core_error_message() -> Option<String> {
    session()
        .last_core_message
        .lock()
        .unwrap()
        .as_ref()
        .filter(|m| m.level >= RETRO_LOG_ERROR || core_shutdown_requested())
        .map(|m| m.text.clone())
}

pub(super) unsafe extern "C" fn set_sensor_state(
    port: u32,
    action: u32,
    _rate: u32,
) -> bool {
    let Some(slot) = session().sensor_enabled.get(port as usize) else {
        return false;
    };
    match action {
        0 => {
            slot.fetch_or(1 << 0, Ordering::Relaxed); // ACCEL enable
            true
        }
        1 => {
            slot.fetch_and(!(1 << 0), Ordering::Relaxed); // ACCEL disable
            true
        }
        2 => {
            slot.fetch_or(1 << 1, Ordering::Relaxed); // GYRO enable
            true
        }
        3 => {
            slot.fetch_and(!(1 << 1), Ordering::Relaxed); // GYRO disable
            true
        }
        4 => {
            slot.fetch_or(1 << 2, Ordering::Relaxed); // ILLUMINANCE enable
            true
        }
        5 => {
            slot.fetch_and(!(1 << 2), Ordering::Relaxed); // ILLUMINANCE disable
            true
        }
        _ => false,
    }
}

pub(super) unsafe extern "C" fn get_sensor_input(port: u32, id: u32) -> f32 {
    let idx = port as usize;
    if idx >= MAX_CONTROLLER_PORTS {
        return 0.0;
    }
    if id == 6 {
        return 0.5;
    }
    if (id as usize) < 6 {
        return session()
            .sensor_values
            .lock()
            .map(|vals| vals[idx][id as usize])
            .unwrap_or(0.0);
    }
    0.0
}

pub fn sensor_active_mask() -> u8 {
    let mut mask = 0u8;
    for (i, slot) in session().sensor_enabled.iter().enumerate() {
        if slot.load(Ordering::Relaxed) != 0 {
            mask |= 1u8 << i;
        }
    }
    mask
}

pub fn apply_sensor_states(sensors: &[SensorState; MAX_CONTROLLER_PORTS]) {
    if let Ok(mut guard) = session().sensor_values.lock() {
        *guard = *sensors;
    }
}

/// 把桌面键盘事件派发给核心注册的键盘回调（RETRO_ENVIRONMENT_SET_KEYBOARD_CALLBACK）。
/// ruffle 的 Flash Key 事件只走这个回调（不走 joypad input_state），不派发则
/// 游戏有画面但按键无反应。未注册回调（多数核心）时是 no-op。
pub fn map_key_to_retrok(key: &str) -> Option<(u32, u32, u16)> {
    // RETROK_*（与 SDL / libretro.h keycode 一致）
    const RETROK_BACKSPACE: u32 = 8;
    const RETROK_TAB: u32 = 9;
    const RETROK_RETURN: u32 = 13;
    const RETROK_ESCAPE: u32 = 27;
    const RETROK_SPACE: u32 = 32;
    const RETROK_DELETE: u32 = 127;
    const RETROK_UP: u32 = 273;
    const RETROK_DOWN: u32 = 274;
    const RETROK_RIGHT: u32 = 275;
    const RETROK_LEFT: u32 = 276;
    const RETROK_INSERT: u32 = 277;
    const RETROK_HOME: u32 = 278;
    const RETROK_END: u32 = 279;
    const RETROK_PAGEUP: u32 = 280;
    const RETROK_PAGEDOWN: u32 = 281;
    const RETROK_F1: u32 = 282;
    const RETROK_F2: u32 = 283;
    const RETROK_F3: u32 = 284;
    const RETROK_F4: u32 = 285;
    const RETROK_F5: u32 = 286;
    const RETROK_F6: u32 = 287;
    const RETROK_F7: u32 = 288;
    const RETROK_F8: u32 = 289;
    const RETROK_F9: u32 = 290;
    const RETROK_F10: u32 = 291;
    const RETROK_F11: u32 = 292;
    const RETROK_F12: u32 = 293;
    const RETROK_CAPSLOCK: u32 = 301;
    const RETROK_RSHIFT: u32 = 303;
    const RETROK_LSHIFT: u32 = 304;
    const RETROK_RCTRL: u32 = 305;
    const RETROK_LCTRL: u32 = 306;
    const RETROK_RALT: u32 = 307;
    const RETROK_LALT: u32 = 308;
    const RETROKMOD_SHIFT: u16 = 0x0001;

    let lower = key.to_ascii_lowercase();
    let mapped = match lower.as_str() {
        "up" => (RETROK_UP, 0, 0),
        "down" => (RETROK_DOWN, 0, 0),
        "left" => (RETROK_LEFT, 0, 0),
        "right" => (RETROK_RIGHT, 0, 0),
        "enter" | "return" => (RETROK_RETURN, b'\n' as u32, 0),
        "backspace" => (RETROK_BACKSPACE, 0, 0),
        "tab" => (RETROK_TAB, b'\t' as u32, 0),
        "escape" | "esc" => (RETROK_ESCAPE, 0, 0),
        "space" | " " => (RETROK_SPACE, RETROK_SPACE, 0),
        "delete" | "del" => (RETROK_DELETE, 0, 0),
        "insert" => (RETROK_INSERT, 0, 0),
        "home" => (RETROK_HOME, 0, 0),
        "end" => (RETROK_END, 0, 0),
        "pageup" => (RETROK_PAGEUP, 0, 0),
        "pagedown" => (RETROK_PAGEDOWN, 0, 0),
        "capslock" => (RETROK_CAPSLOCK, 0, 0),
        "shift" | "lshift" => (RETROK_LSHIFT, 0, RETROKMOD_SHIFT),
        "rshift" => (RETROK_RSHIFT, 0, RETROKMOD_SHIFT),
        "ctrl" | "control" | "lctrl" => (RETROK_LCTRL, 0, 0),
        "rctrl" => (RETROK_RCTRL, 0, 0),
        "alt" | "lalt" => (RETROK_LALT, 0, 0),
        "ralt" | "altgr" => (RETROK_RALT, 0, 0),
        "f1" => (RETROK_F1, 0, 0),
        "f2" => (RETROK_F2, 0, 0),
        "f3" => (RETROK_F3, 0, 0),
        "f4" => (RETROK_F4, 0, 0),
        "f5" => (RETROK_F5, 0, 0),
        "f6" => (RETROK_F6, 0, 0),
        "f7" => (RETROK_F7, 0, 0),
        "f8" => (RETROK_F8, 0, 0),
        "f9" => (RETROK_F9, 0, 0),
        "f10" => (RETROK_F10, 0, 0),
        "f11" => (RETROK_F11, 0, 0),
        "f12" => (RETROK_F12, 0, 0),
        other if other.len() == 1 => {
            let orig = key.as_bytes()[0];
            let low = other.as_bytes()[0];
            let mods = if orig.is_ascii_uppercase() {
                RETROKMOD_SHIFT
            } else {
                0
            };
            (low as u32, orig as u32, mods)
        }
        _ => return None,
    };
    Some(mapped)
}

pub fn send_keyboard_event(down: bool, key: &str) {
    let Some((code, character, mods)) = map_key_to_retrok(key) else {
        return;
    };
    let cb = *session().keyboard_callback.lock().unwrap();
    if let Some(f) = cb {
        unsafe { f(down, code, character, mods) };
    }
}

/// 当前 hw render 请求是否为 OpenGL 系（前端以 gl_frontend 应答）。
pub fn hw_render_is_gl() -> bool {
    matches!(
        hw_render_callback().map(|cb| cb.context_type),
        Some(
            RETRO_HW_CONTEXT_OPENGL
                | RETRO_HW_CONTEXT_OPENGLES2
                | RETRO_HW_CONTEXT_OPENGLES3
                | RETRO_HW_CONTEXT_OPENGLES_VERSION
                | RETRO_HW_CONTEXT_OPENGL_CORE
        )
    )
}

/// 当前 hw render 请求是否为 macOS Metal `IOSurface`（前端以 `metal_frontend` 应答）。
pub fn hw_render_is_metal() -> bool {
    matches!(
        hw_render_callback().map(|cb| cb.context_type),
        Some(t) if t == RETRO_HW_CONTEXT_METAL
    )
}

/// 当前核心是否请求了硬件渲染（Vulkan 与 OpenGL 系核心共用）。
pub fn hw_render_requested() -> bool {
    session()
        .hw_render
        .lock()
        .map(|state| state.as_ref().is_some())
        .unwrap_or(false)
}

/// 取核心注册的 context 回调（context_reset / context_destroy）。
pub fn hw_render_callback() -> Option<retrobox_video::vulkan_context::RetroHwRenderCallback> {
    session().hw_render.lock().ok().and_then(|state| *state)
}

/// 核心的 negotiation 接口（若提供）。
pub fn hw_render_negotiation(
) -> Option<retrobox_video::vulkan_context::RetroHwRenderContextNegotiationInterfaceVulkan> {
    session()
        .hw_negotiation
        .lock()
        .ok()
        .and_then(|state| *state)
}

/// 清除 hw render 请求状态（核心卸载 / 回退软件渲染时调用）。
pub fn clear_hw_render() {
    session().clear_hw_render();
}

pub(super) unsafe extern "C" fn video_refresh(
    data: *const c_void,
    width: u32,
    height: u32,
    pitch: usize,
) {
    // 硬件渲染（Vulkan）：核心传 RETRO_HW_FRAME_BUFFER_VALID 表示「使用最近
    // 一次 set_image 交付的 image」；NULL 表示帧复制（dupe）。两者都不能被
    // 当作软件像素缓冲解引用。
    if hw_frame_buffer_valid(data) {
        let mut st = callbacks().lock().unwrap();
        if width > 0 && height > 0 {
            st.frame_dims = (width, height);
        }
        st.hw_frame = Some(HwFrame {
            width,
            height,
            duped: false,
        });
        return;
    }
    if data.is_null() {
        // dupe：重复上一帧（HW 核心走 last_hw_rgba，SW 核心复用 sw_scratch）。
        let mut st = callbacks().lock().unwrap();
        if hw_render_requested() {
            st.hw_frame = Some(HwFrame {
                width,
                height,
                duped: true,
            });
        } else {
            st.sw_duped = true;
        }
        return;
    }
    if width == 0 || height == 0 {
        return;
    }
    let format = match *session().pixel_format.lock().unwrap() {
        PIXEL_RGB565 => PixelFormat::Rgb565,
        _ => PixelFormat::Xrgb8888,
    };
    let rotation = *session().rotation.lock().unwrap();
    let byte_len = pitch.saturating_mul(height as usize);
    let raw = std::slice::from_raw_parts(data.cast::<u8>(), byte_len);
    let mut st = callbacks().lock().unwrap();
    st.sw_scratch.clear();
    st.sw_scratch.extend_from_slice(raw);
    st.sw_pending = Some((width, height, pitch, format, rotation));
    st.last_sw_meta = st.sw_pending;
    st.frame_dims = (width, height);
    st.sw_duped = false;
    st.frame = None;
}

const MAX_CALLBACK_AUDIO_SAMPLES: usize = 48_000 * 2 * 2;
const TL_AUDIO_BATCH_FLOATS: usize = 128; // 64 stereo frames per Mutex flush

struct FrameCallbackTls {
    active: bool,
    pointer: Option<PointerInput>,
    mouse_delta: (i32, i32),
    ports: [ControllerInput; MAX_CONTROLLER_PORTS],
    independent_dpad: bool,
    audio_buf: [i16; TL_AUDIO_BATCH_FLOATS],
    audio_len: usize,
}

impl Default for FrameCallbackTls {
    fn default() -> Self {
        Self {
            active: false,
            pointer: None,
            mouse_delta: (0, 0),
            ports: [ControllerInput::default(); MAX_CONTROLLER_PORTS],
            independent_dpad: false,
            audio_buf: [0; TL_AUDIO_BATCH_FLOATS],
            audio_len: 0,
        }
    }
}

thread_local! {
    static FRAME_CALLBACK_TLS: std::cell::RefCell<FrameCallbackTls> =
        std::cell::RefCell::new(FrameCallbackTls::default());
}

pub(super) struct FrameCallbackGuard;

impl Drop for FrameCallbackGuard {
    fn drop(&mut self) {
        let rem = FRAME_CALLBACK_TLS.with(|cell| {
            let mut tls = cell.borrow_mut();
            tls.active = false;
            if tls.audio_len > 0 {
                let len = tls.audio_len;
                tls.audio_len = 0;
                Some((tls.audio_buf, len))
            } else {
                None
            }
        });
        if let Some((buf, len)) = rem {
            if let Ok(mut st) = callbacks().lock() {
                push_bounded_audio(&mut st.audio_samples, &buf[..len]);
            }
        }
    }
}

pub(super) fn enter_frame_callback_scope(st: &CallbackState) -> FrameCallbackGuard {
    FRAME_CALLBACK_TLS.with(|cell| {
        let mut tls = cell.borrow_mut();
        tls.active = true;
        tls.pointer = st.pointer;
        tls.mouse_delta = st.mouse_delta;
        tls.ports = st.ports;
        tls.independent_dpad = st.independent_dpad;
        tls.audio_len = 0;
    });
    FrameCallbackGuard
}

pub(super) fn finish_frame_callback_scope(
    _guard: FrameCallbackGuard,
    audio_samples: &mut Vec<i16>,
) {
    let rem = FRAME_CALLBACK_TLS.with(|cell| {
        let mut tls = cell.borrow_mut();
        tls.active = false;
        let len = tls.audio_len;
        tls.audio_len = 0;
        if len > 0 {
            Some((tls.audio_buf, len))
        } else {
            None
        }
    });
    if let Some((buf, len)) = rem {
        push_bounded_audio(audio_samples, &buf[..len]);
    }
}

pub(crate) fn clear_audio_samples() {
    FRAME_CALLBACK_TLS.with(|cell| {
        cell.borrow_mut().audio_len = 0;
    });
    if let Ok(mut st) = callbacks().lock() {
        st.clear_audio();
    }
}

fn push_bounded_audio(samples: &mut Vec<i16>, incoming: &[i16]) {
    let incoming = if incoming.len() > MAX_CALLBACK_AUDIO_SAMPLES {
        let start = (incoming.len() - MAX_CALLBACK_AUDIO_SAMPLES) & !1;
        &incoming[start..]
    } else {
        incoming
    };
    let total = samples.len().saturating_add(incoming.len());
    if total > MAX_CALLBACK_AUDIO_SAMPLES {
        let drop_len = ((total - MAX_CALLBACK_AUDIO_SAMPLES) + 1) & !1;
        let drain_end = drop_len.min(samples.len());
        samples.drain(..drain_end);
    }
    samples.extend_from_slice(incoming);
}

pub(super) unsafe extern "C" fn audio_sample(left: i16, right: i16) {
    let full_batch = FRAME_CALLBACK_TLS.with(|cell| {
        let mut tls = cell.borrow_mut();
        if !tls.active {
            return Err(());
        }
        let len = tls.audio_len;
        if len + 2 <= TL_AUDIO_BATCH_FLOATS {
            tls.audio_buf[len] = left;
            tls.audio_buf[len + 1] = right;
            tls.audio_len = len + 2;
        }
        if tls.audio_len >= TL_AUDIO_BATCH_FLOATS {
            let chunk = tls.audio_buf;
            tls.audio_len = 0;
            Ok(Some(chunk))
        } else {
            Ok(None)
        }
    });
    match full_batch {
        Ok(None) => {}
        Ok(Some(chunk)) => {
            let mut st = callbacks().lock().unwrap();
            push_bounded_audio(&mut st.audio_samples, &chunk);
        }
        Err(()) => {
            let mut st = callbacks().lock().unwrap();
            push_bounded_audio(&mut st.audio_samples, &[left, right]);
        }
    }
}

pub(super) unsafe extern "C" fn audio_sample_batch(data: *const i16, frames: usize) -> usize {
    if data.is_null() {
        return 0;
    }
    let pending_tl = FRAME_CALLBACK_TLS.with(|cell| {
        let mut tls = cell.borrow_mut();
        if tls.active && tls.audio_len > 0 {
            let len = tls.audio_len;
            tls.audio_len = 0;
            Some((tls.audio_buf, len))
        } else {
            None
        }
    });
    let slice = std::slice::from_raw_parts(data, frames.saturating_mul(2));
    let mut st = callbacks().lock().unwrap();
    if let Some((buf, len)) = pending_tl {
        push_bounded_audio(&mut st.audio_samples, &buf[..len]);
    }
    push_bounded_audio(&mut st.audio_samples, slice);
    frames
}

pub(super) unsafe extern "C" fn input_poll() {}

fn eval_input_state(
    port: u32,
    device: u32,
    index: u32,
    id: u32,
    pointer: Option<PointerInput>,
    mouse_delta: (i32, i32),
    ports: &[ControllerInput; MAX_CONTROLLER_PORTS],
    independent_dpad: bool,
) -> i16 {
    if port == 0 && device == DEVICE_POINTER && index == 0 {
        return match (pointer, id) {
            // Citra MouseTracker 在 X 与 Y 同时为 0 时会跳过更新，正中点微偏 1 避开该判定。
            (Some(p), 0) => if p.x == 0 && p.y == 0 { 1 } else { p.x },
            (Some(p), 1) => p.y,
            (Some(p), 2 | 3) => i16::from(p.pressed),
            _ => 0,
        };
    }
    if port == 0 && device == DEVICE_MOUSE && index == 0 {
        return match id {
            0 => mouse_delta.0.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            1 => mouse_delta.1.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            2 => i16::from(pointer.is_some_and(|p| p.pressed)),
            _ => 0,
        };
    }
    if port as usize >= MAX_CONTROLLER_PORTS {
        return 0;
    }
    let ctrl = ports[port as usize];
    match device {
        DEVICE_JOYPAD => {
            if id == DEVICE_ID_JOYPAD_MASK {
                // 批量查询：返回完整按钮位掩码（PCSX2 libretro 实测用此模式）
                ctrl.buttons as i16
            } else if id < 16 {
                ((ctrl.buttons >> id) & 1) as i16
            } else {
                0
            }
        }
        DEVICE_ANALOG => {
            let pressed = |bit: u32| -> i16 {
                if ctrl.buttons & (1 << bit) != 0 {
                    i16::MAX
                } else {
                    0
                }
            };
            match (index, id) {
                (RETRO_DEVICE_ID_ANALOG_LEFT, RETRO_DEVICE_ID_ANALOG_X) => {
                    if independent_dpad || ctrl.lx != 0 || ctrl.ly != 0 {
                        ctrl.lx
                    } else {
                        pressed(7).saturating_sub(pressed(6)) // 右-左
                    }
                }
                (RETRO_DEVICE_ID_ANALOG_LEFT, RETRO_DEVICE_ID_ANALOG_Y) => {
                    if independent_dpad || ctrl.lx != 0 || ctrl.ly != 0 {
                        ctrl.ly
                    } else {
                        pressed(5).saturating_sub(pressed(4)) // 下-上
                    }
                }
                (RETRO_DEVICE_ID_ANALOG_RIGHT, RETRO_DEVICE_ID_ANALOG_X) => ctrl.rx,
                (RETRO_DEVICE_ID_ANALOG_RIGHT, RETRO_DEVICE_ID_ANALOG_Y) => ctrl.ry,
                (RETRO_DEVICE_ID_ANALOG_BUTTON, id) if id < 16 => pressed(id),
                _ => 0,
            }
        }
        _ => 0,
    }
}

pub(super) unsafe extern "C" fn input_state(
    port: u32,
    device: u32,
    _index: u32,
    id: u32,
) -> i16 {
    if let Some(ans) = FRAME_CALLBACK_TLS.with(|cell| {
        let tls = cell.borrow();
        tls.active.then(|| {
            eval_input_state(
                port,
                device,
                _index,
                id,
                tls.pointer,
                tls.mouse_delta,
                &tls.ports,
                tls.independent_dpad,
            )
        })
    }) {
        return ans;
    }
    let st = callbacks().lock().unwrap();
    eval_input_state(
        port,
        device,
        _index,
        id,
        st.pointer,
        st.mouse_delta,
        &st.ports,
        st.independent_dpad,
    )
}

#[cfg(test)]
mod arcade_error_tests {
    use super::*;

    #[test]
    fn arcade_loader_retains_missing_file_names_without_paths() {
        assert_eq!(missing_arcade_file("[MAME 2003+] at28c16      NOT FOUND"), Some("at28c16"));
        assert_eq!(missing_arcade_file("[FBNeo] ROM at index 4 with name a.bin and CRC 0x123 is required"), Some("a.bin"));
        assert_eq!(missing_arcade_file("[MAME 2003+] ../other NOT FOUND"), None);
        assert_eq!(missing_arcade_file("[MAME 2003+] readroms failed"), None);
    }

    #[test]
    fn async_thread_audio_samples_are_preserved_and_bounded() {
        let mut buf = Vec::new();
        push_bounded_audio(&mut buf, &[10, -10, 20, -20]);
        push_bounded_audio(&mut buf, &[30, -30]);
        assert_eq!(buf, vec![10, -10, 20, -20, 30, -30]);

        let large = vec![7i16; MAX_CALLBACK_AUDIO_SAMPLES + 12];
        push_bounded_audio(&mut buf, &large);
        assert_eq!(buf.len(), MAX_CALLBACK_AUDIO_SAMPLES);
        assert_eq!(buf.len() % 2, 0);

        push_bounded_audio(&mut buf, &[99, -99]);
        assert_eq!(buf.len(), MAX_CALLBACK_AUDIO_SAMPLES);
        assert_eq!(&buf[buf.len() - 2..], &[99, -99]);

        clear_audio_samples();
        let batch = [120i16, -120i16, 240i16, -240i16];
        let accepted = unsafe { audio_sample_batch(batch.as_ptr(), 2) };
        assert_eq!(accepted, 2);
        let taken = std::mem::take(&mut callbacks().lock().unwrap().audio_samples);
        assert_eq!(taken, batch);
    }

    #[test]
    fn frame_callback_scope_batches_audio_and_serves_input_without_reacquire() {
        clear_audio_samples();
        let st_guard_guard = enter_frame_callback_scope(&CallbackState {
            ports: [
                ControllerInput {
                    buttons: 0x00A5,
                    lx: 1234,
                    ..Default::default()
                },
                ControllerInput::default(),
                ControllerInput::default(),
                ControllerInput::default(),
            ],
            ..Default::default()
        });
        unsafe {
            assert_eq!(input_state(0, DEVICE_JOYPAD, 0, DEVICE_ID_JOYPAD_MASK), 0x00A5i16);
            assert_eq!(input_state(0, DEVICE_ANALOG, RETRO_DEVICE_ID_ANALOG_LEFT, RETRO_DEVICE_ID_ANALOG_X), 1234);
            for i in 0..70i16 {
                audio_sample(i, -i);
            }
        }
        let mut out = Vec::new();
        finish_frame_callback_scope(st_guard_guard, &mut out);
        let mut locked = callbacks().lock().unwrap();
        let mut all = std::mem::take(&mut locked.audio_samples);
        all.extend_from_slice(&out);
        assert_eq!(all.len(), 140);
        assert_eq!((all[0], all[1], all[138], all[139]), (0, 0, 69, -69));
    }

    #[test]
    fn keyboard_callback_maps_full_pc_keys_for_flash() {
        assert_eq!(map_key_to_retrok("shift"), Some((304, 0, 0x0001)));
        assert_eq!(map_key_to_retrok("rshift"), Some((303, 0, 0x0001)));
        assert_eq!(map_key_to_retrok("ctrl"), Some((306, 0, 0)));
        assert_eq!(map_key_to_retrok("alt"), Some((308, 0, 0)));
        assert_eq!(map_key_to_retrok("delete"), Some((127, 0, 0)));
        assert_eq!(map_key_to_retrok("home"), Some((278, 0, 0)));
        assert_eq!(map_key_to_retrok("f1"), Some((282, 0, 0)));
        assert_eq!(map_key_to_retrok("f12"), Some((293, 0, 0)));
        assert_eq!(map_key_to_retrok("A"), Some((b'a' as u32, b'A' as u32, 0x0001)));
        assert_eq!(map_key_to_retrok("a"), Some((b'a' as u32, b'a' as u32, 0)));
        assert_eq!(map_key_to_retrok("space"), Some((32, 32, 0)));
    }
}
