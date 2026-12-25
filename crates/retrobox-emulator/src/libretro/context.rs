//! Libretro 会话级状态容器：收敛原散布在 callbacks / env / options 间的进程级静态变量。

use super::callbacks::CallbackState;
use super::ffi::{
    AvInfo, CoreControllerType, CoreInputDescriptor, CoreMessage, KeyboardCallbackFn,
    RetroDiskControlCallback, RetroFrameTimeCallback, SensorState, MAX_CONTROLLER_PORTS,
    NEUTRAL_SENSOR_STATE, PIXEL_XRGB8888,
};
use super::options::CoreOptionEntry;
use std::collections::{HashMap, HashSet};
use std::ffi::{c_char, CStr, CString};
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

/// 单进程内当前活跃核心会话的统一上下文（FFI 回调经 `session()` 访问）。
pub(super) struct SessionContext {
    pub(super) callbacks: Mutex<CallbackState>,
    pub(super) keyboard_callback: Mutex<Option<KeyboardCallbackFn>>,
    pub(super) frame_time_callback: Mutex<Option<RetroFrameTimeCallback>>,
    pub(super) disk_control: Mutex<Option<RetroDiskControlCallback>>,
    pub(super) system_directory: Mutex<CString>,
    pub(super) save_directory: Mutex<CString>,
    pub(super) save_directory_set: AtomicBool,
    pub(super) shutdown_requested: AtomicBool,
    pub(super) hw_shared_context: AtomicBool,
    pub(super) live_av_info: Mutex<Option<AvInfo>>,
    pub(super) last_core_message: Mutex<Option<CoreMessage>>,
    pub(super) pixel_format: Mutex<u32>,
    pub(super) rotation: Mutex<u32>,
    pub(super) hw_render: Mutex<Option<retrobox_video::vulkan_context::RetroHwRenderCallback>>,
    pub(super) hw_negotiation: Mutex<
        Option<retrobox_video::vulkan_context::RetroHwRenderContextNegotiationInterfaceVulkan>,
    >,
    pub(super) vulkan_interface_ready: Mutex<bool>,
    pub(super) metal_interface_ready: Mutex<bool>,
    pinned_cstrings: Mutex<HashSet<Box<CStr>>>,
    pub(super) port_rumble: [AtomicU32; MAX_CONTROLLER_PORTS],
    pub(super) input_descriptors: Mutex<Vec<CoreInputDescriptor>>,
    pub(super) controller_info: Mutex<[Vec<CoreControllerType>; MAX_CONTROLLER_PORTS]>,
    pub(super) sensor_enabled: [AtomicU32; MAX_CONTROLLER_PORTS],
    pub(super) sensor_values: Mutex<[SensorState; MAX_CONTROLLER_PORTS]>,
    pub(super) core_lost: AtomicBool,
    pub(super) core_language_english: AtomicBool,
    pub(super) core_option_defs: Mutex<Vec<CoreOptionEntry>>,
    pub(super) core_options: Mutex<HashMap<String, CString>>,
    pub(super) core_options_dirty: AtomicBool,
    pub(super) current_profile: Mutex<String>,
}

static SESSION: OnceLock<SessionContext> = OnceLock::new();

pub(super) fn session() -> &'static SessionContext {
    SESSION.get_or_init(|| SessionContext {
        callbacks: Mutex::new(CallbackState::default()),
        keyboard_callback: Mutex::new(None),
        frame_time_callback: Mutex::new(None),
        disk_control: Mutex::new(None),
        system_directory: Mutex::new(CString::new(".").unwrap()),
        save_directory: Mutex::new(CString::new(".").unwrap()),
        save_directory_set: AtomicBool::new(false),
        shutdown_requested: AtomicBool::new(false),
        hw_shared_context: AtomicBool::new(false),
        live_av_info: Mutex::new(None),
        last_core_message: Mutex::new(None),
        pixel_format: Mutex::new(PIXEL_XRGB8888),
        rotation: Mutex::new(0),
        hw_render: Mutex::new(None),
        hw_negotiation: Mutex::new(None),
        vulkan_interface_ready: Mutex::new(false),
        metal_interface_ready: Mutex::new(false),
        pinned_cstrings: Mutex::new(HashSet::new()),
        port_rumble: [const { AtomicU32::new(0) }; MAX_CONTROLLER_PORTS],
        input_descriptors: Mutex::new(Vec::new()),
        controller_info: Mutex::new([const { Vec::new() }; MAX_CONTROLLER_PORTS]),
        sensor_enabled: [const { AtomicU32::new(0) }; MAX_CONTROLLER_PORTS],
        sensor_values: Mutex::new([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]),
        core_lost: AtomicBool::new(false),
        core_language_english: AtomicBool::new(false),
        core_option_defs: Mutex::new(Vec::new()),
        core_options: Mutex::new(HashMap::new()),
        core_options_dirty: AtomicBool::new(false),
        current_profile: Mutex::new(String::new()),
    })
}

impl SessionContext {
    /// 将已交付给 C 核心的目录/变量字符串长期驻留，避免重新配置目录或核心选项后悬空指针（UAF）。
    pub(super) fn pin_cstr(&self, value: &CStr) -> *const c_char {
        let mut guard = self.pinned_cstrings.lock().unwrap();
        if let Some(existing) = guard.get(value) {
            return existing.as_ptr();
        }
        let boxed: Box<CStr> = value.to_owned().into_boxed_c_str();
        let ptr = boxed.as_ptr();
        guard.insert(boxed);
        ptr
    }

    pub(super) fn clear_hw_render(&self) {
        *self.hw_render.lock().unwrap() = None;
        *self.hw_negotiation.lock().unwrap() = None;
        *self.vulkan_interface_ready.lock().unwrap() = false;
        *self.metal_interface_ready.lock().unwrap() = false;
    }

    pub(super) fn reset_rumble(&self) {
        for r in &self.port_rumble {
            r.store(0, Ordering::Relaxed);
        }
    }

    pub(super) fn clear_session_env_state(&self) {
        self.shutdown_requested.store(false, Ordering::Release);
        self.hw_shared_context.store(false, Ordering::Release);
        self.clear_hw_render();
        self.reset_rumble();
        for s in &self.sensor_enabled {
            s.store(0, Ordering::Relaxed);
        }
        *self.sensor_values.lock().unwrap() = [NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS];
        self.input_descriptors.lock().unwrap().clear();
        for c in self.controller_info.lock().unwrap().iter_mut() {
            c.clear();
        }
        *self.pixel_format.lock().unwrap() = PIXEL_XRGB8888;
        *self.rotation.lock().unwrap() = 0;
        *self.keyboard_callback.lock().unwrap() = None;
        *self.frame_time_callback.lock().unwrap() = None;
        *self.disk_control.lock().unwrap() = None;
        *self.live_av_info.lock().unwrap() = None;
        *self.last_core_message.lock().unwrap() = None;
        *self.callbacks.lock().unwrap() = CallbackState::default();
    }
}
