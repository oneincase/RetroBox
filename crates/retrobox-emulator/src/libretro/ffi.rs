//! Libretro C ABI 常量、结构体布局、函数指针签名与公共视频/音频领域类型。
#![allow(dead_code)]

use std::ffi::{c_char, c_void};

pub(super) const API_VERSION: u32 = 1;
pub(super) const ENV_SET_ROTATION: u32 = 1;
pub(super) const ENV_GET_CAN_DUPE: u32 = 3;
pub(super) const ENV_SET_MESSAGE: u32 = 6;
pub(super) const ENV_SHUTDOWN: u32 = 7;
pub(super) const ENV_GET_SYSTEM_DIRECTORY: u32 = 9;
pub(super) const ENV_SET_PIXEL_FORMAT: u32 = 10;
pub(super) const ENV_SET_INPUT_DESCRIPTORS: u32 = 11;
pub(super) const ENV_SET_DISK_CONTROL_INTERFACE: u32 = 13;
pub(super) const ENV_SET_HW_RENDER: u32 = 14;
pub(super) const ENV_GET_VARIABLE: u32 = 15;
pub(super) const ENV_SET_VARIABLES: u32 = 16;
pub(super) const ENV_GET_VARIABLE_UPDATE: u32 = 17;
pub(super) const ENV_GET_RUMBLE_INTERFACE: u32 = 23;
pub(super) const ENV_GET_SENSOR_INTERFACE: u32 = 25 | 0x10000;
pub(super) const ENV_GET_LOG_INTERFACE: u32 = 27;
pub(super) const ENV_GET_CORE_ASSETS_DIRECTORY: u32 = 30;
pub(super) const ENV_GET_SAVE_DIRECTORY: u32 = 31;
pub(super) const ENV_SET_SYSTEM_AV_INFO: u32 = 32;
pub(super) const ENV_SET_CONTROLLER_INFO: u32 = 35;
pub(super) const ENV_SET_GEOMETRY: u32 = 37;
pub(super) const ENV_GET_LANGUAGE: u32 = 39;
pub(super) const ENV_GET_HW_RENDER_INTERFACE: u32 = 41 | 0x10000;
pub(super) const ENV_SET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE: u32 = 43 | 0x10000;
pub(super) const ENV_SET_HW_SHARED_CONTEXT: u32 = 44 | 0x10000;
pub(super) const ENV_GET_CORE_OPTIONS_VERSION: u32 = 52;
pub(super) const ENV_SET_CORE_OPTIONS: u32 = 53;
pub(super) const ENV_SET_CORE_OPTIONS_INTL: u32 = 54;
pub(super) const ENV_GET_PREFERRED_HW_RENDER: u32 = 56;
pub(super) const ENV_SET_DISK_CONTROL_EXT_INTERFACE: u32 = 58;
pub(super) const ENV_GET_MESSAGE_INTERFACE_VERSION: u32 = 59;
pub(super) const ENV_SET_MESSAGE_EXT: u32 = 60;
pub(super) const ENV_SET_CORE_OPTIONS_V2: u32 = 67;
pub(super) const ENV_SET_CORE_OPTIONS_V2_INTL: u32 = 68;
pub(super) const ENV_GET_HW_RENDER_CONTEXT_NEGOTIATION_INTERFACE_SUPPORT: u32 = 73 | 0x10000;

pub(super) const PIXEL_XRGB8888: u32 = 1;
pub(super) const PIXEL_RGB565: u32 = 2;
pub(super) const DEVICE_JOYPAD: u32 = 1;
pub(super) const DEVICE_MOUSE: u32 = 2;
pub(super) const DEVICE_ANALOG: u32 = 5;
pub(super) const DEVICE_POINTER: u32 = 6;
pub(super) const DEVICE_ID_JOYPAD_MASK: u32 = 256;
pub(super) const RETRO_DEVICE_ID_ANALOG_LEFT: u32 = 0;
pub(super) const RETRO_DEVICE_ID_ANALOG_RIGHT: u32 = 1;
pub(super) const RETRO_DEVICE_ID_ANALOG_BUTTON: u32 = 2;
pub(super) const RETRO_DEVICE_ID_ANALOG_X: u32 = 0;
pub(super) const RETRO_DEVICE_ID_ANALOG_Y: u32 = 1;

/// 支持最多 4 路控制器端口（满足 Wii U GamePad + Pro 1–4 人与多主机多人需求）。
pub const MAX_CONTROLLER_PORTS: usize = 4;

