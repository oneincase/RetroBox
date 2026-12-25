//! Libretro 前端全局回调（视频刷新、音频采样、输入轮询、硬件渲染状态与异常标记）。

use super::ffi::{
    AvInfo, ControllerInput, CoreMessage, GameGeometry, HwFrame, KeyboardCallbackFn, PixelFormat,
    PointerInput, RetroDiskControlCallback, RetroFrameTimeCallback, SystemAvInfo, VideoFrame,
    DEVICE_ANALOG, DEVICE_ID_JOYPAD_MASK, DEVICE_JOYPAD, DEVICE_MOUSE, DEVICE_POINTER,
    MAX_CONTROLLER_PORTS, PIXEL_RGB565, PIXEL_XRGB8888, RETRO_DEVICE_ID_ANALOG_BUTTON,
    RETRO_DEVICE_ID_ANALOG_LEFT, RETRO_DEVICE_ID_ANALOG_RIGHT, RETRO_DEVICE_ID_ANALOG_X,
    RETRO_DEVICE_ID_ANALOG_Y, RETRO_HW_CONTEXT_METAL, RETRO_HW_CONTEXT_OPENGL,
    RETRO_HW_CONTEXT_OPENGLES2, RETRO_HW_CONTEXT_OPENGLES3, RETRO_HW_CONTEXT_OPENGL_CORE,
    RETRO_LOG_ERROR, RETRO_LOG_WARN, RETRO_RUMBLE_STRONG, RETRO_RUMBLE_WEAK,
};
use std::collections::HashSet;
use std::ffi::{c_char, c_void, CStr, CString};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

pub(super) static RUMBLE_STATE: AtomicU32 = AtomicU32::new(0);

/// Reset cached port-0 rumble motor strengths `(strong, weak)` to `(0, 0)`.
pub fn reset_rumble() {
    RUMBLE_STATE.store(0, Ordering::Relaxed);
}

/// Latest port-0 rumble motor strengths `(strong, weak)` reported by the core.
pub fn rumble_state() -> (u16, u16) {
    let packed = RUMBLE_STATE.load(Ordering::Relaxed);
    ((packed >> 16) as u16, packed as u16)
}

pub(super) unsafe extern "C" fn set_rumble_state(
    port: u32,
    effect: u32,
    strength: u16,
) -> bool {
    if port != 0 {
        return false;
    }
    match effect {
        RETRO_RUMBLE_STRONG => {
            let _ = RUMBLE_STATE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some((u32::from(strength) << 16) | (cur & 0xFFFF))
            });
            true
        }
        RETRO_RUMBLE_WEAK => {
            let _ = RUMBLE_STATE.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |cur| {
                Some((cur & 0xFFFF_0000) | u32::from(strength))
            });
            true
        }
        _ => false,
    }
}

/// 核心的 retro_run 是否因未捕获的 C++ 异常而失效；置位后不再调用该核心，
/// 重新装载游戏时清零。
pub(super) static CORE_LOST: AtomicBool = AtomicBool::new(false);

/// 当前核心是否已因 C++ 异常（如 Vulkan device lost）失效。
pub fn core_lost() -> bool {
    CORE_LOST.load(std::sync::atomic::Ordering::Relaxed)
}

