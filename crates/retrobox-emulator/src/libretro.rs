#![allow(dead_code)]

use retrobox_domain::platform::{self as platforms, PlatformProfile};
use libloading::{Library, Symbol};
use std::{
    collections::HashMap,
    ffi::{c_char, c_void, CStr, CString},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const API_VERSION: u32 = 1;
const ENV_SET_PIXEL_FORMAT: u32 = 10;
const ENV_GET_SYSTEM_DIRECTORY: u32 = 9;
const ENV_GET_SAVE_DIRECTORY: u32 = 31;
const PIXEL_XRGB8888: u32 = 1;
const PIXEL_RGB565: u32 = 2;
const ENV_GET_VARIABLE: u32 = 15;
const DEVICE_POINTER: u32 = 6;
const DEVICE_ANALOG: u32 = 5;
const DEVICE_ID_JOYPAD_MASK: u32 = 256;
#[repr(C)]
struct Variable {
    key: *const c_char,
    value: *const c_char,
}
const DEVICE_JOYPAD: u32 = 1;
const ENV_GET_CAN_DUPE: u32 = 3;
const ENV_GET_VARIABLE_UPDATE: u32 = 17;
const ENV_GET_LOG_INTERFACE: u32 = 27;
const ENV_SET_CORE_OPTIONS: u32 = 53;
const ENV_SET_CORE_OPTIONS_V2: u32 = 67;
const ENV_SET_CORE_OPTIONS_V2_INTL: u32 = 68;
const ENV_GET_CORE_OPTIONS_VERSION: u32 = 52;
/// 请求前端旋转显示：0/1/2/3 = 0/90/180/270 度逆时针（libretro.h 权威定义）。
/// 街机竖屏游戏（CPS1 射击等）在核心内部横躺渲染，靠该命令告知纠正方向。
const ENV_SET_ROTATION: u32 = 1;

/// Vulkan hardware render 相关环境命令（libretro.h）。
/// 41/43/73 均带 RETRO_ENVIRONMENT_EXPERIMENTAL (0x10000) 位。
const ENV_SET_HW_RENDER: u32 = 14;
const ENV_GET_HW_RENDER_INTERFACE: u32 = 41 | 0x10000;
const ENV_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE: u32 = 43 | 0x10000;
const ENV_GET_PREFERRED_HW_RENDER: u32 = 56;
const ENV_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT: u32 = 73 | 0x10000;

/// retro_log_printf_t：核心侧可变参数日志回调类型。
type LogPrintfFn = unsafe extern "C" fn(u32, *const c_char, ...);
/// struct retro_log_callback
#[repr(C)]
struct LogCallback {
    log: Option<LogPrintfFn>,
}
// C shim（见 src/log_shim.c 与 build.rs），Rust 无法定义可变参数 extern 函数。
unsafe extern "C" {
    fn retrobox_log_shim(level: u32, fmt: *const c_char, ...);
}

#[repr(C)]
struct SystemInfo {
    library_name: *const c_char,
    library_version: *const c_char,
    valid_extensions: *const c_char,
    need_fullpath: bool,
    block_extract: bool,
    api_version: u32,
}
#[repr(C)]
struct GameInfo {
    path: *const c_char,
    data: *const c_void,
    size: usize,
    meta: *const c_char,
}
/// retro_game_geometry + retro_system_timing，取自 Libretro ABI。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct SystemAvInfo {
    base_width: u32,
    base_height: u32,
    max_width: u32,
    max_height: u32,
    aspect_ratio: f32,
    fps: f64,
    sample_rate: f64,
}

/// 核心报告的视频帧像素格式。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PixelFormat {
    Xrgb8888,
    Rgb565,
    /// 已经是 RGBA8888（Vulkan 回读输出，阶段 3）。
    Rgba8,
}

#[derive(Clone, Debug)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pitch: usize,
    pub format: PixelFormat,
    /// SET_ROTATION 报告的显示旋转（0-3，逆时针 90 度步进），由前端转正后显示
    pub rotation: u32,
    pub pixels: Vec<u8>,
}
#[derive(Debug)]
pub struct AudioChunk {
    pub samples: Vec<i16>,
}

/// load_game 后由 retro_get_system_av_info 报告的时序与几何信息。
#[derive(Clone, Copy, Debug)]
pub struct AvInfo {
    pub base_width: u32,
    pub base_height: u32,
    pub aspect_ratio: f32,
    pub fps: f64,
    pub sample_rate: f64,
}

type EnvironmentFn = unsafe extern "C" fn(u32, *mut c_void) -> bool;
type VideoFn = unsafe extern "C" fn(*const c_void, u32, u32, usize);
type AudioFn = unsafe extern "C" fn(i16, i16);
type AudioBatchFn = unsafe extern "C" fn(*const i16, usize) -> usize;
type InputPollFn = unsafe extern "C" fn();
type InputStateFn = unsafe extern "C" fn(u32, u32, u32, u32) -> i16;
type GetSystemInfoFn = unsafe extern "C" fn(*mut SystemInfo);
type ApiVersionFn = unsafe extern "C" fn() -> u32;
type SetEnvironmentFn = unsafe extern "C" fn(EnvironmentFn);
type SetVideoFn = unsafe extern "C" fn(VideoFn);
type SetAudioFn = unsafe extern "C" fn(AudioFn);
type SetAudioBatchFn = unsafe extern "C" fn(AudioBatchFn);
type SetInputPollFn = unsafe extern "C" fn(InputPollFn);
type SetInputStateFn = unsafe extern "C" fn(InputStateFn);
type InitFn = unsafe extern "C" fn();
type DeinitFn = unsafe extern "C" fn();
type LoadGameFn = unsafe extern "C" fn(*const GameInfo) -> bool;
type UnloadGameFn = unsafe extern "C" fn();
type RunFn = unsafe extern "C" fn();

// C++ 异常守卫（src/run_guard.cpp）：核心的 retro_run 可能抛 C++ 异常
// （Citra Vulkan device lost → vk::DeviceLostError），跨 FFI 未捕获会 terminate
// 整个进程。守卫用 C++ try/catch 捕获并返回 0。
extern "C" {
    fn retrobox_run_guarded(run: RunFn) -> std::ffi::c_int;
}

/// 核心的 retro_run 是否因未捕获的 C++ 异常而失效；置位后不再调用该核心，
/// 重新装载游戏时清零。
static CORE_LOST: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 当前核心是否已因 C++ 异常（如 Vulkan device lost）失效。
pub fn core_lost() -> bool {
    CORE_LOST.load(std::sync::atomic::Ordering::Relaxed)
}

/// C 日志垫片（log_shim.c）把每条核心日志文本交过来：Citra 的 VulkanWorker
/// 线程 device lost 被补丁 catch 后只打 critical 日志（不经过 retro_run 的
/// 异常守卫 — 它在 worker 线程抛，守卫抓不到），这里据此置 CORE_LOST。
#[no_mangle]
pub extern "C" fn retrobox_note_core_log(text: *const std::ffi::c_char) {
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
type SerializeSizeFn = unsafe extern "C" fn() -> usize;
type SerializeFn = unsafe extern "C" fn(*mut c_void, usize) -> bool;
type UnserializeFn = unsafe extern "C" fn(*const c_void, usize) -> bool;
type GetAvInfoFn = unsafe extern "C" fn(*mut SystemAvInfo);
type SetControllerPortDeviceFn = unsafe extern "C" fn(u32, u32);

/// struct retro_core_option_value
#[repr(C)]
struct CoreOptionValue {
    value: *const c_char,
    label: *const c_char,
}
/// struct retro_core_option_definition（SET_CORE_OPTIONS V1 元素）
#[repr(C)]
struct CoreOptionDefinition {
    key: *const c_char,
    desc: *const c_char,
    info: *const c_char,
    values: [CoreOptionValue; 128],
    default_value: *const c_char,
}
/// struct retro_core_option_v2_definition（SET_CORE_OPTIONS_V2 元素）
#[repr(C)]
struct CoreOptionV2Definition {
    key: *const c_char,
    desc: *const c_char,
    desc_categorized: *const c_char,
    info: *const c_char,
    info_categorized: *const c_char,
    category_key: *const c_char,
    values: [CoreOptionValue; 128],
    default_value: *const c_char,
}
/// struct retro_core_options_v2
#[repr(C)]
struct CoreOptionsV2 {
    categories: *const c_void,
    definitions: *const CoreOptionV2Definition,
}

/// struct retro_core_options_v2_intl（SET_CORE_OPTIONS_V2_INTL，68）。
/// 我们只读 `us` 的默认值（`local` 是翻译，不参与默认值）。
#[repr(C)]
struct CoreOptionsV2Intl {
    us: *const CoreOptionsV2,
    local: *const CoreOptionsV2,
}

/// 写入单个选项默认值；已存在的键（平台预置或用户设置）不被覆盖。
/// 指针立即复制为 CString，核心内存可能在注册后被移动。
unsafe fn store_single_option(key: *const c_char, default: *const c_char) {
    if key.is_null() || default.is_null() {
        return;
    }
    let (Ok(key), Ok(value)) = (
        CStr::from_ptr(key).to_str(),
        CStr::from_ptr(default).to_str(),
    ) else {
        return;
    };
    let mut map = options().lock().unwrap();
    if !map.contains_key(key) {
        if let Ok(value) = CString::new(value) {
            map.insert(key.to_owned(), value);
        }
    }
}

/// 遍历 V2 选项定义数组（以 NULL key 结束），存下默认值。
unsafe fn store_v2_option_defaults(mut definitions: *const CoreOptionV2Definition) -> bool {
    loop {
        let key = (*definitions).key;
        if key.is_null() {
            break;
        }
        store_single_option(key, (*definitions).default_value);
        definitions = definitions.add(1);
    }
    true
}

/// 遍历 V1 选项定义数组。
unsafe fn store_v1_option_defaults(mut definitions: *const CoreOptionDefinition) -> bool {
    loop {
        let key = (*definitions).key;
        if key.is_null() {
            break;
        }
        store_single_option(key, (*definitions).default_value);
        definitions = definitions.add(1);
    }
    true
}

/// 硬件渲染帧的占位记录：像素不在 CPU 侧，由 Vulkan 回读（阶段 3）填充。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HwFrame {
    pub width: u32,
    pub height: u32,
    pub duped: bool,
}

#[derive(Default, Debug)]
struct CallbackState {
    frame: Option<VideoFrame>,
    audio_samples: Vec<i16>,
    input: u16,
    pointer: Option<(i16, i16)>,
    hw_frame: Option<HwFrame>,
    /// 最近一次 HW 帧回读的 RGBA（dupe 帧复用）。
    last_hw_rgba: Option<(Vec<u8>, u32, u32)>,
}

/// `RETRO_HW_FRAME_BUFFER_VALID` == (void*)-1。
fn hw_frame_buffer_valid(data: *const c_void) -> bool {
    data == retrobox_video::vulkan_context::RETRO_HW_FRAME_BUFFER_VALID
}
static CALLBACKS: OnceLock<Mutex<CallbackState>> = OnceLock::new();
/// 核心请求的键盘回调（RETRO_ENVIRONMENT_SET_KEYBOARD_CALLBACK）。
/// 目前只保存、不主动派发（ruffle 等核心在 load_game 里要求非空应答）。
type KeyboardCallbackFn = unsafe extern "C" fn(bool, u32, u32, u16);
#[repr(C)]
struct RetroKeyboardCallback {
    callback: Option<KeyboardCallbackFn>,
}
static KEYBOARD_CALLBACK: Mutex<Option<KeyboardCallbackFn>> = Mutex::new(None);
/// 核心设置的帧时长回调（SET_FRAME_TIME_CALLBACK=21）。前端每帧调
/// `callback(reference)` 上报一帧的微秒数——rust-libretro 的 retro_run delta
/// 由此而来；不调则 delta=None，ruffle 的 on_run 不 tick（画面 0 帧）。
type FrameTimeCallbackFn = unsafe extern "C" fn(i64);
#[repr(C)]
#[derive(Clone, Copy)]
struct RetroFrameTimeCallback {
    callback: Option<FrameTimeCallbackFn>,
    reference: i64,
}
static FRAME_TIME_CALLBACK: Mutex<Option<RetroFrameTimeCallback>> = Mutex::new(None);