/// 标准化屏幕指针/触控输入（坐标以显示画面的 `[-32767, 32767]` 表示）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PointerInput {
    pub x: i16,
    pub y: i16,
    pub pressed: bool,
}

/// 单端口完整控制器输入：16 位数字按键 + 左/右真模拟摇杆（Libretro 坐标系：Y 上负下正）。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ControllerInput {
    pub buttons: u16,
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
}

/// 单端口 6 轴体感输入 `[accel_x, accel_y, accel_z, gyro_x, gyro_y, gyro_z]`
/// （加速度单位 `m/s²`，陀螺仪角速度单位 `rad/s`）。
pub type SensorState = [f32; 6];
pub const NEUTRAL_SENSOR_STATE: SensorState = [0.0, 9.81, 0.0, 0.0, 0.0, 0.0];

/// 核心经 `ENV_SET_INPUT_DESCRIPTORS` 注册的按键语义描述符。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreInputDescriptor {
    pub port: u32,
    pub device: u32,
    pub index: u32,
    pub id: u32,
    pub description: String,
}

/// 核心经 `ENV_SET_CONTROLLER_INFO` 声明的控制器设备类型。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreControllerType {
    pub desc: String,
    pub id: u32,
}

/// 核心经 `SET_MESSAGE` / `SET_MESSAGE_EXT` 报告的前端消息。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoreMessage {
    pub level: u32,
    pub text: String,
}

pub(super) const RETRO_LANGUAGE_ENGLISH: u32 = 0;
pub(super) const RETRO_LANGUAGE_CHINESE_SIMPLIFIED: u32 = 12;
pub(super) const RETRO_RUMBLE_STRONG: u32 = 0;
pub(super) const RETRO_RUMBLE_WEAK: u32 = 1;
pub(super) const RETRO_MEMORY_SAVE_RAM: u32 = 0;
pub(super) const RETRO_LOG_DEBUG: u32 = 0;
pub(super) const RETRO_LOG_INFO: u32 = 1;
pub(super) const RETRO_LOG_WARN: u32 = 2;
pub(super) const RETRO_LOG_ERROR: u32 = 3;

/// libretro.h 的 hw context 类型（与 enum retro_hw_context_type 一致：
/// OPENGL_CORE=3、OPENGLES3=4——v0.5.43 前两者写反）。
pub(super) const RETRO_HW_CONTEXT_OPENGL: u32 = 1;
pub(super) const RETRO_HW_CONTEXT_OPENGLES2: u32 = 2;
pub(super) const RETRO_HW_CONTEXT_OPENGL_CORE: u32 = 3;
pub(super) const RETRO_HW_CONTEXT_OPENGLES3: u32 = 4;
pub(super) const RETRO_HW_CONTEXT_OPENGLES_VERSION: u32 = 5;
pub(super) const RETRO_HW_CONTEXT_METAL: u32 = retrobox_video::metal_frontend::RETRO_HW_CONTEXT_METAL;

#[repr(C)]
pub(super) struct Variable {
    pub(super) key: *const c_char,
    pub(super) value: *const c_char,
}

/// retro_log_printf_t：核心侧可变参数日志回调类型。
pub(super) type LogPrintfFn = unsafe extern "C" fn(u32, *const c_char, ...);

/// struct retro_log_callback
#[repr(C)]
pub(super) struct LogCallback {
    pub(super) log: Option<LogPrintfFn>,
}

// C shim（见 src/log_shim.c 与 build.rs），Rust 无法定义可变参数 extern 函数。
unsafe extern "C" {
    pub(super) fn retrobox_log_shim(level: u32, fmt: *const c_char, ...);
}

#[repr(C)]
pub(super) struct SystemInfo {
    pub(super) library_name: *const c_char,
    pub(super) library_version: *const c_char,
    pub(super) valid_extensions: *const c_char,
    pub(super) need_fullpath: bool,
    pub(super) block_extract: bool,
    pub(super) api_version: u32,
}

#[repr(C)]
pub(super) struct GameInfo {
    pub(super) path: *const c_char,
    pub(super) data: *const c_void,
    pub(super) size: usize,
    pub(super) meta: *const c_char,
}

/// retro_game_geometry（SET_GEOMETRY），取自 Libretro ABI。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(super) struct GameGeometry {
    pub(super) base_width: u32,
    pub(super) base_height: u32,
    pub(super) max_width: u32,
    pub(super) max_height: u32,
    pub(super) aspect_ratio: f32,
}