/// C 日志垫片（log_shim.c）把每条核心日志文本交过来：Citra 的 VulkanWorker
/// 线程 device lost 被补丁 catch 后只打 critical 日志（不经过 retro_run 的
/// 异常守卫 — 它在 worker 线程抛，守卫抓不到），这里据此置 CORE_LOST。
#[no_mangle]
pub extern "C" fn retrobox_note_core_log(text: *const c_char) {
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
        CORE_LOST.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

#[derive(Default, Debug)]
pub(super) struct CallbackState {
    pub(super) frame: Option<VideoFrame>,
    pub(super) audio_samples: Vec<i16>,
    pub(super) ports: [ControllerInput; MAX_CONTROLLER_PORTS],
    pub(super) pointer: Option<PointerInput>,
    pub(super) frame_dims: (u32, u32),
    pub(super) mouse_pos: (i32, i32),
    pub(super) mouse_delta: (i32, i32),
    pub(super) hw_frame: Option<HwFrame>,
    /// 最近一次 HW 帧回读的 RGBA（dupe 帧复用）。
    pub(super) last_hw_rgba: Option<(Vec<u8>, u32, u32)>,
    /// 最近一次 macOS Metal `IOSurface` 零拷贝帧 ID（dupe 帧复用）。
    pub(super) last_hw_iosurface: Option<(u32, u32, u32)>,
    /// 软件渲染核心经 GET_CAN_DUPE 发送 `NULL` 时标记重复上一帧。
    pub(super) sw_duped: bool,
    pub(super) last_sw_frame: Option<VideoFrame>,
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
    let rot = *ROTATION.lock().unwrap();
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

static CALLBACKS: OnceLock<Mutex<CallbackState>> = OnceLock::new();
pub(super) static KEYBOARD_CALLBACK: Mutex<Option<KeyboardCallbackFn>> = Mutex::new(None);
pub(super) static FRAME_TIME_CALLBACK: Mutex<Option<RetroFrameTimeCallback>> = Mutex::new(None);
pub(super) static DISK_CONTROL: Mutex<Option<RetroDiskControlCallback>> = Mutex::new(None);

/// 当前已注册的多碟光盘状态（当前盘序号, 总盘数）；非多碟或未注册时为 None。
pub fn disc_status() -> Option<(u32, u32)> {
    let dc = (*DISK_CONTROL.lock().ok()?)?;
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
    let dc = (*DISK_CONTROL.lock().unwrap())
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

pub(super) static SYSTEM_DIRECTORY: OnceLock<Mutex<CString>> = OnceLock::new();
pub(super) static SAVE_DIRECTORY: OnceLock<Mutex<CString>> = OnceLock::new();
pub(super) static SAVE_DIRECTORY_SET: AtomicBool = AtomicBool::new(false);
pub(super) static SHUTDOWN_REQUESTED: AtomicBool = AtomicBool::new(false);
pub(super) static HW_SHARED_CONTEXT: AtomicBool = AtomicBool::new(false);
pub(super) static LIVE_AV_INFO: Mutex<Option<AvInfo>> = Mutex::new(None);
pub(super) static LAST_CORE_MESSAGE: Mutex<Option<CoreMessage>> = Mutex::new(None);
pub(super) static PIXEL_FORMAT: Mutex<u32> = Mutex::new(PIXEL_XRGB8888);
/// SET_ROTATION 报告的显示旋转（0-3）。逐帧打戳到 VideoFrame，由显示层转正。
pub(super) static ROTATION: Mutex<u32> = Mutex::new(0);

/// Vulkan hardware render 状态（阶段 2）：
/// 核心通过 SET_HW_RENDER 提出请求，前端保存它的回调与（可选）协商接口。
/// 实际的 Vulkan 前端对象在 `vulkan_frontend` 模块的全局槽位里。
pub(super) static HW_RENDER: Mutex<Option<retrobox_video::vulkan_context::RetroHwRenderCallback>> =
    Mutex::new(None);
/// 核心提供的 context negotiation 接口（已复制，v1 字段有效）。
pub(super) static HW_NEGOTIATION: Mutex<
    Option<retrobox_video::vulkan_context::RetroHwRenderContextNegotiationInterfaceVulkan>,
> = Mutex::new(None);
/// 前端是否已经向核心提供了 Vulkan 接口（GET_HW_RENDER_INTERFACE 可答）。
pub(super) static VULKAN_INTERFACE_READY: Mutex<bool> = Mutex::new(false);
/// 前端是否已就绪 macOS Metal IOSurface 零拷贝接口。
pub(super) static METAL_INTERFACE_READY: Mutex<bool> = Mutex::new(false);

pub(super) fn callbacks() -> &'static Mutex<CallbackState> {
    CALLBACKS.get_or_init(|| Mutex::new(CallbackState::default()))
}

/// Sets the Libretro system directory used for BIOS and firmware lookup.
/// The CString is kept alive for the lifetime of the process because cores may
/// retain the pointer returned by the environment callback.
pub fn set_system_directory(path: impl Into<PathBuf>) -> Result<(), String> {
    let path = path.into();
    let value = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| "BIOS directory contains NUL".to_owned())?;
    let slot = SYSTEM_DIRECTORY.get_or_init(|| Mutex::new(CString::new(".").unwrap()));
    *slot
        .lock()
        .map_err(|_| "system directory lock poisoned".to_owned())? = value;
    Ok(())
}

static PINNED_CSTRINGS: OnceLock<Mutex<HashSet<Box<CStr>>>> = OnceLock::new();

/// 将已交付给 C 核心的目录/变量字符串长期驻留，避免重新配置目录或核心选项后悬空指针（UAF）。
pub(super) fn pin_cstr(value: &CStr) -> *const c_char {
    let pool = PINNED_CSTRINGS.get_or_init(|| Mutex::new(HashSet::new()));
    let mut guard = pool.lock().unwrap();
    if let Some(existing) = guard.get(value) {
        return existing.as_ptr();
    }
    let boxed: Box<CStr> = value.to_owned().into_boxed_c_str();
    let ptr = boxed.as_ptr();
    guard.insert(boxed);
    ptr
}

/// Returns the C-string pointer for the configured Libretro system/assets directory.
pub(super) fn system_directory_ptr() -> *const c_char {
    let guard = SYSTEM_DIRECTORY
        .get_or_init(|| Mutex::new(CString::new(".").unwrap()))
        .lock()
        .unwrap();
    pin_cstr(guard.as_c_str())
}

/// Sets the isolated Libretro save directory (`RETRO_ENVIRONMENT_GET_SAVE_DIRECTORY`).
/// Used by multi-file core directories such as Wii U `mlc01/` and PSV `ux0/savedata` so they
/// remain strictly separate from `bios_dir`.
pub fn set_save_directory(path: impl Into<PathBuf>) -> Result<(), String> {
    let path = path.into();
    let value = CString::new(path.to_string_lossy().as_bytes())
        .map_err(|_| "save directory contains NUL".to_owned())?;
    let slot = SAVE_DIRECTORY.get_or_init(|| Mutex::new(CString::new(".").unwrap()));
    *slot
        .lock()
        .map_err(|_| "save directory lock poisoned".to_owned())? = value;
    SAVE_DIRECTORY_SET.store(true, Ordering::Release);
    Ok(())
}

/// Returns the active save directory path (falls back to system directory when not explicitly set).
pub fn save_directory() -> PathBuf {
    if SAVE_DIRECTORY_SET.load(Ordering::Acquire) {
        if let Some(slot) = SAVE_DIRECTORY.get() {
            if let Ok(guard) = slot.lock() {
                return PathBuf::from(guard.to_string_lossy().as_ref());
            }
        }
    }
    let slot = SYSTEM_DIRECTORY.get_or_init(|| Mutex::new(CString::new(".").unwrap()));
    PathBuf::from(slot.lock().unwrap().to_string_lossy().as_ref())
}

pub(super) fn save_directory_ptr() -> *const c_char {
    if SAVE_DIRECTORY_SET.load(Ordering::Acquire) {
        if let Some(slot) = SAVE_DIRECTORY.get() {
            let guard = slot.lock().unwrap();
            return pin_cstr(guard.as_c_str());
        }
    }
    system_directory_ptr()
}

pub fn core_shutdown_requested() -> bool {
    SHUTDOWN_REQUESTED.load(Ordering::Acquire)
}

pub fn hw_shared_context_requested() -> bool {
    HW_SHARED_CONTEXT.load(Ordering::Acquire)
}

pub(super) fn clear_session_env_state() {
    SHUTDOWN_REQUESTED.store(false, Ordering::Release);
    HW_SHARED_CONTEXT.store(false, Ordering::Release);
    clear_hw_render();
    reset_rumble();
    *PIXEL_FORMAT.lock().unwrap() = PIXEL_XRGB8888;
    *ROTATION.lock().unwrap() = 0;
    *KEYBOARD_CALLBACK.lock().unwrap() = None;
    *FRAME_TIME_CALLBACK.lock().unwrap() = None;
    *DISK_CONTROL.lock().unwrap() = None;
    *LIVE_AV_INFO.lock().unwrap() = None;
    *LAST_CORE_MESSAGE.lock().unwrap() = None;
    if let Ok(mut st) = callbacks().lock() {
        *st = CallbackState::default();
    }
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

pub(super) fn seed_initial_av_info(info: AvInfo) {
    let mut live = LIVE_AV_INFO.lock().unwrap();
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
            fps: if info.fps > 1.0 { info.fps } else { existing.fps },
            sample_rate: if info.sample_rate >= 4000.0 {
                info.sample_rate
            } else {
                existing.sample_rate
            },
        },
        _ => info,
    };
    *live = Some(merged);
}