/// 把桌面键盘事件派发给核心注册的键盘回调（RETRO_ENVIRONMENT_SET_KEYBOARD_CALLBACK）。
/// ruffle 的 Flash Key 事件只走这个回调（不走 joypad input_state），不派发则
/// 游戏有画面但按键无反应。未注册回调（多数核心）时是 no-op。
pub fn send_keyboard_event(down: bool, key: &str) {
    // RETROK_*（与 SDL keycode 一致）
    const RETROK_BACKSPACE: u32 = 8;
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
static SYSTEM_DIRECTORY: OnceLock<Mutex<CString>> = OnceLock::new();
static PIXEL_FORMAT: Mutex<u32> = Mutex::new(PIXEL_XRGB8888);
/// SET_ROTATION 报告的显示旋转（0-3）。逐帧打戳到 VideoFrame，由显示层转正。
static ROTATION: Mutex<u32> = Mutex::new(0);
/// 核心选项表（GET_VARIABLE）。全局共享：同一时刻只有一个活跃核心在消费选项，
/// 每次核心加载时按平台档案重置。选项 CString 常驻，保证回调返回的指针有效。
static CORE_OPTIONS: OnceLock<Mutex<HashMap<String, CString>>> = OnceLock::new();
static CORE_OPTIONS_DIRTY: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// 关闭硬件渲染时同时拒绝前端偏好与实际上下文请求。
static HW_RENDER_ALLOWED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// libretro.h 的 hw context 类型（与 libretro.h 的 enum retro_hw_context_type
/// 一致：OPENGL_CORE=3、OPENGLES3=4——v0.5.43 前两者写反，见 kickoff）。
const RETRO_HW_CONTEXT_OPENGL: u32 = 1;
const RETRO_HW_CONTEXT_OPENGLES2: u32 = 2;
const RETRO_HW_CONTEXT_OPENGL_CORE: u32 = 3;
const RETRO_HW_CONTEXT_OPENGLES3: u32 = 4;

/// 当前正在加载/运行的核心平台 id（GET_PREFERRED_HW_RENDER 按核心图形栈
/// 应答：GL 系核心应答 OpenGL Core，Vulkan 系核心应答 Vulkan）。
static CURRENT_PROFILE: Mutex<String> = Mutex::new(String::new());

/// 3DS 后端：Citra 走 Vulkan 渲染（MoltenVK），绕开 macOS OpenGL 4.1 对
/// GLSL 430 的限制。需补丁版 citra_libretro.dylib（恢复 citra_graphics_api
/// 选项 + 无 surface 的 swapchain）。macOS 上**默认开启**（补丁版核心已随仓）；
/// 设 `RETROBOX_3DS_BACKEND=opengl`（或 off/0/false）可显式退回旧的 GL 路径
/// （macOS 上会被应用层前置拦截并提示）。
static FORCE_VULKAN_3DS: std::sync::atomic::AtomicBool =
    std::sync::atomic::AtomicBool::new(false);

fn three_ds_vulkan_from_env(value: Option<&str>) -> bool {
    match value {
        Some(v) if !v.trim().is_empty() => !matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "opengl" | "gl" | "off" | "0" | "false"
        ),
        _ => cfg!(target_os = "macos"),
    }
}

/// 3DS 是否走 Vulkan 后端（macOS 默认 true；可用环境变量显式关闭）。
pub fn three_ds_vulkan_requested() -> bool {
    three_ds_vulkan_from_env(std::env::var("RETROBOX_3DS_BACKEND").ok().as_deref())
}

fn hw_context_is_gl_profile() -> bool {
    match CURRENT_PROFILE.lock().unwrap().as_str() {
        // 3DS 实验路径下改答 Vulkan；默认仍按 GL 系核心应答。
        "3ds" => !FORCE_VULKAN_3DS.load(std::sync::atomic::Ordering::Relaxed),
        "n64" | "ps1" => true,
        _ => false,
    }
}

/// Vulkan hardware render 状态（阶段 2）：
/// 核心通过 SET_HW_RENDER 提出请求，前端保存它的回调与（可选）协商接口。
/// 实际的 Vulkan 前端对象在 `vulkan_frontend` 模块的全局槽位里。
static HW_RENDER: Mutex<Option<retrobox_video::vulkan_context::RetroHwRenderCallback>> = Mutex::new(None);
/// 核心提供的 context negotiation 接口（已复制，v1 字段有效）。
static HW_NEGOTIATION: Mutex<Option<retrobox_video::vulkan_context::RetroHwRenderContextNegotiationInterfaceVulkan>> =
    Mutex::new(None);
/// 前端是否已经向核心提供了 Vulkan 接口（GET_HW_RENDER_INTERFACE 可答）。
static VULKAN_INTERFACE_READY: Mutex<bool> = Mutex::new(false);

/// 当前核心是否请求了 Vulkan hardware render。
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

pub fn hw_render_requested() -> bool {
    // 不限定后端类型：Vulkan 与 OpenGL 系核心（v0.5.33 GL 前端）的 hw
    // render 请求都算"已请求"，分流由 start_hw_render / run_frame 处理。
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
pub fn hw_render_negotiation() -> Option<retrobox_video::vulkan_context::RetroHwRenderContextNegotiationInterfaceVulkan> {
    HW_NEGOTIATION.lock().ok().and_then(|state| *state)
}

/// 清除 hw render 请求状态（核心卸载 / 回退软件渲染时调用）。
pub fn clear_hw_render() {
    *HW_RENDER.lock().unwrap() = None;
    *HW_NEGOTIATION.lock().unwrap() = None;
    *VULKAN_INTERFACE_READY.lock().unwrap() = false;
}

fn callbacks() -> &'static Mutex<CallbackState> {
    CALLBACKS.get_or_init(|| Mutex::new(CallbackState::default()))
}

fn options() -> &'static Mutex<HashMap<String, CString>> {
    CORE_OPTIONS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// 写入核心选项（GET_VARIABLE 应答）。值为 UTF-8。
pub fn set_core_option(key: &str, value: &str) -> Result<(), String> {
    let value = CString::new(value).map_err(|_| "option value contains NUL".to_owned())?;
    options()
        .lock()
        .map_err(|_| "core options lock poisoned".to_owned())?
        .insert(key.to_owned(), value);
    CORE_OPTIONS_DIRTY.store(true, std::sync::atomic::Ordering::Release);
    Ok(())
}

pub struct InternalResolutionCapability {
    pub key: &'static str,
    pub values: &'static [&'static str],
    pub labels: &'static [&'static str],
}

const PSP_INTERNAL: [&str; 8] = ["480x272", "960x544", "1440x816", "1920x1088", "2400x1360", "2880x1632", "3360x1904", "3840x2176"];
const PSP_LABELS: [&str; 8] = ["1×", "2×", "3×", "4×", "5×", "6×", "7×", "8×"];
const BOOL_VALUES: [&str; 2] = ["disabled", "enabled"];
const BOOL_LABELS: [&str; 2] = ["Native", "Enhanced 2×"];
const PCE_VALUES: [&str; 3] = ["auto", "lores", "hires"];
const PCE_LABELS: [&str; 3] = ["Auto", "Low resolution", "High resolution"];
const MAME_VALUES: [&str; 6] = ["original", "640x480", "1024x768", "1280x960", "1440x1080", "1600x1200"];
const MAME_LABELS: [&str; 6] = ["Original", "640×480", "1024×768", "1280×960", "1440×1080", "1600×1200"];
/// N64（mupen64plus-next，GLideN64）：`mupen64plus-43screensize` 的渲染视口尺寸，
/// 每档 = 原生 320×240 的整数倍。取 1×–8× 共 8 档（与界面的 internal 上限 8 对齐）。
const N64_VALUES: [&str; 8] = [
    "320x240", "640x480", "960x720", "1280x960", "1600x1200", "1920x1440", "2240x1680", "2560x1920",
];
const N64_LABELS: [&str; 8] = ["1× (320×240)", "2× (640×480)", "3× (960×720)", "4× (1280×960)", "5× (1600×1200)", "6× (1920×1440)", "7× (2240×1680)", "8× (2560×1920)"];
/// Dreamcast（parallel-dc / flycast 派生）：`reicast_internal_resolution` 1x/2x/4x/8x。
const DC_VALUES: [&str; 4] = ["1x", "2x", "4x", "8x"];
const DC_LABELS: [&str; 4] = ["1× (640×480)", "2× (1280×960)", "4× (2560×1920)", "8× (5120×3840)"];
/// GameCube（dolphin-emu libretro）：`dolphin_efb_scale` = EFB 内部渲染倍率，
/// 原生 640×528 的整数倍；核心提供 1–12，这里取与界面 internal 上限 8 对齐的 1–8。
const GC_VALUES: [&str; 8] = ["1", "2", "3", "4", "5", "6", "7", "8"];
const GC_LABELS: [&str; 8] = [
    "1× (640×528)", "2× (1280×1056)", "3× (1920×1584)", "4× (2560×2112)",
    "5× (3200×2640)", "6× (3840×3168)", "7× (4480×3696)", "8× (5120×4224)",
];

/// 返回已核对过的核心内部渲染选项。MAME 选项只作用于 vector 游戏。
pub fn internal_resolution_capability(platform: &str) -> Option<InternalResolutionCapability> {
    match platform {
        "psp" => Some(InternalResolutionCapability { key: "ppsspp_internal_resolution", values: &PSP_INTERNAL, labels: &PSP_LABELS }),
        "ps1" => Some(InternalResolutionCapability { key: "pcsx_rearmed_scale_hires", values: &BOOL_VALUES, labels: &BOOL_LABELS }),
        "pce" => Some(InternalResolutionCapability { key: "pce_scaling", values: &PCE_VALUES, labels: &PCE_LABELS }),
        "arcade" => Some(InternalResolutionCapability { key: "mame2003-plus_vector_resolution", values: &MAME_VALUES, labels: &MAME_LABELS }),
        "n64" => Some(InternalResolutionCapability { key: "mupen64plus-43screensize", values: &N64_VALUES, labels: &N64_LABELS }),
        "dreamcast" => Some(InternalResolutionCapability { key: "reicast_internal_resolution", values: &DC_VALUES, labels: &DC_LABELS }),
        "gc" => Some(InternalResolutionCapability { key: "dolphin_efb_scale", values: &GC_VALUES, labels: &GC_LABELS }),
        _ => None,
    }
}

/// 更新支持内部渲染选项的核心。返回 false 表示该平台没有已知选项。
pub fn set_internal_resolution(platform: &str, scale: u32) -> Result<bool, String> {
    let Some(capability) = internal_resolution_capability(platform) else { return Ok(false) };
    let index = match platform {
        "psp" => scale.saturating_sub(1),
        _ => scale.saturating_sub(1),
    } as usize;
    let value = capability.values.get(index).copied().unwrap_or(capability.values[0]);
    set_core_option(capability.key, value)?;
    Ok(true)
}

/// 已确认支持可调内部渲染倍率的核心 option key。melonDS bundled core
/// 只提供屏幕布局和间距选项，没有内部分辨率倍率，因此有意不列入此表。
pub fn internal_resolution_option(platform: &str) -> Option<&'static str> {
    internal_resolution_capability(platform).map(|capability| capability.key)
}

/// 当前核心选项表快照（诊断用：确认核心注册的默认值是否生效）。
pub fn core_options_snapshot() -> Vec<(String, String)> {
    options()
        .lock()
        .unwrap()
        .iter()
        .map(|(key, value)| (key.clone(), value.to_string_lossy().into_owned()))
        .collect()
}

fn set_psp_backend(map: &mut HashMap<String, CString>, vulkan: bool) {
    HW_RENDER_ALLOWED.store(vulkan, std::sync::atomic::Ordering::Relaxed);
    for (key, value) in [
        ("ppsspp_backend", if vulkan { "vulkan" } else { "none" }),
        ("ppsspp_software_rendering", if vulkan { "disabled" } else { "enabled" }),
        ("ppsspp_auto_frameskip", if vulkan { "disabled" } else { "enabled" }),
    ] {
        map.insert(key.to_owned(), CString::new(value).unwrap());
    }
}

// PPSSPP 1ddfe7da 的核心选项值与 UI 标签不同。非法分辨率会让 Vulkan
// 以 0×0 创建 backbuffer。mulitsample 是该核心实际注册的拼写。
pub const PSP_AF: [&str; 5] = ["disabled", "2x", "4x", "8x", "16x"];
pub const PSP_UPSCALE: [&str; 5] = ["disabled", "2x", "3x", "4x", "5x"];
pub const PSP_MSAA: [&str; 4] = ["Disabled", "x2", "x4", "x8"];

fn apply_psp_options(map: &mut HashMap<String, CString>, settings: retrobox_video::graphics::Options) {
    let o = settings.normalize(false);
    let scale = std::env::var("RETROBOX_PSP_INTERNAL_RESOLUTION").ok()
        .and_then(|v| v.trim().trim_end_matches('x').parse::<u32>().ok())
        .unwrap_or(o.internal).clamp(1, 8);
    for (key, value) in [
        ("ppsspp_internal_resolution", PSP_INTERNAL[scale as usize - 1]),
        ("ppsspp_texture_anisotropic_filtering", PSP_AF[o.anisotropy as usize]),
        ("ppsspp_texture_scaling_type", "xbrz"),
        ("ppsspp_texture_scaling_level", PSP_UPSCALE[o.upscale as usize]),
        ("ppsspp_mulitsample_level", PSP_MSAA[o.msaa as usize]),
    ] {
        map.insert(key.to_owned(), CString::new(value).unwrap());
    }
}