/// retro_game_geometry + retro_system_timing，取自 Libretro ABI。
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub(super) struct SystemAvInfo {
    pub(super) base_width: u32,
    pub(super) base_height: u32,
    pub(super) max_width: u32,
    pub(super) max_height: u32,
    pub(super) aspect_ratio: f32,
    pub(super) fps: f64,
    pub(super) sample_rate: f64,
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
    /// macOS 15+ 原生 Metal 跨进程 `IOSurface` 零拷贝 ID（0 表示使用 `pixels` 内存缓冲）。
    pub io_surface_id: u32,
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

/// 硬件渲染帧的占位记录：像素不在 CPU 侧，由 Vulkan 回读（阶段 3）填充。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HwFrame {
    pub width: u32,
    pub height: u32,
    pub duped: bool,
}

pub(super) type EnvironmentFn = unsafe extern "C" fn(u32, *mut c_void) -> bool;
pub(super) type VideoFn = unsafe extern "C" fn(*const c_void, u32, u32, usize);
pub(super) type AudioFn = unsafe extern "C" fn(i16, i16);
pub(super) type AudioBatchFn = unsafe extern "C" fn(*const i16, usize) -> usize;
pub(super) type InputPollFn = unsafe extern "C" fn();
pub(super) type InputStateFn = unsafe extern "C" fn(u32, u32, u32, u32) -> i16;
pub(super) type GetSystemInfoFn = unsafe extern "C" fn(*mut SystemInfo);
pub(super) type ApiVersionFn = unsafe extern "C" fn() -> u32;
pub(super) type SetEnvironmentFn = unsafe extern "C" fn(EnvironmentFn);
pub(super) type SetVideoFn = unsafe extern "C" fn(VideoFn);
pub(super) type SetAudioFn = unsafe extern "C" fn(AudioFn);
pub(super) type SetAudioBatchFn = unsafe extern "C" fn(AudioBatchFn);
pub(super) type SetInputPollFn = unsafe extern "C" fn(InputPollFn);
pub(super) type SetInputStateFn = unsafe extern "C" fn(InputStateFn);
pub(super) type InitFn = unsafe extern "C" fn();
pub(super) type DeinitFn = unsafe extern "C" fn();
pub(super) type LoadGameFn = unsafe extern "C" fn(*const GameInfo) -> bool;
pub(super) type UnloadGameFn = unsafe extern "C" fn();
pub(super) type RunFn = unsafe extern "C" fn();
pub(super) type SerializeSizeFn = unsafe extern "C" fn() -> usize;
pub(super) type SerializeFn = unsafe extern "C" fn(*mut c_void, usize) -> bool;
pub(super) type UnserializeFn = unsafe extern "C" fn(*const c_void, usize) -> bool;
pub(super) type GetAvInfoFn = unsafe extern "C" fn(*mut SystemAvInfo);
pub(super) type SetControllerPortDeviceFn = unsafe extern "C" fn(u32, u32);
pub(super) type GetMemoryDataFn = unsafe extern "C" fn(u32) -> *mut c_void;
pub(super) type GetMemorySizeFn = unsafe extern "C" fn(u32) -> usize;

pub(super) type SetEjectStateFn = unsafe extern "C" fn(bool) -> bool;
pub(super) type GetEjectStateFn = unsafe extern "C" fn() -> bool;
pub(super) type GetImageIndexFn = unsafe extern "C" fn() -> u32;
pub(super) type SetImageIndexFn = unsafe extern "C" fn(u32) -> bool;
pub(super) type GetNumImagesFn = unsafe extern "C" fn() -> u32;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct RetroDiskControlCallback {
    pub(super) set_eject_state: Option<SetEjectStateFn>,
    pub(super) get_eject_state: Option<GetEjectStateFn>,
    pub(super) get_image_index: Option<GetImageIndexFn>,
    pub(super) set_image_index: Option<SetImageIndexFn>,
    pub(super) get_num_images: Option<GetNumImagesFn>,
    pub(super) replace_image_index: Option<unsafe extern "C" fn()>,
    pub(super) add_image_index: Option<unsafe extern "C" fn()>,
}

// C++ 异常守卫（src/run_guard.cpp）：核心的 retro_run 可能抛 C++ 异常
// （Citra Vulkan device lost → vk::DeviceLostError），跨 FFI 未捕获会 terminate
// 整个进程。守卫用 C++ try/catch 捕获并返回 0。
extern "C" {
    pub(super) fn retrobox_run_guarded(run: RunFn) -> std::ffi::c_int;
}

