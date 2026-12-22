#![allow(dead_code)]

use crate::platforms::PlatformProfile;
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
const ENV_GET_CORE_OPTIONS_VERSION: u32 = 52;
/// 请求前端旋转显示：0/1/2/3 = 0/90/180/270 度逆时针（libretro.h 权威定义）。
/// 街机竖屏游戏（CPS1 射击等）在核心内部横躺渲染，靠该命令告知纠正方向。
const ENV_SET_ROTATION: u32 = 1;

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
type SerializeSizeFn = unsafe extern "C" fn() -> usize;
type SerializeFn = unsafe extern "C" fn(*mut c_void, usize) -> bool;
type UnserializeFn = unsafe extern "C" fn(*const c_void, usize) -> bool;
type GetAvInfoFn = unsafe extern "C" fn(*mut SystemAvInfo);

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

#[derive(Default, Debug)]
struct CallbackState {
    frame: Option<VideoFrame>,
    audio_samples: Vec<i16>,
    input: u16,
    pointer: Option<(i16, i16)>,
}
static CALLBACKS: OnceLock<Mutex<CallbackState>> = OnceLock::new();
static SYSTEM_DIRECTORY: OnceLock<Mutex<CString>> = OnceLock::new();
static PIXEL_FORMAT: Mutex<u32> = Mutex::new(PIXEL_XRGB8888);
/// SET_ROTATION 报告的显示旋转（0-3）。逐帧打戳到 VideoFrame，由显示层转正。
static ROTATION: Mutex<u32> = Mutex::new(0);
/// 核心选项表（GET_VARIABLE）。全局共享：同一时刻只有一个活跃核心在消费选项，
/// 每次核心加载时按平台档案重置。选项 CString 常驻，保证回调返回的指针有效。
static CORE_OPTIONS: OnceLock<Mutex<HashMap<String, CString>>> = OnceLock::new();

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
    Ok(())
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

/// 按平台档案重置选项表。当前只有 melonDS 需要预置核心选项。
fn seed_core_options(profile: &PlatformProfile) {
    let mut map = options().lock().unwrap();
    map.clear();
    if profile.id == "nds" {
        for (key, value) in [
            ("melonds_boot_directly", "enabled"),
            ("melonds_touch_mode", "Touch"),
        ] {
            if let Ok(value) = CString::new(value) {
                map.insert(key.to_owned(), value);
            }
        }
    } else if profile.id == "psp" {
        // PPSSPP falls back to software rendering in the current frontend.
        // Automatic frame skipping keeps input responsive when rendering misses
        // the 60 Hz deadline.
        if let Ok(value) = CString::new("enabled") {
            map.insert("ppsspp_auto_frameskip".to_owned(), value);
        }
    }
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
        // 前端不支持运行中变更核心选项，同样不回写指针
        ENV_GET_VARIABLE_UPDATE => false,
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
        _ => false,
    }
}
unsafe extern "C" fn video_refresh(data: *const c_void, width: u32, height: u32, pitch: usize) {
    if data.is_null() || width == 0 || height == 0 {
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
    if port != 0 || device != DEVICE_JOYPAD || id >= 16 {
        return 0;
    }
    ((callbacks().lock().unwrap().input >> id) & 1) as i16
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
    validator: crate::platforms::RomValidator,
    need_fullpath: bool,
    av_info: Option<AvInfo>,
}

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
        // 先种入平台预置选项，再注册环境回调——核心会在 retro_set_environment
        // 期间注册选项默认值（不覆盖已有预置键），随后 init 生效
        *PIXEL_FORMAT.lock().unwrap() = PIXEL_XRGB8888;
        *ROTATION.lock().unwrap() = 0;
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
            rom: Vec::new(),
            rom_path: CString::new(format!("legal-rom.{fallback_extension}")).unwrap(),
            game_loaded: false,
            video_settings: (*PIXEL_FORMAT.lock().unwrap(), *ROTATION.lock().unwrap()),
            validator: profile.validator,
            need_fullpath: info.need_fullpath,
            av_info: None,
        })
    }

    /// 读取平台档案校验 ROM 后交给核心。校验失败的文件不会被送入核心。
    /// 超过 LAZY_ROM_LIMIT 的大镜像不整读，交给 need_fullpath 核心按路径访问。
    pub unsafe fn load_rom(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        let size = std::fs::metadata(path.as_ref())
            .map(|meta| meta.len())
            .unwrap_or(0);
        let bytes = if size > crate::platforms::LAZY_ROM_LIMIT {
            Vec::new()
        } else {
            std::fs::read(path.as_ref()).map_err(|e| e.to_string())?
        };
        self.load_prepared(path, bytes)
    }

    pub unsafe fn load_prepared(
        &mut self,
        path: impl AsRef<Path>,
        bytes: Vec<u8>,
    ) -> Result<(), String> {
        if self.game_loaded {
            (self.unload_game)();
            self.game_loaded = false;
            self.av_info = None;
        }
        self.activate_video();
        if self.need_fullpath {
            // need_fullpath 核心（melonDS / PPSSPP / PCSX-ReARMed 等）按规范只提供
            // 路径：镜像不驻留内存，校验用传入字节（小文件）或文件头（懒读路径）。
            let head = if bytes.is_empty() {
                use std::io::Read;
                let mut file = std::fs::File::open(path.as_ref()).map_err(|e| e.to_string())?;
                let mut head = Vec::new();
                file.take(crate::platforms::ROM_HEAD_BYTES)
                    .read_to_end(&mut head)
                    .map_err(|e| e.to_string())?;
                head
            } else {
                bytes
            };
            if !(self.validator)(&head) {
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
            return Err("Libretro core rejected the ROM".into());
        }
        self.game_loaded = true;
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
            (self.unload_game)();
            self.game_loaded = false;
            self.av_info = None;
        }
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
        state.audio_samples.clear();
        drop(state);
        (self.run)();
        let mut state = callbacks().lock().unwrap();
        (
            state.frame.take(),
            AudioChunk {
                samples: std::mem::take(&mut state.audio_samples),
            },
        )
    }
    pub unsafe fn restart(&self) {
        (self.reset)();
    }
    pub unsafe fn serialize_state(&self) -> Result<Vec<u8>, String> {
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
                (self.unload_game)();
            }
            (self.deinit)();
        }
    }
}

#[cfg(test)]
mod frontend_tests {
    use crate::platforms;

    use super::*;
    #[test]
    fn log_interface_writes_only_one_function_pointer() {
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
    fn psp_seeds_auto_frameskip_for_software_fallback() {
        seed_core_options(platforms::profile_for("psp").unwrap());
        let mut var = Variable {
            key: c"ppsspp_auto_frameskip".as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe { environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast()) });
        assert!(!var.value.is_null());
        assert_eq!(unsafe { CStr::from_ptr(var.value) }, c"enabled");
    }

    #[test]
    fn env_never_writes_core_pointers_for_dupe_and_update() {
        // 允许复制：回写 true（Gambatte 等核心视为硬性要求）
        let mut dupe = false;
        assert!(unsafe { environment(ENV_GET_CAN_DUPE, std::ptr::addr_of_mut!(dupe).cast()) });
        assert!(dupe);
        // 选项更新：返回 false 且绝不回写指针
        let mut update = true;
        assert!(!unsafe {
            environment(
                ENV_GET_VARIABLE_UPDATE,
                std::ptr::addr_of_mut!(update).cast(),
            )
        });
        assert!(update, "callback must not write the caller's pointer");
    }

    #[test]
    fn accepts_xrgb8888_and_rgb565_but_nothing_else() {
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
}