/// 按平台档案重置选项表。平台预置值在核心注册默认值之前写入，保证首配可控。
fn seed_core_options(profile: &PlatformProfile) {
    let mut map = options().lock().unwrap();
    map.clear();
    // 每次 load 重置 hw render 准入：默认放行（各平台现状不变），PSP 分支
    // 按渲染模式收紧（见 HW_RENDER_ALLOWED 注释）。
    HW_RENDER_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
    FORCE_VULKAN_3DS.store(false, std::sync::atomic::Ordering::Relaxed);
    if profile.id == "3ds" && three_ds_vulkan_requested() {
        // 3DS 实验路径：加载前显式把 Citra 的图形 API 固定为 Vulkan（运行中
        // 不热切换）。核心需要补丁版才能读到 citra_graphics_api 变量。
        FORCE_VULKAN_3DS.store(true, std::sync::atomic::Ordering::Relaxed);
        if let Ok(value) = CString::new("Vulkan") {
            map.insert("citra_graphics_api".to_owned(), value);
        }
    }
    if profile.id == "nds" {
        // melonDS 经 parked_unload 驻留核心，与 GL context 生命周期交互未
        // 验证；保持软件渲染（已实测稳定）。GL 系准入仅对 n64/3ds/ps1 开放。
        HW_RENDER_ALLOWED.store(false, std::sync::atomic::Ordering::Relaxed);
        for (key, value) in [
            ("melonds_boot_directly", "enabled"),
            ("melonds_touch_mode", "Touch"),
        ] {
            if let Ok(value) = CString::new(value) {
                map.insert(key.to_owned(), value);
            }
        }
    } else if profile.id == "psp" {
        let backend = std::env::var("RETROBOX_PSP_BACKEND").unwrap_or_default();
        let vulkan = match backend.trim() {
            "vulkan" => true,
            "" | "auto" => cfg!(target_os = "macos"),
            _ => false,
        };
        set_psp_backend(&mut map, vulkan);
        apply_psp_options(&mut map, Default::default());
    }
    CORE_OPTIONS_DIRTY.store(false, std::sync::atomic::Ordering::Release);
}

/// Sets the Libretro system directory used for BIOS and firmware lookup.
/// The CString is kept alive for the lifetime of the process because cores may
/// retain the pointer returned by the environment callback.
/// 把含 .cue 的整盘 zip 解包到临时缓存目录，返回解出的 .cue 路径。
/// 缓存目录：<temp>/retrobox-zip-disc/<文件名>-<大小>/（已存在则复用）。
pub(crate) fn extract_zip_disc(path: &Path) -> Result<PathBuf, String> {
    let meta = std::fs::metadata(path).map_err(|e| e.to_string())?;
    let stem = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("disc");
    let cache = std::env::temp_dir()
        .join("retrobox-zip-disc")
        .join(format!("{}-{}", stem, meta.len()));
    let mut cue_path: Option<PathBuf> = None;
    if cache.exists() {
        if let Ok(entries) = std::fs::read_dir(&cache) {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("cue")) {
                    cue_path = Some(p);
                    break;
                }
            }
        }
    }
    if let Some(found) = cue_path {
        return Ok(found);
    }
    std::fs::create_dir_all(&cache).map_err(|e| e.to_string())?;
    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| e.to_string())?;
    for i in 0..archive.len() {
        let mut entry = archive.by_index(i).map_err(|e| e.to_string())?;
        if entry.is_dir() {
            continue;
        }
        // 只取盘映像条目（cue/bin/img/mdf/chd/sub）；忽略嵌套目录（扁平化）。
        let name = entry
            .name()
            .rsplit('/')
            .next()
            .unwrap_or("entry")
            .to_owned();
        let lower = name.to_ascii_lowercase();
        let keep = [".cue", ".bin", ".img", ".mdf", ".chd", ".sub"]
            .iter()
            .any(|ext| lower.ends_with(ext));
        if !keep {
            continue;
        }
        let out_path = cache.join(&name);
        let mut out = std::fs::File::create(&out_path).map_err(|e| e.to_string())?;
        std::io::copy(&mut entry, &mut out).map_err(|e| e.to_string())?;
        if lower.ends_with(".cue") {
            cue_path = Some(out_path);
        }
    }
    cue_path.ok_or_else(|| "zip 内没有 .cue 光盘描述文件".to_owned())
}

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