/// struct retro_core_option_value
#[repr(C)]
pub(super) struct CoreOptionValue {
    pub(super) value: *const c_char,
    pub(super) label: *const c_char,
}

/// struct retro_core_option_definition（SET_CORE_OPTIONS V1 元素）
#[repr(C)]
pub(super) struct CoreOptionDefinition {
    pub(super) key: *const c_char,
    pub(super) desc: *const c_char,
    pub(super) info: *const c_char,
    pub(super) values: [CoreOptionValue; 128],
    pub(super) default_value: *const c_char,
}

/// struct retro_core_options_intl（SET_CORE_OPTIONS_INTL，54）。
#[repr(C)]
pub(super) struct CoreOptionsV1Intl {
    pub(super) us: *const CoreOptionDefinition,
    pub(super) local: *const CoreOptionDefinition,
}

/// struct retro_core_option_v2_definition（SET_CORE_OPTIONS_V2 元素）
#[repr(C)]
pub(super) struct CoreOptionV2Definition {
    pub(super) key: *const c_char,
    pub(super) desc: *const c_char,
    pub(super) desc_categorized: *const c_char,
    pub(super) info: *const c_char,
    pub(super) info_categorized: *const c_char,
    pub(super) category_key: *const c_char,
    pub(super) values: [CoreOptionValue; 128],
    pub(super) default_value: *const c_char,
}

/// struct retro_core_options_v2
#[repr(C)]
pub(super) struct CoreOptionsV2 {
    pub(super) categories: *const c_void,
    pub(super) definitions: *const CoreOptionV2Definition,
}

/// struct retro_core_options_v2_intl（SET_CORE_OPTIONS_V2_INTL，68）。
/// 我们只读 `us` 的默认值（`local` 是翻译，不参与默认值）。
#[repr(C)]
pub(super) struct CoreOptionsV2Intl {
    pub(super) us: *const CoreOptionsV2,
    pub(super) local: *const CoreOptionsV2,
}

pub(super) type KeyboardCallbackFn = unsafe extern "C" fn(bool, u32, u32, u16);

#[repr(C)]
pub(super) struct RetroKeyboardCallback {
    pub(super) callback: Option<KeyboardCallbackFn>,
}

pub(super) type FrameTimeCallbackFn = unsafe extern "C" fn(i64);

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct RetroFrameTimeCallback {
    pub(super) callback: Option<FrameTimeCallbackFn>,
    pub(super) reference: i64,
}

pub(super) type SetRumbleStateFn = unsafe extern "C" fn(u32, u32, u16) -> bool;

#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct RetroRumbleInterface {
    pub(super) set_rumble_state: Option<SetRumbleStateFn>,
}

/// struct retro_message（SET_MESSAGE）
#[repr(C)]
pub(super) struct RetroMessage {
    pub(super) msg: *const c_char,
    pub(super) frames: u32,
}

/// struct retro_message_ext（SET_MESSAGE_EXT）
#[repr(C)]
pub(super) struct RetroMessageExt {
    pub(super) msg: *const c_char,
    pub(super) duration: u32,
    pub(super) priority: u32,
    pub(super) level: u32,
    pub(super) target: u32,
    pub(super) msg_type: u32,
    pub(super) progress: i8,
}

pub(super) type SetSensorStateFn = unsafe extern "C" fn(u32, u32, u32) -> bool;
pub(super) type GetSensorInputFn = unsafe extern "C" fn(u32, u32) -> f32;

/// struct retro_sensor_interface（GET_SENSOR_INTERFACE）
#[repr(C)]
#[derive(Clone, Copy)]
pub(super) struct RetroSensorInterface {
    pub(super) set_sensor_state: Option<SetSensorStateFn>,
    pub(super) get_sensor_input: Option<GetSensorInputFn>,
}

/// struct retro_input_descriptor（ENV_SET_INPUT_DESCRIPTORS）
#[repr(C)]
pub(super) struct RetroInputDescriptor {
    pub(super) port: u32,
    pub(super) device: u32,
    pub(super) index: u32,
    pub(super) id: u32,
    pub(super) description: *const c_char,
}

/// struct retro_controller_description（ENV_SET_CONTROLLER_INFO）
#[repr(C)]
pub(super) struct RetroControllerDescription {
    pub(super) desc: *const c_char,
    pub(super) id: u32,
}

/// struct retro_controller_info（ENV_SET_CONTROLLER_INFO）
#[repr(C)]
pub(super) struct RetroControllerInfo {
    pub(super) types: *const RetroControllerDescription,
    pub(super) num_types: u32,
}