pub fn live_av_info() -> Option<AvInfo> {
    *LIVE_AV_INFO.lock().unwrap()
}

pub(super) fn apply_geometry_update(geom: GameGeometry) {
    let aspect = compute_aspect(geom.base_width, geom.base_height, geom.aspect_ratio);
    {
        let mut live = LIVE_AV_INFO.lock().unwrap();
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
    let aspect = compute_aspect(info.base_width, info.base_height, info.aspect_ratio);
    {
        let mut live = LIVE_AV_INFO.lock().unwrap();
        *live = Some(AvInfo {
            base_width: info.base_width,
            base_height: info.base_height,
            aspect_ratio: aspect,
            fps: info.fps,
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

pub(super) fn record_core_message(level: u32, text: String) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    if level >= RETRO_LOG_WARN {
        eprintln!("[core-msg level={level}] {trimmed}");
    }
    *LAST_CORE_MESSAGE.lock().unwrap() = Some(CoreMessage {
        level,
        text: trimmed.to_owned(),
    });
}

pub fn take_core_message() -> Option<CoreMessage> {
    LAST_CORE_MESSAGE.lock().unwrap().take()
}

pub(super) fn peek_core_error_message() -> Option<String> {
    LAST_CORE_MESSAGE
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
    port == 0 && action <= 5
}

pub(super) unsafe extern "C" fn get_sensor_input(_port: u32, _id: u32) -> f32 {
    0.0
}

/// 把桌面键盘事件派发给核心注册的键盘回调（RETRO_ENVIRONMENT_SET_KEYBOARD_CALLBACK）。
/// ruffle 的 Flash Key 事件只走这个回调（不走 joypad input_state），不派发则
/// 游戏有画面但按键无反应。未注册回调（多数核心）时是 no-op。
pub fn send_keyboard_event(down: bool, key: &str) {
    // RETROK_*（与 SDL keycode 一致）
    const RETROK_BACKSPACE: u32 = 8;
    const RETROK_TAB: u32 = 9;
    const RETROK_RETURN: u32 = 13;
    const RETROK_ESCAPE: u32 = 27;
    const RETROK_SPACE: u32 = 32;
    const RETROK_UP: u32 = 273;
    const RETROK_DOWN: u32 = 274;
    const RETROK_RIGHT: u32 = 275;
    const RETROK_LEFT: u32 = 276;
    let lower = key.to_ascii_lowercase();
    let (code, character): (u32, u32) = match lower.as_str() {
        "up" => (RETROK_UP, 0),
        "down" => (RETROK_DOWN, 0),
        "left" => (RETROK_LEFT, 0),
        "right" => (RETROK_RIGHT, 0),
        "enter" => (RETROK_RETURN, b'\n' as u32),
        "backspace" => (RETROK_BACKSPACE, 0),
        "tab" => (RETROK_TAB, b'\t' as u32),
        "escape" => (RETROK_ESCAPE, 0),
        "space" | " " => (RETROK_SPACE, RETROK_SPACE),
        other if other.len() == 1 => {
            let ch = other.as_bytes()[0] as u32;
            (ch, ch)
        }
        _ => return,
    };
    let cb = *KEYBOARD_CALLBACK.lock().unwrap();
    if let Some(f) = cb {
        unsafe { f(down, code, character, 0) };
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
    HW_RENDER
        .lock()
        .map(|state| state.as_ref().is_some())
        .unwrap_or(false)
}

/// 取核心注册的 context 回调（context_reset / context_destroy）。
pub fn hw_render_callback() -> Option<retrobox_video::vulkan_context::RetroHwRenderCallback> {
    HW_RENDER.lock().ok().and_then(|state| *state)
}

/// 核心的 negotiation 接口（若提供）。
pub fn hw_render_negotiation(
) -> Option<retrobox_video::vulkan_context::RetroHwRenderContextNegotiationInterfaceVulkan> {
    HW_NEGOTIATION.lock().ok().and_then(|state| *state)
}

/// 清除 hw render 请求状态（核心卸载 / 回退软件渲染时调用）。
pub fn clear_hw_render() {
    *HW_RENDER.lock().unwrap() = None;
    *HW_NEGOTIATION.lock().unwrap() = None;
    *VULKAN_INTERFACE_READY.lock().unwrap() = false;
    *METAL_INTERFACE_READY.lock().unwrap() = false;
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
        // dupe：重复上一帧（HW 核心走 last_hw_rgba，SW 核心走 last_sw_frame）。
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
    let format = match *PIXEL_FORMAT.lock().unwrap() {
        PIXEL_RGB565 => PixelFormat::Rgb565,
        _ => PixelFormat::Xrgb8888,
    };
    let rotation = *ROTATION.lock().unwrap();
    let pixels =
        std::slice::from_raw_parts(data.cast::<u8>(), pitch.saturating_mul(height as usize))
            .to_vec();
    let video = VideoFrame {
        width,
        height,
        pitch,
        format,
        rotation,
        pixels,
        io_surface_id: 0,
    };
    let mut st = callbacks().lock().unwrap();
    st.frame_dims = (width, height);
    st.sw_duped = false;
    st.last_sw_frame = Some(video.clone());
    st.frame = Some(video);
}

pub(super) unsafe extern "C" fn audio_sample(left: i16, right: i16) {
    callbacks()
        .lock()
        .unwrap()
        .audio_samples
        .extend_from_slice(&[left, right]);
}

pub(super) unsafe extern "C" fn audio_sample_batch(data: *const i16, frames: usize) -> usize {
    if data.is_null() {
        return 0;
    }
    callbacks()
        .lock()
        .unwrap()
        .audio_samples
        .extend_from_slice(std::slice::from_raw_parts(data, frames.saturating_mul(2)));
    frames
}

pub(super) unsafe extern "C" fn input_poll() {}

pub(super) unsafe extern "C" fn input_state(
    port: u32,
    device: u32,
    _index: u32,
    id: u32,
) -> i16 {
    if port == 0 && device == DEVICE_POINTER && _index == 0 {
        return match (callbacks().lock().unwrap().pointer, id) {
            // Citra MouseTracker 在 X 与 Y 同时为 0 时会跳过更新，正中点微偏 1 避开该判定。
            (Some(p), 0) => if p.x == 0 && p.y == 0 { 1 } else { p.x },
            (Some(p), 1) => p.y,
            (Some(p), 2 | 3) => i16::from(p.pressed),
            _ => 0,
        };
    }
    if port == 0 && device == DEVICE_MOUSE && _index == 0 {
        let st = callbacks().lock().unwrap();
        return match id {
            0 => st.mouse_delta.0.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            1 => st.mouse_delta.1.clamp(i16::MIN as i32, i16::MAX as i32) as i16,
            2 => i16::from(st.pointer.is_some_and(|p| p.pressed)),
            _ => 0,
        };
    }
    if port as usize >= MAX_CONTROLLER_PORTS {
        return 0;
    }
    let ctrl = callbacks().lock().unwrap().ports[port as usize];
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
            match (_index, id) {
                (RETRO_DEVICE_ID_ANALOG_LEFT, RETRO_DEVICE_ID_ANALOG_X) => {
                    if ctrl.lx != 0 || ctrl.ly != 0 {
                        ctrl.lx
                    } else {
                        pressed(7).saturating_sub(pressed(6)) // 右-左
                    }
                }
                (RETRO_DEVICE_ID_ANALOG_LEFT, RETRO_DEVICE_ID_ANALOG_Y) => {
                    if ctrl.lx != 0 || ctrl.ly != 0 {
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