unsafe extern "C" fn environment(command: u32, data: *mut c_void) -> bool {
    match command {
        ENV_GET_VARIABLE if !data.is_null() => {
            let var = &mut *data.cast::<Variable>();
            var.value = std::ptr::null();
            if var.key.is_null() {
                return false;
            }
            let key = CStr::from_ptr(var.key).to_bytes();
            let map = options().lock().unwrap();
            let Some(value) = map
                .get(String::from_utf8_lossy(key).as_ref())
                .map(|value| value.as_ptr())
            else {
                return false;
            };
            var.value = value;
            true
        }
        // 允许核心选择帧复制。必须回写 true——Gambatte 等核心视 dupe 支持
        // 为硬性要求（返回 false 会拒绝运行）。实测写指针安全：历史上崩溃
        // 的真实原因是命令号写错（34≠GET_VARIABLE_UPDATE），误写其它命令
        // 的只读指针
        ENV_GET_CAN_DUPE if !data.is_null() => {
            data.cast::<bool>().write(true);
            true
        }
        // 选项变更通过 dirty 标志通知核心，避免在 UI 线程直接调用核心。
        // libretro.h §GET_VARIABLE_UPDATE: return support, write the change bit
        // through bool*. Never consume pending changes on an invalid query.
        ENV_GET_VARIABLE_UPDATE if !data.is_null() => {
            let changed = CORE_OPTIONS_DIRTY.swap(false, std::sync::atomic::Ordering::AcqRel);
            data.cast::<bool>().write(changed);
            true
        }
        ENV_SET_PIXEL_FORMAT => {
            if data.is_null() {
                return false;
            }
            let requested = data.cast::<u32>().read();
            if requested != PIXEL_XRGB8888 && requested != PIXEL_RGB565 {
                return false;
            }
            *PIXEL_FORMAT.lock().unwrap() = requested;
            true
        }
        // 提供核心日志函数：mame2003 等核心存在不带判空的 log_cb 调用，
        // 不提供日志接口会在 retro_load_game 中跳转空指针（实测 SIGSEGV）
        ENV_GET_LOG_INTERFACE if !data.is_null() => {
            // libretro.h 只为函数指针分配空间，日志级别是调用参数。
            data.cast::<LogCallback>().write(LogCallback {
                log: Some(retrobox_log_shim),
            });
            true
        }
        // 核心注册选项表（含默认值）：存下默认值供 GET_VARIABLE 应答。
        // mame2003 等核心的全部行为参数都来自这里，不应答会导致音频等
        // 子系统保持零初始化（实测 sample_rate=0 无声）
        // PPSSPP 走 V2_INTL（GET_CORE_OPTIONS_VERSION=2 时优先）：不处理就
        // 拿不到任何选项默认值（iInternalResolution=0 → av_info 几何为 0）。
        ENV_SET_CORE_OPTIONS_V2_INTL if !data.is_null() => {
            let intl = &*data.cast::<CoreOptionsV2Intl>();
            if intl.us.is_null() {
                return false;
            }
            let us = &*intl.us;
            if us.definitions.is_null() {
                return false;
            }
            unsafe { store_v2_option_defaults(us.definitions) }
        }
        ENV_SET_CORE_OPTIONS_V2 if !data.is_null() => {
            let options_v2 = &*data.cast::<CoreOptionsV2>();
            if options_v2.definitions.is_null() {
                return false;
            }
            unsafe { store_v2_option_defaults(options_v2.definitions) }
        }
        ENV_SET_CORE_OPTIONS if !data.is_null() => unsafe {
            store_v1_option_defaults(data.cast::<CoreOptionDefinition>())
        },
        // 声明支持 V2 选项协议；核心据此决定注册方式，
        // 不应答则核心直接跳过选项注册（mame2003 音频参数因此零初始化）
        // 记录核心请求的显示旋转（街机竖屏游戏必需）；显示层负责转正画面
        ENV_SET_ROTATION if !data.is_null() => {
            *ROTATION.lock().unwrap() = data.cast::<u32>().read() & 3;
            true
        }
        ENV_GET_CORE_OPTIONS_VERSION if !data.is_null() => {
            data.cast::<u32>().write(2);
            true
        }
        // 帧时间回调：核心在 load_game 期间设（ruffle 会 ?-返回失败）。
        // 必须保存并在每帧 run 前调用（见 run_frame），否则依赖 delta 的
        // 核心（ruffle）不会 tick。
        21 if !data.is_null() => {
            let cb = data.cast::<RetroFrameTimeCallback>().read();
            *FRAME_TIME_CALLBACK.lock().unwrap() = Some(cb);
            true
        }
        // RETRO_ENVIRONMENT_SET_INPUT_DESCRIPTORS（11）：前端接受输入描述（仅展示用）
        11 => true,
        // RETRO_ENVIRONMENT_SET_KEYBOARD_CALLBACK（12）：保存并接受
        12 if !data.is_null() => {
            let cb = data.cast::<RetroKeyboardCallback>().read();
            *KEYBOARD_CALLBACK.lock().unwrap() = cb.callback;
            true
        }
        // RETRO_ENVIRONMENT_SET_SUPPORT_NO_GAME（18）
        18 => true,
        // RETRO_ENVIRONMENT_SET_CONTROLLER_INFO（35）
        35 => true,
        // RETRO_ENVIRONMENT_GET_INPUT_BITMASKS（65587）：我们支持 JOYPAD_MASK 查询
        65587 => true,
        // Ruffle libretro 在 set_environment 时强制要求 VFS v3（缺了直接 panic）
        ENV_GET_VFS_INTERFACE if !data.is_null() => {
            let info = &mut *data.cast::<retro_vfs_interface_info>();
            if info.required_interface_version > 3 {
                return false;
            }
            info.iface = &VFS_INTERFACE as *const RetroVfsInterface;
            info.required_interface_version = 3;
            true
        }
        ENV_GET_SYSTEM_DIRECTORY | ENV_GET_SAVE_DIRECTORY => {
            if data.is_null() {
                return false;
            }
            let path = SYSTEM_DIRECTORY
                .get_or_init(|| Mutex::new(CString::new(".").unwrap()))
                .lock()
                .unwrap();
            data.cast::<*const c_char>().write(path.as_ptr());
            true
        }
        // ---- 阶段 2：libretro Vulkan ABI --------------------------------
        // 核心请求硬件渲染（libretro.h: 必须在 retro_load_game 中调用）。
        // 我们只支持 Vulkan context：其它类型（OpenGL 等）不识别。
        ENV_SET_HW_RENDER if !data.is_null() => {
            if !HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed) {
                // 拒绝请求：PPSSPP 等核心按规范回退软件渲染
                *HW_RENDER.lock().unwrap() = None;
                return false;
            }
            let requested = data.cast::<retrobox_video::vulkan_context::RetroHwRenderCallback>().read();
            let gl_requested = matches!(
                requested.context_type,
                RETRO_HW_CONTEXT_OPENGL
                    | RETRO_HW_CONTEXT_OPENGLES2
                    | RETRO_HW_CONTEXT_OPENGLES3
                    | RETRO_HW_CONTEXT_OPENGL_CORE
            );
            if gl_requested && FORCE_VULKAN_3DS.load(std::sync::atomic::Ordering::Relaxed) {
                // 3DS 实验路径只接受 Vulkan：核心若仍按 GL 请求（例如用了未打补丁
                // 的核心，citra_graphics_api 被忽略），明确拒绝而不是伪装成 Vulkan。
                eprintln!(
                    "[vulkan] 3DS 实验路径拒绝 OpenGL 请求（context_type={}）：核心需要补丁版 citra_libretro.dylib",
                    requested.context_type
                );
                *HW_RENDER.lock().unwrap() = None;
                return false;
            }
            if gl_requested {
                // OpenGL 系核心（mupen64plus-next / Citra / PCSX enhanced）：
                // 按 libretro 规范，前端必须**就地回填**核心传入的
                // retro_hw_render_callback（get_proc_address /
                // get_current_framebuffer）——核心（glsm_state_setup）直接
                // 调用 hw_render.get_current_framebuffer，不写回会空指针崩溃。
                // 真正的 GL context 在 start_hw_render 创建（load_game 返回后）。
                let mut callback = requested;
                retrobox_video::gl_frontend::fill_gl_callback(&mut callback);
                data.cast::<retrobox_video::vulkan_context::RetroHwRenderCallback>()
                    .write(callback);
                *HW_RENDER.lock().unwrap() = Some(callback);
                true
            } else if requested.context_type != retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN {
                *HW_RENDER.lock().unwrap() = None;
                return false;
            } else {
                *HW_RENDER.lock().unwrap() = Some(requested);
                true
            }
        }
        // 核心提供 context negotiation 接口（v1 字段有效）。
        ENV_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE if !data.is_null() => {
            let negotiation =
                data.cast::<retrobox_video::vulkan_context::RetroHwRenderContextNegotiationInterfaceVulkan>()
                    .read();
            *HW_NEGOTIATION.lock().unwrap() = Some(negotiation);
            true
        }
        // 前端偏好：按当前核心的图形栈应答——GL 系核心（mupen64plus-next/
        // Citra/PCSX enhanced）应答 OpenGL Core，Vulkan 系核心（PPSSPP/
        // ParaLLEl DC）应答 Vulkan。PSP 显式软件渲染时不应答（见
        // HW_RENDER_ALLOWED 注释）。
        ENV_GET_PREFERRED_HW_RENDER if !data.is_null() => {
            if !HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed) {
                data.cast::<u32>().write(0);
                return false;
            }
            if hw_context_is_gl_profile() {
                data.cast::<u32>().write(RETRO_HW_CONTEXT_OPENGL_CORE);
                return true;
            }
            data.cast::<u32>()
                .write(retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN);
            // 必须返回 true：Dolphin 的 Video::Init 是「if (environ_cb(GET_PREFERRED_HW_RENDER))
            // 才采用偏好值」，false 会回落到 OpenGL。加载期前端尚未创建
            // （vulkan_available() == false），不能拿它当返回值。
            true
        }
        // libretro.h：data 是 struct retro_hw_render_context_negotiation_interface
        // { interface_type, interface_version }——核心在 offset 0 放 interface_type，
        // 前端只回填 offset 4 的 interface_version。此前把 version 写到了 offset 0
        // （覆盖 interface_type、version 仍是 0），ruffle 因此报 "frontend only
        // supports version 0" 拒绝加载（2026-12-23 实测）。
        ENV_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT if !data.is_null() => {
            data.cast::<u32>()
                .add(1)
                .write(retrobox_video::vulkan_context::RETRO_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_VULKAN_VERSION);
            true
        }
        // 核心在 context_reset 之后取 Vulkan render interface。
        ENV_GET_HW_RENDER_INTERFACE if !data.is_null() => {
            let ready = *VULKAN_INTERFACE_READY.lock().unwrap();
            if !ready {
                return false;
            }
            let Some(interface) = retrobox_video::vulkan_frontend::interface_pointer() else {
                return false;
            };
            data.cast::<*const c_void>().write(interface);
            true
        }
        _ => false,
    }
}
unsafe extern "C" fn video_refresh(data: *const c_void, width: u32, height: u32, pitch: usize) {
    // 硬件渲染（Vulkan）：核心传 RETRO_HW_FRAME_BUFFER_VALID 表示「使用最近
    // 一次 set_image 交付的 image」；NULL 表示帧复制（dupe）。两者都不能被
    // 当作软件像素缓冲解引用。
    if hw_frame_buffer_valid(data) {
        callbacks().lock().unwrap().hw_frame = Some(HwFrame {
            width,
            height,
            duped: false,
        });
        return;
    }
    if data.is_null() {
        // dupe：重复上一帧。HW 模式下记录一个 duped 标记，显示层沿用上一帧。
        if hw_render_requested() {
            callbacks().lock().unwrap().hw_frame = Some(HwFrame {
                width,
                height,
                duped: true,
            });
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
    callbacks().lock().unwrap().frame = Some(VideoFrame {
        width,
        height,
        pitch,
        format,
        rotation,
        pixels,
    });
}
unsafe extern "C" fn audio_sample(left: i16, right: i16) {
    callbacks()
        .lock()
        .unwrap()
        .audio_samples
        .extend_from_slice(&[left, right]);
}
unsafe extern "C" fn audio_sample_batch(data: *const i16, frames: usize) -> usize {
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
unsafe extern "C" fn input_poll() {}
unsafe extern "C" fn input_state(port: u32, device: u32, _index: u32, id: u32) -> i16 {
    if port == 0 && device == DEVICE_POINTER && _index == 0 {
        return match (callbacks().lock().unwrap().pointer, id) {
            (Some((x, _)), 0) => x,
            (Some((_, y)), 1) => y,
            (Some(_), 2 | 3) => 1,
            _ => 0,
        };
    }
    if port != 0 {
        return 0;
    }
    let buttons = callbacks().lock().unwrap().input;
    match device {
        DEVICE_JOYPAD => {
            if id == DEVICE_ID_JOYPAD_MASK {
                // 批量查询：返回完整按钮位掩码（PCSX2 libretro 实测用此模式）
                buttons as i16
            } else if id < 16 {
                ((buttons >> id) & 1) as i16
            } else {
                0
            }
        }
        DEVICE_ANALOG => {
            // 桌面键位没有摇杆行程，把方向键映射为左摇杆满行程，
            // 按钮模拟值（index 2）映射为按键压力；右摇杆居中
            let pressed = |bit: u32| -> i16 {
                if buttons & (1 << bit) != 0 {
                    i16::MAX
                } else {
                    0
                }
            };
            match (_index, id) {
                (0, 0) => pressed(7).saturating_sub(pressed(6)), // 左摇杆 X：右-左
                (0, 1) => pressed(5).saturating_sub(pressed(4)), // 左摇杆 Y：下-上
                (1, _) => 0,                                     // 右摇杆居中
                (2, id) if id < 16 => pressed(id),               // 按钮模拟压力
                _ => 0,
            }
        }
        _ => 0,
    }
}

/// 平台无关的 Libretro 动态核心。加载时按平台档案校验扩展名与 ROM，
/// 加载 ROM 后读取 retro_get_system_av_info 供运行循环对齐采样率和帧率。
pub struct LibretroCore {
    library: Library,
    deinit: DeinitFn,
    unload_game: UnloadGameFn,
    run: RunFn,
    reset: RunFn,
    pub identity: String,
    serialize_size: SerializeSizeFn,
    serialize: SerializeFn,
    unserialize: UnserializeFn,
    load_game: LoadGameFn,
    get_av_info: Option<GetAvInfoFn>,
    rom: Vec<u8>,
    rom_path: CString,
    game_loaded: bool,
    video_settings: (u32, u32),
    profile_id: String,
    initial_options: HashMap<String, CString>,
    validator: platforms::RomValidator,
    need_fullpath: bool,
    av_info: Option<AvInfo>,
    set_controller_port: Option<SetControllerPortDeviceFn>,
    init: InitFn,
    java_started: bool,
}

// 阶段 4：`LibretroCore` 会被移入后台模拟线程（`sim_thread.rs`）。
// 它的内部全是 DLL 句柄 / 函数指针 / 普通数据；libretro 回调本身是进程级
// 全局状态，所以「同一时刻只有一个线程碰它」由所有权保证（移入线程后
// 只能回到 UI 线程时 join 结束），不需要 Sync 的并发访问。
unsafe impl Send for LibretroCore {}

impl LibretroCore {
    /// 加载核心并校验它声明支持该平台的扩展名。
    pub unsafe fn load(path: impl AsRef<Path>, profile: &PlatformProfile) -> Result<Self, String> {
        let library = Library::new(path.as_ref()).map_err(|e| e.to_string())?;
        let api: Symbol<ApiVersionFn> = library
            .get(b"retro_api_version\0")
            .map_err(|e| e.to_string())?;
        if api() != API_VERSION {
            return Err("unsupported Libretro API version".into());
        }
        let get_info: Symbol<GetSystemInfoFn> = library
            .get(b"retro_get_system_info\0")
            .map_err(|e| e.to_string())?;
        let mut info = SystemInfo {
            library_name: std::ptr::null(),
            library_version: std::ptr::null(),
            valid_extensions: std::ptr::null(),
            need_fullpath: false,
            block_extract: false,
            api_version: 0,
        };
        get_info(&mut info);
        let extensions = if info.valid_extensions.is_null() {
            String::new()
        } else {
            CStr::from_ptr(info.valid_extensions)
                .to_string_lossy()
                .to_string()
        };
        let overlaps = extensions
            .split('|')
            .any(|extension| profile.extensions.contains(&extension));
        if !overlaps {
            return Err(format!(
                "core does not advertise {} support: {extensions}",
                profile.id
            ));
        }
        let identity = if info.library_name.is_null() || info.library_version.is_null() {
            format!("libretro-{}", profile.id)
        } else {
            format!(
                "{}@{}",
                CStr::from_ptr(info.library_name).to_string_lossy(),
                CStr::from_ptr(info.library_version).to_string_lossy()
            )
        };
        let reset: RunFn = *library.get(b"retro_reset\0").map_err(|e| e.to_string())?;
        let set_environment: SetEnvironmentFn = *library
            .get(b"retro_set_environment\0")
            .map_err(|e| e.to_string())?;
        let set_video: SetVideoFn = *library
            .get(b"retro_set_video_refresh\0")
            .map_err(|e| e.to_string())?;
        let set_audio: SetAudioFn = *library
            .get(b"retro_set_audio_sample\0")
            .map_err(|e| e.to_string())?;
        let set_audio_batch: SetAudioBatchFn = *library
            .get(b"retro_set_audio_sample_batch\0")
            .map_err(|e| e.to_string())?;
        let set_poll: SetInputPollFn = *library
            .get(b"retro_set_input_poll\0")
            .map_err(|e| e.to_string())?;
        let set_state: SetInputStateFn = *library
            .get(b"retro_set_input_state\0")
            .map_err(|e| e.to_string())?;
        let init: InitFn = *library.get(b"retro_init\0").map_err(|e| e.to_string())?;
        let deinit: DeinitFn = *library.get(b"retro_deinit\0").map_err(|e| e.to_string())?;
        let unload_game: UnloadGameFn = *library
            .get(b"retro_unload_game\0")
            .map_err(|e| e.to_string())?;
        let run: RunFn = *library.get(b"retro_run\0").map_err(|e| e.to_string())?;
        let serialize_size: SerializeSizeFn = *library
            .get(b"retro_serialize_size\0")
            .map_err(|e| e.to_string())?;
        let serialize: SerializeFn = *library
            .get(b"retro_serialize\0")
            .map_err(|e| e.to_string())?;
        let unserialize: UnserializeFn = *library
            .get(b"retro_unserialize\0")
            .map_err(|e| e.to_string())?;
        let load_game: LoadGameFn = *library
            .get(b"retro_load_game\0")
            .map_err(|e| e.to_string())?;
        let get_av_info: Option<GetAvInfoFn> = library
            .get(b"retro_get_system_av_info\0")
            .ok()
            .map(|symbol| *symbol);
        // 可选符号：部分移植核心（PCSX2 libretro 等）依赖前端显式声明
        // 控制器类型，缺失符号时按核心默认处理
        let set_controller_port: Option<SetControllerPortDeviceFn> = library
            .get(b"retro_set_controller_port_device\0")
            .ok()
            .map(|symbol| *symbol);
        // 先种入平台预置选项，再注册环境回调——核心会在 retro_set_environment
        // 期间注册选项默认值（不覆盖已有预置键），随后 init 生效
        *PIXEL_FORMAT.lock().unwrap() = PIXEL_XRGB8888;
        *ROTATION.lock().unwrap() = 0;
        *FRAME_TIME_CALLBACK.lock().unwrap() = None;
        *CURRENT_PROFILE.lock().unwrap() = profile.id.to_owned();
        seed_core_options(profile);
        set_environment(environment);
        set_video(video_refresh);
        set_audio(audio_sample);
        set_audio_batch(audio_sample_batch);
        set_poll(input_poll);
        set_state(input_state);
        init();
        let fallback_extension = profile.extensions.first().copied().unwrap_or("rom");
        Ok(Self {
            library,
            deinit,
            unload_game,
            run,
            reset,
            identity,
            serialize_size,
            serialize,
            unserialize,
            load_game,
            get_av_info,
            set_controller_port,
            init,
            java_started: false,
            rom: Vec::new(),
            rom_path: CString::new(format!("legal-rom.{fallback_extension}")).unwrap(),
            game_loaded: false,
            profile_id: profile.id.to_owned(),
            initial_options: options().lock().unwrap().clone(),
            video_settings: (*PIXEL_FORMAT.lock().unwrap(), *ROTATION.lock().unwrap()),
            validator: profile.validator,
            need_fullpath: info.need_fullpath,
            av_info: None,
        })
    }

    /// 读取平台档案校验 ROM 后交给核心。校验失败的文件不会被送入核心。
    /// 超过 LAZY_ROM_LIMIT 的大镜像不整读，交给 need_fullpath 核心按路径访问。
    pub unsafe fn load_rom(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        // PS1 整盘 zip（内含 .cue/.bin）：PCSX-ReARMed 不支持直接读 zip 内
        // 光盘内容（实测 invalid CD image），先解包到缓存目录，以解出的 .cue
        // 作为实际 ROM 路径交核心（2026-12-23）。
        let path = path.as_ref();
        let extracted = if path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"))
        {
            extract_zip_disc(path).ok()
        } else {
            None
        };
        let path = extracted.as_deref().unwrap_or(path);
        let size = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
        let bytes = if size > platforms::LAZY_ROM_LIMIT {
            Vec::new()
        } else {
            std::fs::read(path).map_err(|e| e.to_string())?
        };
        self.load_prepared(path, bytes)
    }

    pub unsafe fn load_prepared(
        &mut self,
        path: impl AsRef<Path>,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        self.load_with_display(path, bytes, Default::default())
    }

    pub(crate) unsafe fn load_with_display(
        &mut self,
        path: impl AsRef<Path>,
        bytes: Vec<u8>,
        display: retrobox_video::graphics::Options,
    ) -> Result<(), String> {
        if self.game_loaded {
            self.unload_rom();
        }
        // 新一次装载：清除上一局可能留下的「核心失效」标记。
        CORE_LOST.store(false, std::sync::atomic::Ordering::Relaxed);
        // FreeJ2ME 的 retro_unload_game 只 kill 掉 java 子进程，管道与
        // booted/frameRequested 等全局状态残留；二次 retro_load_game 仍向
        // 已死的旧管道写数据 → java 端收不到游戏 → 黑屏 + 静默死亡
        // （2026-12-23 实测）。换游戏时 deinit → init 重建 java 进程与管道。
        if self.profile_id == "java" && self.java_started {
            (self.deinit)();
            (self.init)();
            self.java_started = false;
        }
        self.java_started = true;
        // 缓存核心重新装卡时恢复本平台的全局回调状态和注册默认值。
        let mut current = CURRENT_PROFILE.lock().unwrap();
        if *current != self.profile_id {
            *current = self.profile_id.clone();
            seed_core_options(platforms::profile_for(&self.profile_id).unwrap());
            let mut map = options().lock().unwrap();
            for (key, value) in &self.initial_options {
                map.entry(key.clone()).or_insert_with(|| value.clone());
            }
        }
        drop(current);
        if self.profile_id == "psp" {
            // probe() creates a temporary instance. Run only on the launch worker,
            // before PPSSPP commits to a backend. Explicit Vulkan must report errors.
            let backend = std::env::var("RETROBOX_PSP_BACKEND").unwrap_or_default();
            let vulkan = match backend.trim() {
                "vulkan" => true,
                "" | "auto" if cfg!(target_os = "macos") =>
                    retrobox_video::vulkan_frontend::probe().is_ok_and(|p| !p.devices.is_empty()),
                _ => false,
            };
            let mut map = options().lock().unwrap();
            set_psp_backend(&mut map, vulkan);
            apply_psp_options(&mut map, display);
            CORE_OPTIONS_DIRTY.store(false, std::sync::atomic::Ordering::Release);
        }
        self.activate_video();
        if self.need_fullpath {
            // need_fullpath 核心（melonDS / PPSSPP / PCSX-ReARMed 等）按规范只提供
            // 路径：镜像不驻留内存，校验用传入字节（小文件）或文件头（懒读路径）。
            let head = if bytes.is_empty() {
                use std::io::Read;
                let mut file = std::fs::File::open(path.as_ref()).map_err(|e| e.to_string())?;
                let mut head = Vec::new();
                file.take(platforms::ROM_HEAD_BYTES)
                    .read_to_end(&mut head)
                    .map_err(|e| e.to_string())?;
                head
            } else {
                bytes
            };
            // zip 归档（PS1 整盘 zip：内含 .cue/.bin）：平台识别层已按
            // 中央目录嗅探确认平台，字节头校验（PK 魔数）不适用于压缩容器，
            // 跳过校验交核心裁决（2026-12-23 实测 生化危机3.zip）。
            let is_zip = path
                .as_ref()
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case("zip"));
            if !is_zip && !(self.validator)(&head) {
                return Err("invalid ROM header".into());
            }
            self.rom = Vec::new();
        } else {
            if bytes.is_empty() {
                return Err("该核心需要整读 ROM，文件可能超过懒读上限或为空".into());
            }
            self.rom = bytes;
            if !(self.validator)(&self.rom) {
                return Err("invalid ROM header".into());
            }
        }
        self.rom_path = CString::new(path.as_ref().to_string_lossy().as_bytes())
            .map_err(|_| "ROM path contains NUL".to_owned())?;
        let game = GameInfo {
            path: self.rom_path.as_ptr(),
            // need_fullpath=true 的核心（如 melonDS）按规范只提供路径
            data: if self.need_fullpath {
                std::ptr::null()
            } else {
                self.rom.as_ptr().cast()
            },
            size: if self.need_fullpath {
                0
            } else {
                self.rom.len()
            },
            meta: std::ptr::null(),
        };
        if !(self.load_game)(&game) {
            if FORCE_VULKAN_3DS.load(std::sync::atomic::Ordering::Relaxed) {
                return Err("3DS Vulkan 初始化失败：核心未接受 Vulkan 后端（需要补丁版 citra_libretro.dylib，支持 citra_graphics_api 选项）".into());
            }
            return Err("Libretro core rejected the ROM".into());
        }
        self.game_loaded = true;
        // 阶段 2：核心在 retro_load_game 中通过 SET_HW_RENDER 请求了 Vulkan
        // context → 创建 device 并调核心的 context_reset。
        if let Err(error) = unsafe { self.start_hw_render() } {
            unsafe { (self.unload_game)() };
            self.game_loaded = false;
            clear_hw_render();
            return Err(error);
        }
        self.video_settings = (*PIXEL_FORMAT.lock().unwrap(), *ROTATION.lock().unwrap());
        if let Some(get_av_info) = self.get_av_info {
            let mut info = SystemAvInfo {
                base_width: 0,
                base_height: 0,
                max_width: 0,
                max_height: 0,
                aspect_ratio: 0.0,
                fps: 0.0,
                sample_rate: 0.0,
            };
            get_av_info(&mut info);
            self.av_info = Some(AvInfo {
                base_width: info.base_width,
                base_height: info.base_height,
                aspect_ratio: info.aspect_ratio,
                fps: info.fps,
                sample_rate: info.sample_rate,
            });
        }
        // 显式声明玩家 1 为标准 Joypad：部分移植核心（PCSX2 libretro 等）
        // 在未收到 retro_set_controller_port_device 前保持未初始化设备类型，
        // input_state 查询落空导致按键无反应（2026-12-23 PS2 实测）
        if let Some(set_controller_port) = self.set_controller_port {
            set_controller_port(0, DEVICE_JOYPAD);
        }
        Ok(())
    }

    /// 加载 ROM 后的核心时序与几何信息；核心未提供时返回 None。
    pub fn av_info(&self) -> Option<AvInfo> {
        self.av_info
    }
    // Libretro 的回调不携带核心实例，切回驻留核心时还原其显示参数。
    pub fn activate_video(&self) {
        *PIXEL_FORMAT.lock().unwrap() = self.video_settings.0;
        *ROTATION.lock().unwrap() = self.video_settings.1;
    }

    pub unsafe fn unload_rom(&mut self) {
        if self.game_loaded {
            // 卸载可能走核心的 GL 清理（Dolphin 等）：临时把我们的 context
            // 设为 current。不能用 make_current_guard —— teardown 会释放该
            // context，guard 的 Drop 若把它恢复回去就是悬垂指针（2026-12-23
            // headless probe unload 时 SEGV 定位）。这里手动保存/恢复，并跳过
            // 已被释放的 context。
            let gl = hw_render_is_gl();
            let prev = retrobox_video::gl_frontend::cgl_current();
            let ours = if gl {
                retrobox_video::gl_frontend::frontend_ctx_address()
            } else {
                0
            };
            if gl {
                retrobox_video::gl_frontend::make_current();
            }
            (self.unload_game)();
            self.stop_hw_render();
            if gl {
                if prev != 0 && prev != ours {
                    retrobox_video::gl_frontend::cgl_set(prev);
                } else {
                    retrobox_video::gl_frontend::cgl_set(0);
                }
            }
            self.game_loaded = false;
            self.av_info = None;
        }
    }

    /// 核心在 retro_load_game 中请求了 Vulkan context 时，创建前端 device 并
    /// 调用核心的 context_reset 回调（计划 §7 的顺序 3-4）。
    pub unsafe fn start_hw_render(&mut self) -> Result<(), String> {
        if !hw_render_requested() {
            return Ok(());
        }
        if hw_render_is_gl() {
            // GL 系核心（mupen64plus-next / Citra / PCSX enhanced）：headless
            // CGL context + 前端 FBO（尺寸按 av_info，几何变化由 video_refresh
            // 的实际尺寸自适应重建）。
            let Some(callback) = hw_render_callback() else {
                return Ok(());
            };
            let (w, h) = self
                .av_info
                .as_ref()
                .map(|info| (info.base_width.max(1), info.base_height.max(1)))
                .unwrap_or((320, 240));
            let core_profile = matches!(
                callback.context_type,
                RETRO_HW_CONTEXT_OPENGL_CORE | RETRO_HW_CONTEXT_OPENGLES3
            );
            let frontend = retrobox_video::gl_frontend::create(
                core_profile,
                callback.depth,
                callback.stencil,
                callback.version_major,
                callback.version_minor,
            )?;
            retrobox_video::gl_frontend::install(frontend);
            retrobox_video::gl_frontend::make_current();
            retrobox_video::gl_frontend::request_fbo_size(
                w,
                h,
                callback.depth,
                callback.stencil,
            );
            eprintln!("[gl] OpenGL hw render context ready (FBO {w}x{h})");
        } else {
            // 核心给了 context negotiation 接口时，按 libretro Vulkan 协商流程
            // 让核心的 create_device 回调建 device（PPSSPP 的 VulkanContext 由此建立）。
            let negotiation = hw_render_negotiation();
            // 核心的 create_device 回调内部就可能 GET_HW_RENDER_INTERFACE（Citra
            // 的 Vulkan swapchain 构造即取接口并调用回调）→ 先放开准入；
            // new_with_negotiation 会在调用 create_device 之前把接口装进全局槽位。
            *VULKAN_INTERFACE_READY.lock().unwrap() = true;
            // GC（Dolphin 的 Vulkan 后端）需要非空 surface 才建 libretro swapchain；
            // 其余 Vulkan 核心（PPSSPP 等）仍传 null surface 保持原行为。
            let want_surface = CURRENT_PROFILE.lock().map(|p| p.as_str() == "gc").unwrap_or(false);
            match retrobox_video::vulkan_frontend::new_with_negotiation(0b1111, negotiation, want_surface) {
                Ok(()) => {
                    if let Some(name) = retrobox_video::vulkan_frontend::installed_device_name() {
                        eprintln!("[vulkan] GPU Vulkan context ready on {name}");
                    }
                }
                Err(error) => {
                    eprintln!("[vulkan] context 创建失败: {error}");
                    clear_hw_render();
                    return Err(format!("Vulkan context 创建失败: {error}"));
                }
            }
        }
        if let Some(callback) = hw_render_callback() {
            if let Some(context_reset) = callback.context_reset {
                context_reset();
            }
        }
        Ok(())
    }

    /// 卸载 / 失败回退时释放前端持有的 Vulkan 对象。
    ///
    /// 注意：PPSSPP 的 `retro_unload_game` 自己已完成 Vulkan 清理（delete ctx →
    /// ShutdownAPI → vk->DestroyDevice / DestroyInstance），而且会把 `Libretro::ctx`
    /// 置空。之后再调核心的 `context_destroy` 回调会解引用空 ctx（实测 SIGSEGV），
    /// 所以这里不再回调 context_destroy，只释放前端自己的 device / instance。
    pub unsafe fn stop_hw_render(&mut self) {
        if hw_render_is_gl() {
            retrobox_video::gl_frontend::take_frontend_and_teardown();
        } else {
            *VULKAN_INTERFACE_READY.lock().unwrap() = false;
            retrobox_video::vulkan_frontend::take_frontend();
        }
        clear_hw_render();
        callbacks().lock().unwrap().last_hw_rgba = None;
    }
    pub fn set_pointer(&self, point: Option<(i16, i16)>) {
        callbacks().lock().unwrap().pointer = point;
    }
    pub fn set_input(&self, buttons: u16) {
        callbacks().lock().unwrap().input = buttons;
    }
    pub unsafe fn run_frame(&self) -> (Option<VideoFrame>, AudioChunk) {
        let mut state = callbacks().lock().unwrap();
        state.frame = None;
        state.hw_frame = None;
        state.audio_samples.clear();
        drop(state);
        // 阶段 3：HW 帧 → 每帧在 retro_run 前把 sync index 推进到下一个槽位。
        // GL 前端：先让 headless context 在模拟线程生效。
        let _gl_guard = if hw_render_is_gl() {
            Some(retrobox_video::gl_frontend::make_current_guard())
        } else {
            None
        };
        if !hw_render_is_gl() && hw_render_requested() {
            retrobox_video::vulkan_frontend::advance_sync_index();
        }
        // 每帧上报帧时长（SET_FRAME_TIME_CALLBACK）：rust-libretro 的
        // retro_run delta 来自此回调；不调用则 ruffle 等核心不 tick。
        let frame_time = *FRAME_TIME_CALLBACK.lock().unwrap();
        if let Some(cb) = frame_time {
            if let Some(f) = cb.callback {
                f(cb.reference);
            }
        }
        // C++ 异常守卫（见 run_guard.cpp）：捕获 Citra Vulkan 的 device lost 等
        // C++ 异常 → 标记核心失效、返回空帧；前端检测到后暂停并提示，
        // 不再整个 App SIGABRT。
        if CORE_LOST.load(std::sync::atomic::Ordering::Relaxed) {
            return (None, AudioChunk { samples: Vec::new() });
        }
        if retrobox_run_guarded(self.run) == 0 {
            CORE_LOST.store(true, std::sync::atomic::Ordering::Relaxed);
            eprintln!("[core] retro_run threw a C++ exception (Vulkan device lost?) — core marked lost");
            return (None, AudioChunk { samples: Vec::new() });
        }
        let mut state = callbacks().lock().unwrap();
        let hw_frame = state.hw_frame.take();
        let audio = AudioChunk {
            samples: std::mem::take(&mut state.audio_samples),
        };
        if hw_frame.is_none() && state.frame.is_none() && hw_render_requested() {
            // PPSSPP 的 BootState::Booting 阶段（等 shader cache 的后台 pipeline
            // 编译）不会出帧；调用方会立刻再来一帧。主线程若紧循环轮询会把
            // pool worker / 编译线程饿住（实测暖 vkshadercache 时 0/600 帧，
            // 每帧让出 1ms 即可通过）。这里在「没出帧」的轮询里让出 CPU。
            drop(state);
            std::thread::sleep(std::time::Duration::from_millis(1));
            return (None, audio);
        }
        if let Some(frame) = state.frame.take() {
            drop(state);
            // PPSSPP software SwapBuffers emits blank frames during async boot.
            // Let the loader progress even when called without display pacing.
            if self.profile_id == "psp" && audio.samples.is_empty() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            return (Some(frame), audio);
        }
        // HW 帧：Vulkan 回读为 RGBA。dupe（重复上一帧）时沿用最近一次的回读结果。
        if let Some(hw) = hw_frame {
            if hw.duped {
                let last = state.last_hw_rgba.clone();
                if let Some((rgba, w, h)) = last {
                    return (
                        Some(VideoFrame {
                            width: w,
                            height: h,
                            pitch: w as usize * 4,
                            format: PixelFormat::Rgba8,
                            rotation: *ROTATION.lock().unwrap(),
                            pixels: rgba,
                        }),
                        audio,
                    );
                }
            } else if hw_render_is_gl() {
                let Some(rgba) =
                    retrobox_video::gl_frontend::read_pixels(0, hw.width, hw.height)
                else {
                    return (None, audio);
                };
                state.last_hw_rgba = Some((rgba.clone(), hw.width, hw.height));
                return (
                    Some(VideoFrame {
                        width: hw.width,
                        height: hw.height,
                        pitch: hw.width as usize * 4,
                        format: PixelFormat::Rgba8,
                        rotation: *ROTATION.lock().unwrap(),
                        pixels: rgba,
                    }),
                    audio,
                );
            } else if let Some(rb) = retrobox_video::vulkan_frontend::readback_current(hw.width, hw.height) {
                state.last_hw_rgba = Some((rb.rgba.clone(), rb.width, rb.height));
                return (
                    Some(VideoFrame {
                        width: rb.width,
                        height: rb.height,
                        pitch: rb.width as usize * 4,
                        format: PixelFormat::Rgba8,
                        rotation: *ROTATION.lock().unwrap(),
                        pixels: rb.rgba,
                    }),
                    audio,
                );
            }
            // HW 帧但回读不出图（如 PPSSPP BootState::Booting 的 SwapBuffers 路径：
            // 没有 set_image）→ 调用方会立刻再来一帧。主线程紧循环轮询会把后台
            // pipeline 编译线程饿住（实测暖 vkshadercache 时 0/600 帧；每帧让出
            // 1ms 即可恢复）。让出 CPU 给 worker。
            if hw_render_requested() {
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
        }
        (None, audio)
    }

    /// 阶段 2：上一帧 run_frame 是否收到了 HW 帧（RETRO_HW_FRAME_BUFFER_VALID）。
    /// 阶段 3 的 Vulkan image 回读消费这个标记。
    pub fn take_hw_frame(&self) -> Option<HwFrame> {
        callbacks().lock().unwrap().hw_frame.take()
    }
    pub unsafe fn restart(&self) {
        // 部分核心（mupen64plus-next）的 reset/serialize/unserialize 用
        // coroutine 的 co_switch 在调用线程上执行模拟循环迭代（可能触发
        // GL 绘制）：GL 前端的 CGL context 是线程局部 current，必须先在
        // 调用线程 make_current，否则核心在无 current context 的线程上
        // 调 GL → 空指针崩溃（2026-12-23 实测存读档 SEGV，kickoff v0.5.37）。
        let _gl_guard = if hw_render_is_gl() {
            Some(retrobox_video::gl_frontend::make_current_guard())
        } else {
            None
        };
        (self.reset)();
    }
    /// 核心是否支持即时存档（`retro_serialize_size() > 0`）。ruffle（Flash）
    /// 与 FreeJ2ME 返回 0：退出游戏时不尝试存档、直接退出；手动存档/读档
    /// 提示"核心不支持即时存档"。
    pub unsafe fn supports_save_state(&self) -> bool {
        (self.serialize_size)() > 0
    }

    pub unsafe fn serialize_state(&self) -> Result<Vec<u8>, String> {
        let _gl_guard = if hw_render_is_gl() {
            Some(retrobox_video::gl_frontend::make_current_guard())
        } else {
            None
        };
        let size = (self.serialize_size)();
        if size == 0 {
            return Err("Core does not support save states".into());
        }
        let mut data = vec![0u8; size];
        if !(self.serialize)(data.as_mut_ptr().cast(), data.len()) {
            return Err("Libretro serialization failed".into());
        }
        Ok(data)
    }
    pub unsafe fn unserialize_state(&self, data: &[u8]) -> Result<(), String> {
        let _gl_guard = if hw_render_is_gl() {
            Some(retrobox_video::gl_frontend::make_current_guard())
        } else {
            None
        };
        if !(self.unserialize)(data.as_ptr().cast(), data.len()) {
            Err("Libretro unserialization failed".into())
        } else {
            Ok(())
        }
    }
}
impl Drop for LibretroCore {
    fn drop(&mut self) {
        unsafe {
            if self.game_loaded {
                // 与 unload_rom 相同顺序：先核心 unload（PPSSPP 自己完成 Vulkan
                // 清理），再释放前端 device/instance。
                (self.unload_game)();
                self.stop_hw_render();
            }
            (self.deinit)();
        }
    }
}


// ---- libretro VFS interface（RETRO_ENVIRONMENT_GET_VFS_INTERFACE = 65581）----
// Ruffle libretro 在 retro_set_environment 里强制要求 VFS v3（缺失就 panic：
// "RETRO_ENVIRONMENT_GET_VFS_INTERFACE failed"）。这里把它映射到 std::fs，
// 只实现 ruffle storage 实际用到的操作（open/close/size/tell/seek/read/
// write/flush/remove/rename/truncate/stat/mkdir/opendir/readdir/...）。
//
// 句柄布局：Box<retro_vfs_file_handle> 显式 cast 成 *mut retro_vfs_file_handle
// （FFI 的 opaque 类型仅用于类型区分）。
const ENV_GET_VFS_INTERFACE: u32 = 65581;
const VFS_ACCESS_READ: u32 = 1;
const VFS_ACCESS_WRITE: u32 = 2;
const VFS_ACCESS_READ_WRITE: u32 = 3;
const VFS_ACCESS_UPDATE_EXISTING: u32 = 4;
const VFS_STAT_IS_VALID: u32 = 1;
const VFS_STAT_IS_DIRECTORY: u32 = 2;

pub struct VfsFile {
    file: std::fs::File,
    path: CString,
}
pub struct VfsDir {
    entries: Vec<(String, bool)>,
    cursor: usize,
    last_name: CString,
}

unsafe fn vfs_file<'a>(h: *mut retro_vfs_file_handle) -> Option<&'a mut VfsFile> {
    (h as *mut VfsFile).as_mut()
}
unsafe fn vfs_dir<'a>(h: *mut retro_vfs_dir_handle) -> Option<&'a mut VfsDir> {
    (h as *mut VfsDir).as_mut()
}
unsafe fn cpath(p: *const c_char) -> Option<std::path::PathBuf> {
    if p.is_null() {
        return None;
    }
    Some(std::path::PathBuf::from(std::ffi::OsStr::new(
        CStr::from_ptr(p).to_str().ok()?,
    )))
}

unsafe extern "C" fn vfs_get_path(h: *mut retro_vfs_file_handle) -> *const c_char {
    match vfs_file(h) {
        Some(f) => f.path.as_ptr(),
        None => std::ptr::null(),
    }
}
unsafe extern "C" fn vfs_open(
    path: *const c_char,
    mode: u32,
    _hints: u32,
) -> *mut retro_vfs_file_handle {
    let Some(p) = cpath(path) else { return std::ptr::null_mut() };
    let mut opts = std::fs::OpenOptions::new();
    match mode & (VFS_ACCESS_READ | VFS_ACCESS_WRITE) {
        VFS_ACCESS_READ => {
            opts.read(true);
        }
        VFS_ACCESS_WRITE => {
            opts.write(true);
            if mode & VFS_ACCESS_UPDATE_EXISTING == 0 {
                opts.truncate(true).create(true);
            }
        }
        VFS_ACCESS_READ_WRITE => {
            opts.read(true).write(true);
            if mode & VFS_ACCESS_UPDATE_EXISTING == 0 {
                opts.create(true);
            }
        }
        _ => return std::ptr::null_mut(),
    }
    match opts.open(&p) {
        Ok(file) => Box::into_raw(Box::new(VfsFile {
            file,
            path: CString::new(p.to_string_lossy().as_bytes()).unwrap_or_default(),
        })) as *mut retro_vfs_file_handle,
        Err(_) => std::ptr::null_mut(),
    }
}
unsafe extern "C" fn vfs_close(h: *mut retro_vfs_file_handle) -> std::ffi::c_int {
    if h.is_null() {
        return -1;
    }
    drop(Box::from_raw(h as *mut VfsFile));
    0
}
unsafe extern "C" fn vfs_size(h: *mut retro_vfs_file_handle) -> i64 {
    vfs_file(h)
        .and_then(|f| f.file.metadata().ok())
        .map(|m| m.len() as i64)
        .unwrap_or(-1)
}
unsafe extern "C" fn vfs_tell(h: *mut retro_vfs_file_handle) -> i64 {
    use std::io::Seek;
    vfs_file(h)
        .and_then(|f| f.file.stream_position().ok())
        .map(|p| p as i64)
        .unwrap_or(-1)
}
unsafe extern "C" fn vfs_seek(h: *mut retro_vfs_file_handle, offset: i64, whence: std::ffi::c_int) -> i64 {
    use std::io::{Seek, SeekFrom};
    let Some(f) = vfs_file(h) else { return -1 };
    let pos = match whence {
        0 => SeekFrom::Start(offset as u64),
        1 => SeekFrom::Current(offset),
        2 => SeekFrom::End(offset),
        _ => return -1,
    };
    match f.file.seek(pos) {
        // 成功必须返回 0 —— 这是 RetroArch VFS 实现的实际约定（libretro.h 注释
        // 写"返回新位置"与事实不符）。PPSSPP 的 filestream 包装用
        // `filestream_seek(...) != 0 ? -1 : 0` 判失败；返回新位置会让它以为
        // seek 失败 → File::GetFileSize 得 0 → "File is too small to read the
        // header."，PSP ISO 无法启动（2026-12-23 实测）。位置查询走 vfs_tell。
        Ok(_) => 0,
        Err(_) => -1,
    }
}
unsafe extern "C" fn vfs_read(
    h: *mut retro_vfs_file_handle,
    buf: *mut c_void,
    len: u64,
) -> i64 {
    use std::io::Read;
    let Some(f) = vfs_file(h) else { return -1 };
    if buf.is_null() {
        return -1;
    }
    let slice = std::slice::from_raw_parts_mut(buf as *mut u8, len as usize);
    match f.file.read(slice) {
        Ok(n) => n as i64,
        Err(_) => -1,
    }
}
unsafe extern "C" fn vfs_write(
    h: *mut retro_vfs_file_handle,
    buf: *const c_void,
    len: u64,
) -> i64 {
    use std::io::Write;
    let Some(f) = vfs_file(h) else { return -1 };
    if buf.is_null() {
        return -1;
    }
    let slice = std::slice::from_raw_parts(buf as *const u8, len as usize);
    match f.file.write(slice) {
        Ok(n) => n as i64,
        Err(_) => -1,
    }
}
unsafe extern "C" fn vfs_flush(h: *mut retro_vfs_file_handle) -> std::ffi::c_int {
    use std::io::Write;
    match vfs_file(h).and_then(|f| f.file.flush().ok()) {
        Some(_) => 0,
        None => -1,
    }
}
unsafe extern "C" fn vfs_remove(path: *const c_char) -> std::ffi::c_int {
    match cpath(path).map(|p| std::fs::remove_file(p)) {
        Some(Ok(_)) => 0,
        _ => -1,
    }
}
unsafe extern "C" fn vfs_rename(a: *const c_char, b: *const c_char) -> std::ffi::c_int {
    match (cpath(a), cpath(b)) {
        (Some(a), Some(b)) => match std::fs::rename(a, b) {
            Ok(_) => 0,
            Err(_) => -1,
        },
        _ => -1,
    }
}
unsafe extern "C" fn vfs_truncate(h: *mut retro_vfs_file_handle, len: i64) -> i64 {
    let Some(f) = vfs_file(h) else { return -1 };
    match f.file.set_len(len as u64) {
        Ok(_) => 0,
        Err(_) => -1,
    }
}
unsafe extern "C" fn vfs_stat(path: *const c_char, size: *mut i32) -> std::ffi::c_int {
    let Some(p) = cpath(path) else { return 0 };
    let Ok(meta) = std::fs::metadata(&p) else { return 0 };
    if !size.is_null() {
        *size = meta.len() as i32;
    }
    let mut flags = VFS_STAT_IS_VALID as std::ffi::c_int;
    if meta.is_dir() {
        flags |= VFS_STAT_IS_DIRECTORY as std::ffi::c_int;
    }
    flags
}
unsafe extern "C" fn vfs_mkdir(dir: *const c_char) -> std::ffi::c_int {
    let Some(p) = cpath(dir) else { return -1 };
    if p.is_dir() {
        return -2;
    }
    match std::fs::create_dir(&p) {
        Ok(_) => 0,
        Err(_) => -1,
    }
}
unsafe extern "C" fn vfs_opendir(
    dir: *const c_char,
    _include_hidden: bool,
) -> *mut retro_vfs_dir_handle {
    let Some(p) = cpath(dir) else { return std::ptr::null_mut() };
    let Ok(rd) = std::fs::read_dir(&p) else { return std::ptr::null_mut() };
    let mut entries: Vec<(String, bool)> = rd
        .filter_map(|e| e.ok())
        .map(|e| (e.file_name().to_string_lossy().into_owned(), e.file_type().map(|t| t.is_dir()).unwrap_or(false)))
        .collect();
    entries.sort();
    Box::into_raw(Box::new(VfsDir { entries, cursor: 0, last_name: CString::default() }))
        as *mut retro_vfs_dir_handle
}
unsafe extern "C" fn vfs_readdir(h: *mut retro_vfs_dir_handle) -> bool {
    let Some(d) = vfs_dir(h) else { return false };
    if d.cursor >= d.entries.len() {
        return false;
    }
    d.last_name = CString::new(d.entries[d.cursor].0.as_bytes()).unwrap_or_default();
    d.cursor += 1;
    true
}
unsafe extern "C" fn vfs_dirent_get_name(h: *mut retro_vfs_dir_handle) -> *const c_char {
    match vfs_dir(h) {
        Some(d) => d.last_name.as_ptr(),
        None => std::ptr::null(),
    }
}
unsafe extern "C" fn vfs_dirent_is_dir(h: *mut retro_vfs_dir_handle) -> bool {
    match vfs_dir(h) {
        Some(d) if d.cursor > 0 && d.cursor <= d.entries.len() => d.entries[d.cursor - 1].1,
        _ => false,
    }
}
unsafe extern "C" fn vfs_closedir(h: *mut retro_vfs_dir_handle) -> std::ffi::c_int {
    if h.is_null() {
        return -1;
    }
    drop(Box::from_raw(h as *mut VfsDir));
    0
}

#[repr(C)]
pub struct RetroVfsInterface {
    get_path: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle) -> *const c_char>,
    open: Option<unsafe extern "C" fn(*const c_char, u32, u32) -> *mut retro_vfs_file_handle>,
    close: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle) -> std::ffi::c_int>,
    size: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle) -> i64>,
    tell: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle) -> i64>,
    seek: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle, i64, std::ffi::c_int) -> i64>,
    read: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle, *mut c_void, u64) -> i64>,
    write: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle, *const c_void, u64) -> i64>,
    flush: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle) -> std::ffi::c_int>,
    remove: Option<unsafe extern "C" fn(*const c_char) -> std::ffi::c_int>,
    rename: Option<unsafe extern "C" fn(*const c_char, *const c_char) -> std::ffi::c_int>,
    truncate: Option<unsafe extern "C" fn(*mut retro_vfs_file_handle, i64) -> i64>,
    stat: Option<unsafe extern "C" fn(*const c_char, *mut i32) -> std::ffi::c_int>,
    mkdir: Option<unsafe extern "C" fn(*const c_char) -> std::ffi::c_int>,
    opendir: Option<unsafe extern "C" fn(*const c_char, bool) -> *mut retro_vfs_dir_handle>,
    readdir: Option<unsafe extern "C" fn(*mut retro_vfs_dir_handle) -> bool>,
    dirent_get_name: Option<unsafe extern "C" fn(*mut retro_vfs_dir_handle) -> *const c_char>,
    dirent_is_dir: Option<unsafe extern "C" fn(*mut retro_vfs_dir_handle) -> bool>,
    closedir: Option<unsafe extern "C" fn(*mut retro_vfs_dir_handle) -> std::ffi::c_int>,
}

