#![allow(dead_code)]

use libloading::{Library, Symbol};
use std::{
    ffi::{c_char, c_void, CStr, CString},
    path::{Path, PathBuf},
    sync::{Mutex, OnceLock},
};

const API_VERSION: u32 = 1;
const ENV_SET_PIXEL_FORMAT: u32 = 10;
const ENV_GET_SYSTEM_DIRECTORY: u32 = 9;
const ENV_GET_SAVE_DIRECTORY: u32 = 31;
const PIXEL_XRGB8888: u32 = 1;
const ENV_GET_VARIABLE: u32 = 15;
const DEVICE_POINTER: u32 = 6;
#[repr(C)]
struct Variable {
    key: *const c_char,
    value: *const c_char,
}
const DEVICE_JOYPAD: u32 = 1;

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

#[derive(Default, Debug)]
struct CallbackState {
    frame: Option<VideoFrame>,
    audio_samples: Vec<i16>,
    input: u16,
    pointer: Option<(i16, i16)>,
}
#[derive(Clone, Debug)]
pub struct VideoFrame {
    pub width: u32,
    pub height: u32,
    pub pitch: usize,
    pub pixels: Vec<u8>,
}
#[derive(Debug)]
pub struct AudioChunk {
    pub samples: Vec<i16>,
}
static CALLBACKS: OnceLock<Mutex<CallbackState>> = OnceLock::new();
static SYSTEM_DIRECTORY: OnceLock<Mutex<CString>> = OnceLock::new();
fn callbacks() -> &'static Mutex<CallbackState> {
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

unsafe extern "C" fn environment(command: u32, data: *mut c_void) -> bool {
    match command {
        ENV_GET_VARIABLE if !data.is_null() => {
            let var = &mut *data.cast::<Variable>();
            var.value = std::ptr::null();
            if var.key.is_null() {
                return false;
            }
            var.value = match CStr::from_ptr(var.key).to_bytes() {
                b"melonds_boot_directly" => c"enabled".as_ptr(),
                b"melonds_touch_mode" => c"Touch".as_ptr(),
                _ => return false,
            };
            true
        }
        ENV_SET_PIXEL_FORMAT => !data.is_null() && data.cast::<u32>().read() == PIXEL_XRGB8888,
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
    let pixels =
        std::slice::from_raw_parts(data.cast::<u8>(), pitch.saturating_mul(height as usize))
            .to_vec();
    callbacks().lock().unwrap().frame = Some(VideoFrame {
        width,
        height,
        pitch,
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

pub struct LibretroNesCore {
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
    rom: Vec<u8>,
    rom_path: CString,
    game_loaded: bool,
}

impl LibretroNesCore {
    pub unsafe fn load(path: impl AsRef<Path>) -> Result<Self, String> {
        Self::load_for_extension(path, "nes")
    }

    pub unsafe fn load_nds(path: impl AsRef<Path>) -> Result<Self, String> {
        Self::load_for_extension(path, "nds")
    }

    unsafe fn load_for_extension(
        path: impl AsRef<Path>,
        expected_extension: &str,
    ) -> Result<Self, String> {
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
        if !extensions
            .split('|')
            .any(|extension| extension == expected_extension)
        {
            return Err(format!(
                "core does not advertise {expected_extension} support: {extensions}"
            ));
        }
        let identity = if info.library_name.is_null() || info.library_version.is_null() {
            format!("libretro-{expected_extension}")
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
        set_environment(environment);
        set_video(video_refresh);
        set_audio(audio_sample);
        set_audio_batch(audio_sample_batch);
        set_poll(input_poll);
        set_state(input_state);
        init();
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
            rom: Vec::new(),
            rom_path: CString::new(format!("legal-rom.{expected_extension}")).unwrap(),
            game_loaded: false,
        })
    }
    pub unsafe fn load_rom(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        self.load_rom_with_validation(path, true)
    }

    pub unsafe fn load_nds_rom(&mut self, path: impl AsRef<Path>) -> Result<(), String> {
        self.load_rom_with_validation(path, false)
    }

    unsafe fn load_rom_with_validation(
        &mut self,
        path: impl AsRef<Path>,
        validate_nes: bool,
    ) -> Result<(), String> {
        if self.game_loaded {
            (self.unload_game)();
            self.game_loaded = false;
        }
        self.rom = std::fs::read(path.as_ref()).map_err(|e| e.to_string())?;
        if validate_nes && (self.rom.len() < 16 || &self.rom[..4] != b"NES\x1a") {
            return Err("invalid NES ROM header".into());
        }
        self.rom_path = CString::new(path.as_ref().to_string_lossy().as_bytes())
            .map_err(|_| "ROM path contains NUL".to_owned())?;
        let game = GameInfo {
            path: self.rom_path.as_ptr(),
            data: self.rom.as_ptr().cast(),
            size: self.rom.len(),
            meta: std::ptr::null(),
        };
        if !(self.load_game)(&game) {
            return Err("Libretro core rejected the ROM".into());
        }
        self.game_loaded = true;
        Ok(())
    }
    pub unsafe fn unload_rom(&mut self) {
        if self.game_loaded {
            (self.unload_game)();
            self.game_loaded = false;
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
impl Drop for LibretroNesCore {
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
    use super::*;
    #[test]
    fn ds_boot_and_touch_options() {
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
}