static VFS_INTERFACE: RetroVfsInterface = RetroVfsInterface {
    get_path: Some(vfs_get_path),
    open: Some(vfs_open),
    close: Some(vfs_close),
    size: Some(vfs_size),
    tell: Some(vfs_tell),
    seek: Some(vfs_seek),
    read: Some(vfs_read),
    write: Some(vfs_write),
    flush: Some(vfs_flush),
    remove: Some(vfs_remove),
    rename: Some(vfs_rename),
    truncate: Some(vfs_truncate),
    stat: Some(vfs_stat),
    mkdir: Some(vfs_mkdir),
    opendir: Some(vfs_opendir),
    readdir: Some(vfs_readdir),
    dirent_get_name: Some(vfs_dirent_get_name),
    dirent_is_dir: Some(vfs_dirent_is_dir),
    closedir: Some(vfs_closedir),
};

#[repr(C)]
pub struct retro_vfs_interface_info {
    required_interface_version: u32,
    iface: *const RetroVfsInterface,
}

#[repr(C)]
pub struct retro_vfs_file_handle {
    _unused: [u8; 0],
}
#[repr(C)]
pub struct retro_vfs_dir_handle {
    _unused: [u8; 0],
}

#[cfg(test)]
mod frontend_tests {
    use retrobox_domain::platform as platforms;

    use super::*;

    /// 这些测试共享 CORE_OPTIONS / HW_RENDER / CALLBACKS 等进程级全局状态，
    /// 并行跑会互相踩（seed_core_options 会清空整张 options 表）。串行化。
    static GLOBALS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 3DS 后端默认：macOS 走 Vulkan；显式 opengl/off 退回。
    #[test]
    fn three_ds_backend_defaults_to_vulkan_on_macos_and_can_opt_out() {
        assert_eq!(three_ds_vulkan_from_env(None), cfg!(target_os = "macos"));
        assert!(three_ds_vulkan_from_env(Some("vulkan")));
        assert!(!three_ds_vulkan_from_env(Some("opengl")));
        assert!(!three_ds_vulkan_from_env(Some("off")));
        assert_eq!(three_ds_vulkan_from_env(Some("  ")), cfg!(target_os = "macos"));
    }

    /// libretro.h 的 enum retro_hw_context_type ABI 数字（v0.5.43 前
    /// OPENGL_CORE 与 OPENGLES3 写反过）。
    #[test]
    fn hw_context_enum_matches_libretro_abi() {
        assert_eq!(RETRO_HW_CONTEXT_OPENGL, 1);
        assert_eq!(RETRO_HW_CONTEXT_OPENGLES2, 2);
        assert_eq!(RETRO_HW_CONTEXT_OPENGL_CORE, 3);
        assert_eq!(RETRO_HW_CONTEXT_OPENGLES3, 4);
        assert_eq!(retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN, 6);
    }

    fn globals_guard() -> std::sync::MutexGuard<'static, ()> {
        GLOBALS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
    #[test]
    fn log_interface_writes_only_one_function_pointer() {
        let _guard = globals_guard();
        // 模拟 C 端栈上的 retro_log_callback 及其紧邻的非零数据。
        #[repr(C)]
        struct CoreBuffer {
            log: Option<LogPrintfFn>,
            guard: usize,
        }
        let mut buffer = CoreBuffer {
            log: None,
            guard: usize::MAX,
        };
        assert!(unsafe {
            environment(ENV_GET_LOG_INTERFACE, std::ptr::addr_of_mut!(buffer).cast())
        });
        assert!(buffer.log.is_some());
        assert_eq!(buffer.guard, usize::MAX);
        assert_eq!(
            std::mem::size_of::<LogCallback>(),
            std::mem::size_of::<LogPrintfFn>()
        );
    }

    #[test]
    fn ds_boot_and_touch_options() {
        let _guard = globals_guard();
        seed_core_options(platforms::profile_for("nds").unwrap());
        for (key, expected) in [
            (c"melonds_boot_directly", c"enabled"),
            (c"melonds_touch_mode", c"Touch"),
        ] {
            let mut var = Variable {
                key: key.as_ptr(),
                value: std::ptr::null(),
            };
            assert!(unsafe { environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast()) });
            assert!(!var.value.is_null());
            assert_eq!(unsafe { CStr::from_ptr(var.value) }, expected);
        }
    }

    #[test]
    fn psp_backend_defaults_and_software_override() {
        let _guard = globals_guard();
        let get = |key: &CStr| -> String {
            let mut var = Variable {
                key: key.as_ptr(),
                value: std::ptr::null(),
            };
            assert!(unsafe { environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast()) });
            assert!(!var.value.is_null());
            unsafe { CStr::from_ptr(var.value) }.to_string_lossy().into_owned()
        };
        std::env::remove_var("RETROBOX_PSP_BACKEND");
        seed_core_options(platforms::profile_for("psp").unwrap());
        assert_eq!(get(c"ppsspp_backend"), if cfg!(target_os = "macos") { "vulkan" } else { "none" });
        std::env::set_var("RETROBOX_PSP_BACKEND", "software");
        seed_core_options(platforms::profile_for("psp").unwrap());
        assert_eq!(get(c"ppsspp_backend"), "none");
        assert_eq!(get(c"ppsspp_software_rendering"), "enabled");
        assert_eq!(get(c"ppsspp_auto_frameskip"), "enabled");
        // RETROBOX_PSP_BACKEND 的显式覆盖（§12）。
        std::env::set_var("RETROBOX_PSP_BACKEND", "vulkan");
        seed_core_options(platforms::profile_for("psp").unwrap());
        assert_eq!(get(c"ppsspp_backend"), "vulkan");
        assert_eq!(get(c"ppsspp_software_rendering"), "disabled");
        assert_eq!(get(c"ppsspp_auto_frameskip"), "disabled");
        std::env::remove_var("RETROBOX_PSP_BACKEND");
        clear_hw_render();
    }

    #[test]
    fn psp_quality_matches_registered_ppsspp_values() {
        let _guard = globals_guard();
        std::env::remove_var("RETROBOX_PSP_INTERNAL_RESOLUTION");
        let mut map = HashMap::new();
        for internal in 1..=8 {
            let o = retrobox_video::graphics::Options {
                internal, anisotropy: 3, upscale: 1, msaa: 2, ..Default::default()
            };
            apply_psp_options(&mut map, o);
            let expected = format!("{}x{}", internal * 480, internal * 272);
            assert_eq!(map["ppsspp_internal_resolution"].to_bytes(), expected.as_bytes());
        }
        assert_eq!(map["ppsspp_mulitsample_level"].as_c_str(), c"x4");
        assert_eq!(map["ppsspp_texture_scaling_level"].as_c_str(), c"2x");
        assert_eq!(map["ppsspp_texture_anisotropic_filtering"].as_c_str(), c"8x");
    }

    #[test]
    fn psp_internal_resolution_is_seeded_and_updates_core_variable() {
        let _guard = globals_guard();
        std::env::set_var("RETROBOX_PSP_INTERNAL_RESOLUTION", "3x");
        seed_core_options(platforms::profile_for("psp").unwrap());
        let mut var = Variable { key: c"ppsspp_internal_resolution".as_ptr(), value: std::ptr::null() };
        assert!(unsafe { environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast()) });
        assert_eq!(unsafe { CStr::from_ptr(var.value) }, c"1440x816");
        assert!(set_internal_resolution("psp", 6).unwrap());
        assert!(poll_variable_update());
        let mut var = Variable { key: c"ppsspp_internal_resolution".as_ptr(), value: std::ptr::null() };
        assert!(unsafe { environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast()) });
        assert_eq!(unsafe { CStr::from_ptr(var.value) }, c"2880x1632");
        assert!(!set_internal_resolution("nes", 4).unwrap());
        std::env::remove_var("RETROBOX_PSP_INTERNAL_RESOLUTION");
    }

    #[test]
    fn internal_resolution_capabilities_use_real_core_values() {
        let _guard = globals_guard();
        assert_eq!(internal_resolution_option("ps1"), Some("pcsx_rearmed_scale_hires"));
        assert_eq!(internal_resolution_option("pce"), Some("pce_scaling"));
        assert_eq!(internal_resolution_option("arcade"), Some("mame2003-plus_vector_resolution"));
        assert_eq!(internal_resolution_option("nds"), None);
        seed_core_options(platforms::profile_for("ps1").unwrap());
        assert!(set_internal_resolution("ps1", 2).unwrap());
        let snapshot = core_options_snapshot().into_iter().collect::<HashMap<_, _>>();
        assert_eq!(snapshot.get("pcsx_rearmed_scale_hires"), Some(&"enabled".to_owned()));
        assert_eq!(internal_resolution_capability("pce").unwrap().values, &["auto", "lores", "hires"]);
        assert_eq!(internal_resolution_capability("arcade").unwrap().values[2], "1024x768");
        // set_internal_resolution 会置 CORE_OPTIONS_DIRTY；清掉以免影响下一个测试。
        assert!(poll_variable_update());
    }

    #[test]
    fn new_platform_internal_resolution_capabilities() {
        let _guard = globals_guard();
        // N64：mupen64plus-43screensize 的 1×–8× 档
        assert_eq!(internal_resolution_option("n64"), Some("mupen64plus-43screensize"));
        let cap = internal_resolution_capability("n64").unwrap();
        assert_eq!(cap.values.len(), 8);
        assert_eq!(cap.values[0], "320x240");
        assert_eq!(cap.values[7], "2560x1920");
        seed_core_options(platforms::profile_for("n64").unwrap());
        assert!(set_internal_resolution("n64", 4).unwrap());
        let snapshot = core_options_snapshot().into_iter().collect::<HashMap<_, _>>();
        assert_eq!(snapshot.get("mupen64plus-43screensize"), Some(&"1280x960".to_owned()));
        // Dreamcast：reicast_internal_resolution 1x/2x/4x/8x
        assert_eq!(internal_resolution_option("dreamcast"), Some("reicast_internal_resolution"));
        let cap = internal_resolution_capability("dreamcast").unwrap();
        assert_eq!(cap.values, &["1x", "2x", "4x", "8x"]);
        seed_core_options(platforms::profile_for("dreamcast").unwrap());
        assert!(set_internal_resolution("dreamcast", 3).unwrap());
        let snapshot = core_options_snapshot().into_iter().collect::<HashMap<_, _>>();
        assert_eq!(snapshot.get("reicast_internal_resolution"), Some(&"4x".to_owned()));
        // GameCube：dolphin_efb_scale 1–8（界面 internal 上限 8）
        assert_eq!(internal_resolution_option("gc"), Some("dolphin_efb_scale"));
        let cap = internal_resolution_capability("gc").unwrap();
        assert_eq!(cap.values, &["1", "2", "3", "4", "5", "6", "7", "8"]);
        seed_core_options(platforms::profile_for("gc").unwrap());
        assert!(set_internal_resolution("gc", 3).unwrap());
        let snapshot = core_options_snapshot().into_iter().collect::<HashMap<_, _>>();
        assert_eq!(snapshot.get("dolphin_efb_scale"), Some(&"3".to_owned()));
        // 其余新平台（SMS/GG/2600/WS/NGP/PC-FX/CD/32X/Saturn）没有内部分辨率选项
        for platform in ["sms", "gg", "atari2600", "wonderswan", "ngp", "pcfx", "segacd", "32x", "saturn"] {
            assert_eq!(internal_resolution_option(platform), None, "{platform}");
        }
        // 清掉 set_core_option 留下的 dirty 标志（其他测试依赖其为 false 的初值）
        assert!(poll_variable_update());
    }

    fn poll_variable_update() -> bool {
        let mut changed = false;
        assert!(unsafe {
            environment(ENV_GET_VARIABLE_UPDATE, std::ptr::addr_of_mut!(changed).cast())
        });
        changed
    }

    #[test]
    fn env_reports_dupe_and_writes_update_flag_once() {
        let _guard = globals_guard();
        let mut dupe = false;
        assert!(unsafe { environment(ENV_GET_CAN_DUPE, std::ptr::addr_of_mut!(dupe).cast()) });
        assert!(dupe);

        set_core_option("retrobox_test_option", "enabled").unwrap();
        assert!(!unsafe { environment(ENV_GET_VARIABLE_UPDATE, std::ptr::null_mut()) });
        assert!(poll_variable_update());
        let mut changed = true;
        assert!(unsafe {
            environment(ENV_GET_VARIABLE_UPDATE, std::ptr::addr_of_mut!(changed).cast())
        });
        assert!(!changed);
    }

    #[test]
    fn accepts_xrgb8888_and_rgb565_but_nothing_else() {
        let _guard = globals_guard();
        for (format, expected) in [
            (PIXEL_XRGB8888, PixelFormat::Xrgb8888),
            (PIXEL_RGB565, PixelFormat::Rgb565),
        ] {
            let mut value = format;
            assert!(unsafe {
                environment(ENV_SET_PIXEL_FORMAT, std::ptr::addr_of_mut!(value).cast())
            });
            let current = *PIXEL_FORMAT.lock().unwrap();
            assert_eq!(
                current,
                if expected == PixelFormat::Xrgb8888 {
                    PIXEL_XRGB8888
                } else {
                    PIXEL_RGB565
                }
            );
        }
        let mut unsupported = 0u32;
        assert!(!unsafe {
            environment(
                ENV_SET_PIXEL_FORMAT,
                std::ptr::addr_of_mut!(unsupported).cast(),
            )
        });
    }

    #[test]
    fn set_hw_render_accepts_vulkan_and_rejects_other_contexts() {
        let _guard = globals_guard();
        HW_RENDER_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
        use retrobox_video::vulkan_context::{RetroHwRenderCallback, RETRO_HW_CONTEXT_VULKAN};
        let mut cb = RetroHwRenderCallback::default();
        cb.context_type = RETRO_HW_CONTEXT_VULKAN;
        assert!(unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(cb).cast()) });
        assert!(hw_render_requested());
        // GL 系 context（OpenGL=1 / OpenGL Core=4）自 v0.5.33 起被接受
        let mut gl = RetroHwRenderCallback::default();
        gl.context_type = 1;
        assert!(unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(gl).cast()) });
        assert!(hw_render_requested());
        // 未知 context 类型仍拒绝
        let mut unknown = RetroHwRenderCallback::default();
        unknown.context_type = 99;
        assert!(!unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(unknown).cast()) });
        assert!(!hw_render_requested());
        clear_hw_render();
        retrobox_video::gl_frontend::take_frontend_and_teardown();
    }

    #[test]
    fn hw_render_interface_is_gated_until_context_reset() {
        let _guard = globals_guard();
        clear_hw_render();
        let mut interface: *const c_void = 0x1 as *const c_void;
        assert!(!unsafe {
            environment(ENV_GET_HW_RENDER_INTERFACE, std::ptr::addr_of_mut!(interface).cast())
        });
        assert!(interface.is_null() || interface == 0x1 as *const c_void);
    }

    #[test]
    fn preferred_hw_render_writes_vulkan_type() {
        let _guard = globals_guard();
        HW_RENDER_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
        let mut preferred = 0u32;
        let _ = unsafe {
            environment(ENV_GET_PREFERRED_HW_RENDER, std::ptr::addr_of_mut!(preferred).cast())
        };
        assert_eq!(preferred, retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN);
    }

    #[test]
    fn psp_software_override_denies_hw_render_and_explicit_vulkan_allows() {
        let _guard = globals_guard();
        std::env::set_var("RETROBOX_PSP_BACKEND", "software");
        seed_core_options(platforms::profile_for("psp").unwrap());
        // 显式软件渲染：前端不声明 preferred hw render，核心请求被拒绝
        assert!(!HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed));
        let mut preferred = 0u32;
        let answered = unsafe {
            environment(ENV_GET_PREFERRED_HW_RENDER, std::ptr::addr_of_mut!(preferred).cast())
        };
        assert!(!answered, "PSP 软件模式不应声明 preferred hw render");
        assert_eq!(preferred, 0);
        let mut cb = retrobox_video::vulkan_context::RetroHwRenderCallback::default();
        cb.context_type = retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN;
        assert!(unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(cb).cast()) } == false);

        // 显式 RETROBOX_PSP_BACKEND=vulkan：恢复准入（实验路径，保留）
        std::env::set_var("RETROBOX_PSP_BACKEND", "vulkan");
        seed_core_options(platforms::profile_for("psp").unwrap());
        std::env::remove_var("RETROBOX_PSP_BACKEND");
        assert!(HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed));
        let answered = unsafe {
            environment(ENV_GET_PREFERRED_HW_RENDER, std::ptr::addr_of_mut!(preferred).cast())
        };
        assert_eq!(preferred, retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN);
        assert!(answered || !retrobox_video::vulkan_frontend::vulkan_available());

        // 非 PSP 平台不受影响（每次 load 重置为放行）
        seed_core_options(platforms::profile_for("nes").unwrap());
        assert!(HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn hw_frame_buffer_valid_is_recognised_and_dupe_does_not_panic() {
        let _guard = globals_guard();
        HW_RENDER_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
        use retrobox_video::vulkan_context::{RetroHwRenderCallback, RETRO_HW_CONTEXT_VULKAN};
        let mut cb = RetroHwRenderCallback::default();
        cb.context_type = RETRO_HW_CONTEXT_VULKAN;
        assert!(unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(cb).cast()) });
        let valid = retrobox_video::vulkan_context::RETRO_HW_FRAME_BUFFER_VALID;
        unsafe { video_refresh(valid, 480, 272, 0) };
        let frame = callbacks().lock().unwrap().hw_frame.take().expect("hw frame recorded");
        assert_eq!((frame.width, frame.height), (480, 272));
        assert!(!frame.duped);
        unsafe { video_refresh(std::ptr::null(), 0, 0, 0) };
        let frame = callbacks().lock().unwrap().hw_frame.take().expect("dupe frame recorded");
        assert!(frame.duped);
    }


    /// VFS seek 成功必须返回 0（RetroArch 的实现约定；libretro.h 注释的"返回
    /// 新位置"与事实不符）。返回新位置会让 PPSSPP 的 filestream 包装以为 seek
    /// 失败 → GetFileSize=0 → "File is too small to read the header."。
    #[test]
    fn vfs_seek_returns_zero_on_success_and_tell_tracks_position() {
        let path = std::env::temp_dir().join(format!("retrobox-vfs-seek-{}.bin", std::process::id()));
        std::fs::write(&path, [0u8; 64]).unwrap();
        let c = std::ffi::CString::new(path.to_string_lossy().as_bytes()).unwrap();
        unsafe {
            let h = vfs_open(c.as_ptr(), VFS_ACCESS_READ, 0);
            assert!(!h.is_null());
            assert_eq!(vfs_seek(h, 0, 2), 0);
            assert_eq!(vfs_tell(h), 64);
            assert_eq!(vfs_seek(h, 8, 0), 0);
            assert_eq!(vfs_tell(h), 8);
            assert_eq!(vfs_seek(h, 4, 1), 0);
            assert_eq!(vfs_tell(h), 12);
            assert_eq!(vfs_seek(h, -1, 0), -1);
            vfs_close(h);
        }
        let _ = std::fs::remove_file(path);
    }

}
