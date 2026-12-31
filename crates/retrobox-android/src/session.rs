use super::{
    progress::{Command, Progress},
    StartupWindow,
};
use jni::{
    objects::{GlobalRef, JObject},
    JavaVM,
};
use retrobox_domain::save::AUTO_SLOT;
use retrobox_emulator::{
    libretro::{
        core_option_entries, port_rumble_states, set_core_language_english, set_core_option,
        set_save_directory, set_startup_progress_hook, set_system_directory,
        set_warmup_progress_hook, ControllerInput, LibretroCore, PointerInput, MAX_CONTROLLER_PORTS,
        NEUTRAL_SENSOR_STATE,
    },
    runtime::AudioOutput,
    sim_thread::SimThread,
    wiiu_packs::{pack_paths, PackSettings},
};
use retrobox_video::graphics::Profiles;
use slint::{android::AndroidApp, Rgba8Pixel, SharedPixelBuffer, Weak};
use std::{
    fs,
    io::Cursor,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const NDS_LAYOUT_PRESETS: [(&str, &str, &str); 5] = [
    ("Top/Bottom", "T/B", "上下"),
    ("Top Only", "Top", "主屏"),
    ("Bottom Only", "Btm", "副屏"),
    ("Left/Right", "L/R", "左右"),
    ("Hybrid Top", "Hyb", "主大"),
];

const THREEDS_LAYOUT_PRESETS: [(&str, &str, &str, &str); 5] = [
    ("Default Top-Bottom Screen", "Top", "T/B", "双屏"),
    ("Large Screen, Small Screen", "Top", "Big", "主大"),
    ("Single Screen Only", "Top", "Top", "上屏"),
    ("Single Screen Only", "Bottom", "Btm", "下屏"),
    ("Side by Side", "Top", "L/R", "左右"),
];

const FLASH_PAD_KEYS: [(u16, &str); 12] = [
    (1 << 4, "up"),
    (1 << 5, "down"),
    (1 << 6, "left"),
    (1 << 7, "right"),
    (1 << 0, "space"),
    (1 << 8, "z"),
    (1 << 1, "x"),
    (1 << 9, "c"),
    (1 << 10, "j"),
    (1 << 11, "k"),
    (1 << 2, "tab"),
    (1 << 3, "enter"),
];

fn wiiu_layout_label(raw: &str, en: bool) -> String {
    let v = raw.trim().to_ascii_lowercase();
    if v.contains("gamepad") || v.contains("drc") {
        "GamePad".to_owned()
    } else if v.starts_with("tv") || v == "default screen" {
        if en { "TV" } else { "电视" }.to_owned()
    } else if v.contains("both") || v.contains("separated") {
        if en { "Split" } else { "双屏" }.to_owned()
    } else if v.contains("pip") || v.contains("picture") {
        if en { "PiP" } else { "画中画" }.to_owned()
    } else if !raw.trim().is_empty() {
        raw.trim().chars().take(10).collect()
    } else if en {
        "TV/Pad".to_owned()
    } else {
        "双屏".to_owned()
    }
}

#[cfg(debug_assertions)]
static TEST_MASK: std::sync::atomic::AtomicU16 = std::sync::atomic::AtomicU16::new(0);

#[cfg(debug_assertions)]
#[unsafe(no_mangle)]
pub extern "system" fn Java_com_retrobox_GameInputInstrumentedTest_sentMask(
    _env: jni::JNIEnv<'_>,
    _class: jni::objects::JClass<'_>,
) -> i32 {
    TEST_MASK.load(Ordering::Acquire).into()
}

// Libretro callbacks are process-global, including across Activity recreation.
static POISONED: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);

pub fn monotonic_ms() -> u64 {
    static BOOT: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    BOOT.get_or_init(Instant::now).elapsed().as_millis() as u64
}

pub struct Host {
    pub(crate) root: PathBuf,
    pub(crate) vm: JavaVM,
    pub(crate) activity: GlobalRef,
    pub cancel: AtomicBool,
    pub destroyed: AtomicBool,
    pub foreground: AtomicBool,
    pub stop: AtomicBool,
    pub paused: AtomicBool,
    pub ready: AtomicBool,
    pub session_alive: AtomicBool,
    pub analog_mode: AtomicBool,
    pub fast_forward: AtomicU32,
    pub audio_volume: AtomicU32,
    pub audio_muted: AtomicBool,
    pub rumble_enabled: AtomicBool,
    pub motion_enabled: AtomicBool,
    pub stick_motion: AtomicBool,
    pub ps_swap: AtomicBool,
    pub deadzone_pct: AtomicU32,
    pub is_english: AtomicBool,
    pub hardware_pad_present: AtomicBool,
    pub fullscreen_overlay: AtomicBool,
    pub avoid_cutout: AtomicBool,
    pub auto_hide_pad: AtomicBool,
    pub screen_fill_mode: AtomicU32,
    pub floating_stick: AtomicBool,
    pub claw_shoulders: AtomicBool,
    pub chord_bridge: AtomicBool,
    pub haptic_level: AtomicU32,
    pub idle_fade: AtomicBool,
    pub pad_theme: AtomicU32,
    pub diagonal_bias: AtomicU32,
    pub perf_enabled: AtomicBool,
    pub psv_rear_touch: AtomicBool,
    pub landscape_lock: AtomicBool,
    pub turbo_armed: AtomicBool,
    pub turbo_mask: AtomicU32,
    pub flash_collapsed: AtomicBool,
    pub soft_ime_open: AtomicBool,
    pub nds_layout_idx: AtomicUsize,
    pub display_profiles: Mutex<Profiles>,
    pub display_rev: AtomicU64,
    pub viewport_phys: Mutex<(u32, u32, f32)>,
    pub ui_scale_hint: Mutex<f32>,
    pub last_frame: Mutex<Option<(u32, u32, Arc<Vec<u8>>)>>,
    pub operation: Mutex<Option<Command>>,
    pub controls: Mutex<crate::input::Controls>,
    pub input_maps: Mutex<crate::input::InputMaps>,
    pub touch_engine: Mutex<crate::pad_engine::TouchPadEngine>,
    pub solved_layout: Mutex<Option<crate::pad_spec::SolvedPadLayout>>,
    pub pad_layouts: Mutex<crate::pad_prefs::PadLayoutStore>,
    pad_save_lock: Arc<Mutex<()>>,
    pub held_vkeys: Mutex<Vec<&'static str>>,
    pub text_key_events: Mutex<Vec<(bool, String)>>,
    pub motion_cal: Mutex<crate::input::MotionCalibration>,
    pub input: Mutex<crate::input::Snapshot>,
    pub dialog_reply: Mutex<Option<std::sync::mpsc::SyncSender<Option<Vec<String>>>>>,
    pub pack_settings: Mutex<Option<PackSettings>>,
    pub pack_paths: Mutex<std::collections::HashMap<String, String>>,
    pub active_wiiu_mods: Mutex<Vec<String>>,
    pack_save_lock: Arc<Mutex<()>>,
    haptic_tx: std::sync::OnceLock<std::sync::mpsc::SyncSender<(u8, u8)>>,
    pub home_index: Mutex<crate::home_index::HomeIndex>,
    pub bios_rows_cache: Mutex<Vec<crate::library::AndroidBiosRow>>,
}

fn resolve_core(root: &Path, platform: &str, hash: &str) -> Result<(&'static str, &'static str), String> {
    let plat = crate::platforms::find(platform).ok_or("不支持的平台")?;
    if platform == "arcade" {
        let prefs = crate::library::load_prefs(root);
        let setname = crate::library::setname_for(root, platform, hash);
        Ok(crate::platforms::arcade_core_for_mode(
            setname.as_deref(),
            prefs.arcade_core,
        ))
    } else {
        Ok((plat.core_name, plat.core_lib))
    }
}

static ANDROID_SURFACE_HOST: std::sync::OnceLock<(usize, GlobalRef)> = std::sync::OnceLock::new();

#[derive(Clone, Copy)]
struct NativeWindowApi {
    from_surface: unsafe extern "C" fn(
        *mut std::ffi::c_void,
        jni::sys::jobject,
    ) -> *mut std::ffi::c_void,
    release: unsafe extern "C" fn(*mut std::ffi::c_void),
}

static NATIVE_WINDOW_API: std::sync::OnceLock<Option<NativeWindowApi>> = std::sync::OnceLock::new();

fn load_native_window_api() -> Option<NativeWindowApi> {
    *NATIVE_WINDOW_API.get_or_init(|| unsafe {
        let lib = libc::dlopen(c"libandroid.so".as_ptr(), libc::RTLD_LAZY | libc::RTLD_LOCAL);
        if lib.is_null() {
            return None;
        }
        let p_from = libc::dlsym(lib, c"ANativeWindow_fromSurface".as_ptr());
        let p_rel = libc::dlsym(lib, c"ANativeWindow_release".as_ptr());
        if p_from.is_null() || p_rel.is_null() {
            return None;
        }
        Some(NativeWindowApi {
            from_surface: std::mem::transmute(p_from),
            release: std::mem::transmute(p_rel),
        })
    })
}

unsafe extern "C" fn release_android_vulkan_window(window: *mut std::ffi::c_void, userdata: usize) {
    if !window.is_null() {
        if let Some(api) = load_native_window_api() {
            (api.release)(window);
        }
    }
    if userdata != 0 {
        let surface_ref = Box::from_raw(userdata as *mut GlobalRef);
        if let Some((vm_ptr, activity)) = ANDROID_SURFACE_HOST.get() {
            if let Ok(vm) = JavaVM::from_raw(*vm_ptr as *mut jni::sys::JavaVM) {
                if let Ok(mut env) = vm.attach_current_thread() {
                    let _ = env.call_method(
                        activity,
                        "releaseOffscreenVulkanSurface",
                        "(Landroid/view/Surface;)V",
                        &[jni::objects::JValue::Object(surface_ref.as_obj())],
                    );
                    let _ = env.exception_clear();
                }
            }
        }
        drop(surface_ref);
    }
}

fn provide_android_vulkan_window() -> Option<retrobox_video::vulkan_platform::android::AndroidWindowHandle> {
    let (vm_ptr, activity) = ANDROID_SURFACE_HOST.get()?;
    let api = load_native_window_api()?;
    let vm = unsafe { JavaVM::from_raw(*vm_ptr as *mut jni::sys::JavaVM) }.ok()?;
    let mut env = vm.attach_current_thread().ok()?;
    let val = env
        .call_method(
            activity,
            "createOffscreenVulkanSurface",
            "(II)Landroid/view/Surface;",
            &[jni::objects::JValue::Int(640), jni::objects::JValue::Int(528)],
        )
        .ok()?;
    let obj = val.l().ok()?;
    if obj.is_null() {
        let _ = env.exception_clear();
        return None;
    }
    let window = unsafe { (api.from_surface)(env.get_raw().cast(), obj.as_raw()) };
    if window.is_null() {
        let _ = env.call_method(
            activity,
            "releaseOffscreenVulkanSurface",
            "(Landroid/view/Surface;)V",
            &[jni::objects::JValue::Object(&obj)],
        );
        let _ = env.exception_clear();
        return None;
    }
    let Ok(global) = env.new_global_ref(&obj) else {
        unsafe { (api.release)(window) };
        let _ = env.call_method(
            activity,
            "releaseOffscreenVulkanSurface",
            "(Landroid/view/Surface;)V",
            &[jni::objects::JValue::Object(&obj)],
        );
        let _ = env.exception_clear();
        return None;
    };
    Some(
        retrobox_video::vulkan_platform::android::AndroidWindowHandle {
            window,
            userdata: Box::into_raw(Box::new(global)) as usize,
            release: release_android_vulkan_window,
        },
    )
}

impl Host {
    pub fn new(app: &AndroidApp) -> Result<Arc<Self>, String> {
        // Borrow AndroidApp's global only long enough to create our own reference.
        let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.map_err(|e| e.to_string())?;
        let activity = {
            let env = vm.attach_current_thread().map_err(|e| e.to_string())?;
            let raw = app.activity_as_ptr() as jni::sys::jobject;
            let borrowed = unsafe { JObject::from_raw(raw) };
            env.new_global_ref(&borrowed).map_err(|e| e.to_string())?
        };
        if ANDROID_SURFACE_HOST
            .set((vm.get_java_vm_pointer() as usize, activity.clone()))
            .is_ok()
        {
            retrobox_video::vulkan_platform::android::register_window_provider(
                provide_android_vulkan_window,
            );
            if let Ok(vm_j2me) = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) } {
                crate::j2me::register_host(vm_j2me, activity.clone());
            }
        }
        let root = app
            .internal_data_path()
            .ok_or("无法访问应用私有目录")?;
        let prefs = crate::library::load_prefs(&root);
        let display_profiles = crate::graphics::load_profiles(&root);
        let input_maps = crate::input::load_input_maps(&root);
        let pad_layouts = crate::pad_prefs::load_store(&root);
        let mut touch_engine = crate::pad_engine::TouchPadEngine::default();
        touch_engine.floating_stick = prefs.floating_stick;
        touch_engine.chord_bridge = prefs.chord_bridge;
        touch_engine.deadzone_pct = prefs.deadzone_pct;
        touch_engine.diagonal_bias = prefs.diagonal_bias;
        let mut controls = crate::input::Controls::default();
        controls.set_deadzone_pct(prefs.deadzone_pct);
        Ok(Arc::new(Self {
            root,
            vm,
            activity,
            cancel: AtomicBool::new(false),
            destroyed: AtomicBool::new(false),
            foreground: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            ready: AtomicBool::new(false),
            session_alive: AtomicBool::new(false),
            analog_mode: AtomicBool::new(true),
            fast_forward: AtomicU32::new(1),
            audio_volume: AtomicU32::new(prefs.volume.min(100).into()),
            audio_muted: AtomicBool::new(prefs.muted),
            rumble_enabled: AtomicBool::new(prefs.rumble_enabled),
            motion_enabled: AtomicBool::new(prefs.motion_enabled),
            stick_motion: AtomicBool::new(prefs.stick_motion),
            ps_swap: AtomicBool::new(prefs.ps_swap),
            deadzone_pct: AtomicU32::new(prefs.deadzone_pct.into()),
            is_english: AtomicBool::new(prefs.is_english),
            hardware_pad_present: AtomicBool::new(false),
            fullscreen_overlay: AtomicBool::new(prefs.fullscreen_overlay),
            avoid_cutout: AtomicBool::new(prefs.avoid_cutout),
            auto_hide_pad: AtomicBool::new(prefs.auto_hide_pad),
            screen_fill_mode: AtomicU32::new(prefs.screen_fill_mode.into()),
            floating_stick: AtomicBool::new(prefs.floating_stick),
            claw_shoulders: AtomicBool::new(prefs.claw_shoulders),
            chord_bridge: AtomicBool::new(prefs.chord_bridge),
            haptic_level: AtomicU32::new(prefs.haptic_level.into()),
            idle_fade: AtomicBool::new(prefs.idle_fade),
            pad_theme: AtomicU32::new(prefs.pad_theme.into()),
            diagonal_bias: AtomicU32::new(prefs.diagonal_bias.into()),
            perf_enabled: AtomicBool::new(prefs.perf_enabled),
            psv_rear_touch: AtomicBool::new(false),
            landscape_lock: AtomicBool::new(prefs.landscape),
            turbo_armed: AtomicBool::new(false),
            turbo_mask: AtomicU32::new(0),
            flash_collapsed: AtomicBool::new(false),
            soft_ime_open: AtomicBool::new(false),
            nds_layout_idx: AtomicUsize::new(0),
            display_profiles: Mutex::new(display_profiles),
            display_rev: AtomicU64::new(0),
            viewport_phys: Mutex::new((1280, 720, 2.0)),
            ui_scale_hint: Mutex::new(2.0),
            last_frame: Mutex::default(),
            operation: Mutex::default(),
            controls: Mutex::new(controls),
            input_maps: Mutex::new(input_maps),
            touch_engine: Mutex::new(touch_engine),
            solved_layout: Mutex::default(),
            pad_layouts: Mutex::new(pad_layouts),
            pad_save_lock: Arc::new(Mutex::new(())),
            held_vkeys: Mutex::default(),
            text_key_events: Mutex::default(),
            motion_cal: Mutex::default(),
            input: Mutex::default(),
            dialog_reply: Mutex::default(),
            pack_settings: Mutex::default(),
            pack_paths: Mutex::default(),
            active_wiiu_mods: Mutex::default(),
            pack_save_lock: Arc::new(Mutex::new(())),
            haptic_tx: std::sync::OnceLock::new(),
            home_index: Mutex::default(),
            bios_rows_cache: Mutex::default(),
        }))
    }

    pub fn refresh_gamepads(&self) -> Vec<(i32, String)> {
        let mut out = Vec::new();
        let Ok(mut env) = self.vm.attach_current_thread() else {
            return out;
        };
        if let Ok(arr_val) = env.call_method(&self.activity, "listGamepads", "()[Ljava/lang/String;", &[]) {
            if let Ok(obj) = arr_val.l() {
                if !obj.is_null() {
                    let arr = jni::objects::JObjectArray::from(obj);
                    if let Ok(len) = env.get_array_length(&arr) {
                        for idx in 0..len {
                            if let Ok(item) = env.get_object_array_element(&arr, idx) {
                                if !item.is_null() {
                                    let jstr = jni::objects::JString::from(item);
                                    let txt_res: Result<String, _> =
                                        env.get_string(&jstr).map(Into::into);
                                    if let Ok(txt) = txt_res {
                                        if let Some((id_str, name)) = txt.split_once('\t') {
                                            if let Ok(id) = id_str.parse::<i32>() {
                                                out.push((id, name.to_owned()));
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        let _ = env.exception_clear();
        let live_ids: Vec<i32> = out.iter().map(|(id, _)| *id).collect();
        self.controls.lock().unwrap().sync_connected_ids(&live_ids);
        out
    }

    pub fn default_dual_layout_idx(platform: &str, landscape: bool) -> usize {
        if !landscape {
            return 0;
        }
        match platform {
            "nds" => 4, // Hybrid Top（主大）
            // 3DS prebuilt Vulkan core reliably matches startup 400×480 layout without Adreno viewport crop; user can still cycle modes live.
            "3ds" => 0,
            _ => 0,
        }
    }

    pub fn initial_screen_mode_label(platform: &str, landscape: bool, english: bool) -> &'static str {
        let idx = Self::default_dual_layout_idx(platform, landscape);
        match platform {
            "wiiu" => if english { "TV" } else { "电视" },
            "3ds" => {
                let row = THREEDS_LAYOUT_PRESETS[idx % THREEDS_LAYOUT_PRESETS.len()];
                if english { row.2 } else { row.3 }
            }
            "nds" => {
                let row = NDS_LAYOUT_PRESETS[idx % NDS_LAYOUT_PRESETS.len()];
                if english { row.1 } else { row.2 }
            }
            _ => "",
        }
    }

    pub fn set_gameplay_immersive(&self, enabled: bool) {
        if let Ok(mut env) = self.vm.attach_current_thread() {
            let _ = env.call_method(
                &self.activity,
                "setGameplayImmersive",
                "(Z)V",
                &[jni::objects::JValue::Bool(u8::from(enabled))],
            );
            let _ = env.exception_clear();
        }
    }

    pub fn trigger_touch_haptic(&self, level: u8, kind: u8) {
        if level == 0 {
            return;
        }
        let tx = self.haptic_tx.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::sync_channel::<(u8, u8)>(4);
            let vm_ptr = self.vm.get_java_vm_pointer() as usize;
            let activity = self.activity.clone();
            let _ = thread::Builder::new()
                .name("retro-haptic".into())
                .spawn(move || {
                    let Ok(vm) = (unsafe { JavaVM::from_raw(vm_ptr as *mut jni::sys::JavaVM) }) else {
                        return;
                    };
                    let Ok(mut env) = vm.attach_current_thread() else {
                        return;
                    };
                    while let Ok((lvl, k)) = rx.recv() {
                        let _ = env.call_method(
                            &activity,
                            "triggerTouchHaptic",
                            "(II)V",
                            &[
                                jni::objects::JValue::Int(i32::from(lvl)),
                                jni::objects::JValue::Int(i32::from(k)),
                            ],
                        );
                        let _ = env.exception_clear();
                    }
                });
            tx
        });
        let _ = tx.try_send((level, kind));
    }

    pub fn set_system_gesture_exclusions(&self, rects: &[[i32; 4]]) {
        if let Ok(mut env) = self.vm.attach_current_thread() {
            let flat: Vec<i32> = rects.iter().flat_map(|r| r.iter().copied()).collect();
            if let Ok(jarr) = env.new_int_array(flat.len() as i32) {
                if env.set_int_array_region(&jarr, 0, &flat).is_ok() {
                    let obj: jni::objects::JObject = jarr.into();
                    let _ = env.call_method(
                        &self.activity,
                        "setSystemGestureExclusions",
                        "([I)V",
                        &[jni::objects::JValue::Object(&obj)],
                    );
                }
            }
            let _ = env.exception_clear();
        }
    }

    pub fn show_soft_input(&self, show: bool) {
        self.soft_ime_open.store(show, Ordering::Release);
        if let Ok(mut env) = self.vm.attach_current_thread() {
            let _ = env.call_method(
                &self.activity,
                "showSoftInput",
                "(Z)V",
                &[jni::objects::JValue::Bool(u8::from(show))],
            );
            let _ = env.exception_clear();
        }
    }

    pub fn query_hardware_gamepad(&self) -> bool {
        let mut present = false;
        if let Ok(mut env) = self.vm.attach_current_thread() {
            if let Ok(val) = env.call_method(&self.activity, "hasHardwareGamepad", "()Z", &[]) {
                present = val.z().unwrap_or(false);
            }
            let _ = env.exception_clear();
        }
        self.hardware_pad_present.store(present, Ordering::Release);
        present
    }

    pub fn save_pad_layouts_async(&self) {
        let snapshot = self.pad_layouts.lock().unwrap().clone();
        let root = self.root.clone();
        let lock = Arc::clone(&self.pad_save_lock);
        let _ = thread::Builder::new()
            .name("retro-pad-save".into())
            .spawn(move || {
                let _guard = lock.lock().unwrap();
                let _ = crate::pad_prefs::save_store(&root, &snapshot);
            });
    }

    pub fn trigger_rumble(&self, device_id: i32, strong: u16, weak: u16) {
        if let Ok(mut env) = self.vm.attach_current_thread() {
            let _ = env.call_method(
                &self.activity,
                "setRumble",
                "(III)V",
                &[
                    jni::objects::JValue::Int(device_id),
                    jni::objects::JValue::Int(i32::from(strong)),
                    jni::objects::JValue::Int(i32::from(weak)),
                ],
            );
            let _ = env.exception_clear();
        }
    }

    pub fn recenter_motion(&self) {
        if let Ok(mut env) = self.vm.attach_current_thread() {
            if let Ok(val) = env.call_method(&self.activity, "pollMotion", "()[F", &[]) {
                if let Ok(obj) = val.l() {
                    if !obj.is_null() {
                        let arr = jni::objects::JFloatArray::from(obj);
                        let mut buf = [0.0f32; 6];
                        if env.get_float_array_region(&arr, 0, &mut buf).is_ok() {
                            *self.motion_cal.lock().unwrap() = crate::input::MotionCalibration {
                                bias_ax: buf[0],
                                bias_ay: buf[1] - 9.81,
                                bias_az: buf[2],
                            };
                        }
                    }
                }
            }
            let _ = env.exception_clear();
        }
    }

    pub fn set_viewport(&self, logical_w: f32, logical_h: f32, scale: f32) {
        let s = if scale.is_finite() && scale > 0.5 { scale } else { 1.0 };
        let pw = (logical_w * s).round().clamp(120.0, 4096.0) as u32;
        let ph = (logical_h * s).round().clamp(120.0, 4096.0) as u32;
        *self.viewport_phys.lock().unwrap() = (pw, ph, s);
        *self.ui_scale_hint.lock().unwrap() = s;
    }

    pub fn set_speed(&self, speed: u32) {
        self.fast_forward.store(speed.clamp(1, 4), Ordering::Release);
    }

    pub fn set_volume(&self, pct: u32) {
        self.audio_volume.store(pct.min(100), Ordering::Release);
    }

    pub fn set_muted(&self, muted: bool) {
        self.audio_muted.store(muted, Ordering::Release);
    }

    pub fn set_landscape(&self, landscape: bool) {
        self.landscape_lock.store(landscape, Ordering::Release);
        if let Ok(mut env) = self.vm.attach_current_thread() {
            let _ = env.call_method(
                &self.activity,
                "setLandscapeLocked",
                "(Z)V",
                &[jni::objects::JValue::Bool(u8::from(landscape))],
            );
            let _ = env.exception_clear();
        }
    }

    fn refresh_snapshot_for_capture(&self) -> Option<(u32, u32, Arc<Vec<u8>>)> {
        if let Some((w, h, rgba)) = crate::gles_presenter::take_snapshot() {
            let guard = (w, h, rgba.clone());
            *self.last_frame.lock().unwrap() = Some((w, h, rgba));
            return Some(guard);
        }
        crate::gles_presenter::request_snapshot();
        for _ in 0..12 {
            thread::sleep(Duration::from_millis(10));
            if let Some((w, h, rgba)) = crate::gles_presenter::take_snapshot() {
                let guard = (w, h, rgba.clone());
                *self.last_frame.lock().unwrap() = Some((w, h, rgba));
                return Some(guard);
            }
        }
        self.last_frame.lock().unwrap().clone()
    }

    pub fn capture_screenshot(&self, title: &str) -> Result<String, String> {
        let frame = self
            .refresh_snapshot_for_capture()
            .ok_or_else(|| "尚未渲染出有效画面，无法截图".to_owned())?;
        let (w, h, rgba) = frame;
        let img = image::RgbaImage::from_raw(w, h, (*rgba).clone())
            .ok_or_else(|| "截图画面尺寸无效".to_owned())?;
        let mut png = Vec::new();
        image::DynamicImage::ImageRgba8(img)
            .write_to(&mut Cursor::new(&mut png), image::ImageFormat::Png)
            .map_err(|_| "PNG 编码失败".to_owned())?;
        let safe_title: String = title
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .take(24)
            .collect();
        let stem = if safe_title.is_empty() {
            "RetroBox"
        } else {
            safe_title.as_str()
        };
        let ts = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_secs();
        let file_name = format!("RetroBox_{stem}_{ts}.png");
        let mut env = self.vm.attach_current_thread().map_err(|e| e.to_string())?;
        let name_j = env.new_string(&file_name).map_err(|e| e.to_string())?;
        let bytes_j = env.byte_array_from_slice(&png).map_err(|e| e.to_string())?;
        let saved = env
            .call_method(
                &self.activity,
                "saveScreenshot",
                "(Ljava/lang/String;[B)Ljava/lang/String;",
                &[
                    jni::objects::JValue::Object(&name_j),
                    jni::objects::JValue::Object(&bytes_j),
                ],
            )
            .and_then(|v| v.l())
            .map_err(|e| {
                let _ = env.exception_clear();
                format!("保存截图失败: {e}")
            })?;
        let jstr = jni::objects::JString::from(saved);
        let rel: String = env.get_string(&jstr).map_err(|e| e.to_string())?.into();
        Ok(format!("已保存截图：{rel}"))
    }

    pub fn capture_cover(&self, platform: &str, hash: &str) -> Result<Vec<u8>, String> {
        let frame = self
            .refresh_snapshot_for_capture()
            .ok_or_else(|| "尚未渲染出有效画面，无法设为封面".to_owned())?;
        let (w, h, rgba) = frame;
        crate::library::set_cover_rgba(&self.root, platform, hash, &rgba, w, h)
    }

    pub fn cycle_screen_layout(&self, platform: &str) -> String {
        let en = self.is_english.load(Ordering::Acquire);
        if platform == "wiiu" {
            let entries = core_option_entries();
            let Some(entry) = entries.into_iter().find(|e| e.key == "cemu_screen_layout1") else {
                return if en { "TV/Pad" } else { "双屏" }.to_owned();
            };
            let candidates: Vec<String> = entry
                .values
                .iter()
                .map(|(v, _)| v.clone())
                .filter(|v| !v.eq_ignore_ascii_case("disabled"))
                .collect();
            if candidates.is_empty() {
                return wiiu_layout_label(&entry.current_value, en);
            }
            let cur = candidates
                .iter()
                .position(|v| v == &entry.current_value)
                .unwrap_or(0);
            let next = &candidates[(cur + 1) % candidates.len()];
            if set_core_option("cemu_screen_layout1", next).is_ok() {
                wiiu_layout_label(next, en)
            } else {
                wiiu_layout_label(&entry.current_value, en)
            }
        } else if platform == "3ds" {
            let next =
                (self.nds_layout_idx.load(Ordering::Acquire) + 1) % THREEDS_LAYOUT_PRESETS.len();
            let (layout_val, swap_val, label_en, label_zh) = THREEDS_LAYOUT_PRESETS[next];
            if set_core_option("citra_layout_option", layout_val).is_ok() {
                let _ = set_core_option("citra_swap_screen", swap_val);
                self.nds_layout_idx.store(next, Ordering::Release);
                self.input.lock().unwrap().set_pointer(None);
                if en { label_en } else { label_zh }.to_owned()
            } else {
                let cur = THREEDS_LAYOUT_PRESETS
                    [self.nds_layout_idx.load(Ordering::Acquire) % THREEDS_LAYOUT_PRESETS.len()];
                if en { cur.2 } else { cur.3 }.to_owned()
            }
        } else {
            let next =
                (self.nds_layout_idx.load(Ordering::Acquire) + 1) % NDS_LAYOUT_PRESETS.len();
            let (opt_val, label_en, label_zh) = NDS_LAYOUT_PRESETS[next];
            if set_core_option("melonds_screen_layout", opt_val).is_ok() {
                self.nds_layout_idx.store(next, Ordering::Release);
                self.input.lock().unwrap().set_pointer(None);
                if en { label_en } else { label_zh }.to_owned()
            } else {
                let cur = NDS_LAYOUT_PRESETS
                    [self.nds_layout_idx.load(Ordering::Acquire) % NDS_LAYOUT_PRESETS.len()];
                if en { cur.1 } else { cur.2 }.to_owned()
            }
        }
    }

    pub fn stylus_allowed(&self, platform: &str) -> bool {
        let idx = self.nds_layout_idx.load(Ordering::Acquire);
        let cemu_layout = if platform == "wiiu" {
            core_option_entries()
                .into_iter()
                .find(|e| e.key == "cemu_screen_layout1")
                .map(|e| e.current_value)
                .unwrap_or_default()
        } else {
            String::new()
        };
        crate::input::stylus_allowed_for_layout(platform, idx, &cemu_layout)
    }

    pub fn update_wiiu_pack_option(&self, key: &str, value: &str) -> Result<(), String> {
        let entries = core_option_entries();
        let snapshot = {
            let mut guard = self.pack_settings.lock().unwrap();
            if let Some(packs) = guard.as_mut() {
                Some(packs.stage_change(key, value, &entries)?)
            } else {
                None
            }
        };
        if let Some((path, map)) = snapshot {
            let lock = Arc::clone(&self.pack_save_lock);
            let _ = std::thread::Builder::new()
                .name("retro-pack-save".into())
                .spawn(move || {
                    let _guard = lock.lock().unwrap();
                    let _ = PackSettings::write_snapshot(&path, &map);
                });
        }
        Ok(())
    }

    pub fn reset_wiiu_pack_options(&self) {
        let snapshot = self
            .pack_settings
            .lock()
            .unwrap()
            .as_mut()
            .and_then(PackSettings::stage_reset);
        if let Some((path, map)) = snapshot {
            let lock = Arc::clone(&self.pack_save_lock);
            let _ = std::thread::Builder::new()
                .name("retro-pack-save".into())
                .spawn(move || {
                    let _guard = lock.lock().unwrap();
                    let _ = PackSettings::write_snapshot(&path, &map);
                });
        }
    }

    pub fn mark_poisoned() {
        POISONED.store(true, Ordering::Release);
    }

    pub fn start(
        self: &Arc<Self>,
        ui: Weak<StartupWindow>,
        platform: String,
        hash: String,
        ext: String,
        index: usize,
        slot: i32,
    ) -> Result<(), String> {
        if BUSY.swap(true, Ordering::AcqRel) {
            return Err("上一局正在关闭，请稍后重试".into());
        }
        if POISONED.load(Ordering::Acquire) {
            BUSY.store(false, Ordering::Release);
            return Err("核心关闭超时，请重启应用".into());
        }
        self.operation.lock().unwrap().take();
        self.last_frame.lock().unwrap().take();
        self.fast_forward.store(1, Ordering::Release);
        self.paused.store(false, Ordering::Release);
        self.stop.store(false, Ordering::Release);
        self.session_alive.store(true, Ordering::Release);
        struct SessionExitGuard {
            host: Arc<Host>,
            ui: Weak<StartupWindow>,
            disarmed: bool,
        }
        impl Drop for SessionExitGuard {
            fn drop(&mut self) {
                set_startup_progress_hook(None);
                set_warmup_progress_hook(None);
                self.host.psv_rear_touch.store(false, Ordering::Release);
                self.host.turbo_armed.store(false, Ordering::Release);
                self.host.flash_collapsed.store(false, Ordering::Release);
                self.host.touch_engine.lock().unwrap().clear_all();
                self.host.held_vkeys.lock().unwrap().clear();
                self.host.text_key_events.lock().unwrap().clear();
                self.host.set_system_gesture_exclusions(&[]);
                self.host.set_gameplay_immersive(false);
                self.host.show_soft_input(false);
                if let Ok(mut g) = self.host.pack_settings.lock() {
                    *g = None;
                }
                if let Ok(mut g) = self.host.pack_paths.lock() {
                    g.clear();
                }
                if let Ok(mut g) = self.host.active_wiiu_mods.lock() {
                    g.clear();
                }
                self.host.session_alive.store(false, Ordering::Release);
                self.host.ready.store(false, Ordering::Release);
                if let Ok(mut frame) = self.host.last_frame.lock() {
                    frame.take();
                }
                self.host.fast_forward.store(1, Ordering::Release);
                BUSY.store(false, Ordering::Release);
                if !self.disarmed {
                    let _ = self.ui.upgrade_in_event_loop(move |w| {
                        w.invoke_raw(8, 0, 0., 0.);
                        w.set_saving(false);
                        w.set_waiting(false);
                        w.set_running(false);
                        w.set_psv_rear_touch(false);
                        w.set_fast_forward(1);
                        w.set_disc_index(0);
                        w.set_disc_total(0);
                        crate::android::clear_game_frame(&w);
                        crate::android::reset_perf_hud(&w, "", "");
                        crate::android::clear_transition(&w);
                        w.set_status("游戏会话异常中断，已安全退出".into());
                    });
                }
            }
        }
        let host = self.clone();
        let pending_lib =
            Arc::new(Mutex::new(None::<retrobox_emulator::libretro::DetachedCoreLibrary>));
        let pending_lib_worker = Arc::clone(&pending_lib);
        let session_ui = ui.clone();
        let join = thread::Builder::new()
            .name("retro-session".into())
            .spawn(move || {
                std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    host.run(
                        &session_ui,
                        &platform,
                        &hash,
                        &ext,
                        index,
                        slot,
                        &pending_lib_worker,
                    )
                }))
            })
            .map_err(|e| {
                self.session_alive.store(false, Ordering::Release);
                BUSY.store(false, Ordering::Release);
                e.to_string()
            })?;
        let reaper_host = self.clone();
        let finish_session =
            move |outcome: std::thread::Result<
                std::thread::Result<Result<&'static str, String>>,
            >,
                  pending: Arc<
                Mutex<Option<retrobox_emulator::libretro::DetachedCoreLibrary>>,
            >,
                  host: Arc<Host>,
                  ui: Weak<StartupWindow>| {
                let mut guard = SessionExitGuard {
                    host,
                    ui: ui.clone(),
                    disarmed: false,
                };
                // 此时 retro-session 与 retrobox-sim 均已完全退出并跑完 bionic pthread_key 清理，
                // 再执行 dlclose 可彻底避免 Rust/C++ thread_local 析构指向已卸载共享库导致 SIGSEGV。
                let detached = pending.lock().ok().and_then(|mut g| g.take());
                drop(detached);
                let message = match outcome {
                    Ok(Ok(Ok(msg))) => msg.into(),
                    Ok(Ok(Err(e))) => e,
                    Ok(Err(_)) | Err(_) => {
                        POISONED.store(true, Ordering::Release);
                        "核心发生内部异常，已安全退出".into()
                    }
                };
                guard.disarmed = true;
                drop(guard);
                println!("RetroBox A1 closed {message}");
                let _ = ui.upgrade_in_event_loop(move |w| {
                    w.invoke_raw(8, 0, 0., 0.);
                    w.set_saving(false);
                    w.set_waiting(false);
                    w.set_running(false);
                    w.set_psv_rear_touch(false);
                    w.set_fast_forward(1);
                    w.set_disc_index(0);
                    w.set_disc_total(0);
                    crate::android::clear_game_frame(&w);
                    crate::android::reset_perf_hud(&w, "", "");
                    crate::android::finish_exit_transition_smooth(&w);
                    w.set_status(message.into());
                });
            };
        let pl2 = Arc::clone(&pending_lib);
        let ui2 = ui.clone();
        let join_slot = Arc::new(Mutex::new(Some(join)));
        let join_reaper = Arc::clone(&join_slot);
        if thread::Builder::new()
            .name("retro-reaper".into())
            .spawn(move || {
                if let Some(handle) = join_reaper.lock().ok().and_then(|mut g| g.take()) {
                    finish_session(handle.join(), pending_lib, reaper_host, ui);
                }
            })
            .is_err()
        {
            if let Some(handle) = join_slot.lock().ok().and_then(|mut g| g.take()) {
                finish_session(handle.join(), pl2, self.clone(), ui2);
            }
        }
        Ok(())
    }

    fn run(
        &self,
        ui: &Weak<StartupWindow>,
        platform: &str,
        hash: &str,
        ext: &str,
        index: usize,
        slot: i32,
        pending_lib: &Mutex<Option<retrobox_emulator::libretro::DetachedCoreLibrary>>,
    ) -> Result<&'static str, String> {
        const QUICK_LAUNCH_HASH_LIMIT: u64 = 64 * 1024 * 1024;
        let (_core_name, core_lib) = resolve_core(&self.root, platform, hash)?;
        let profile = crate::platforms::domain_profile(platform).ok_or("缺少平台档案")?;
        let badge = crate::platforms::display_badge(platform, ext);
        let rom = crate::library::rom_for(&self.root, platform, hash);
        let game_dir = self.root.join(platform).join(hash);
        let disc_bundle = game_dir.join("disc").is_dir();
        let title_bundle = game_dir.join("bundle").is_dir();
        let size = fs::metadata(&rom)
            .map_err(|_| "本地副本不可用，请重新导入")?
            .len();
        let min_bytes = if (disc_bundle && matches!(ext, "cue" | "m3u" | "ccd" | "toc" | "gdi"))
            || title_bundle
        {
            4
        } else {
            match platform {
                "nes" => 16,
                "gb" => 0x150,
                "atari2600" => 2048,
                "flash" => 16,
                "java" => 64,
                _ => 4096,
            }
        };
        if !(min_bytes..=crate::platforms::max_rom_bytes(platform)).contains(&size) {
            return Err(format!("{badge} 文件大小无效"));
        }
        // App-private sandboxes verify large disc hashes & multi-file disc/title bundles on import;
        // re-hashing >64 MiB per launch stalls startup.
        if !disc_bundle
            && !title_bundle
            && size <= QUICK_LAUNCH_HASH_LIMIT
            && retrobox_domain::save::hash_file(&rom).map_err(|_| "无法校验本地副本")? != hash
        {
            return Err("游戏内容已变化，请重新导入".into());
        }
        let saves = self.root.join("core-saves").join(platform).join(hash);
        fs::create_dir_all(&saves).map_err(|e| e.to_string())?;
        let mut env = self.vm.attach_current_thread().map_err(|e| e.to_string())?;
        if platform == "psp" {
            let ppsspp_dir = self.root.join("PPSSPP");
            let arg = env
                .new_string(ppsspp_dir.to_string_lossy().as_ref())
                .map_err(|e| e.to_string())?;
            env.call_method(
                &self.activity,
                "copyPpssppAssets",
                "(Ljava/lang/String;)V",
                &[jni::objects::JValue::Object(&arg)],
            )
            .map_err(|e| e.to_string())?;
        }
        if platform == "nds" {
            let arg = env
                .new_string(self.root.to_string_lossy().as_ref())
                .map_err(|e| e.to_string())?;
            env.call_method(
                &self.activity,
                "copyFreebiosAssets",
                "(Ljava/lang/String;)V",
                &[jni::objects::JValue::Object(&arg)],
            )
            .map_err(|e| e.to_string())?;
            self.nds_layout_idx.store(
                Self::default_dual_layout_idx("nds", self.landscape_lock.load(Ordering::Acquire)),
                Ordering::Release,
            );
        }
        if platform == "gc" {
            let dolphin_sys = self.root.join("dolphin-emu").join("Sys");
            let arg = env
                .new_string(dolphin_sys.to_string_lossy().as_ref())
                .map_err(|e| e.to_string())?;
            env.call_method(
                &self.activity,
                "copyDolphinAssets",
                "(Ljava/lang/String;)V",
                &[jni::objects::JValue::Object(&arg)],
            )
            .map_err(|e| e.to_string())?;
        }
        if matches!(platform, "3ds" | "wiiu") {
            self.nds_layout_idx.store(
                Self::default_dual_layout_idx(platform, self.landscape_lock.load(Ordering::Acquire)),
                Ordering::Release,
            );
        }
        set_system_directory(&self.root)?;
        set_save_directory(saves)?;
        let game_scope = crate::graphics::game_scope(platform, hash);
        let mut cur_display = self
            .display_profiles
            .lock()
            .unwrap()
            .effective(&game_scope, platform)
            .normalize(platform == "nds");
        let mut last_display_rev = self.display_rev.load(Ordering::Acquire);
        let mut last_ctx_gen = crate::gles_presenter::context_gen();
        let mut last_present_ts = Instant::now();
        let mut frame_processor = crate::graphics::FrameProcessor::default();
        let (launch_rom, _launch_guard) =
            crate::library::launch_rom_path(&self.root, platform, hash)?;
        set_core_language_english(self.is_english.load(Ordering::Acquire));
        // Only the pinned APK library is loaded. Detach _library so dlclose runs after both
        // retrobox-sim and retro-session finish exiting (avoids bionic pthread_key destructors calling unmapped code).
        struct CoreCleanupGuard<'a>(
            Option<LibretroCore>,
            &'a Mutex<Option<retrobox_emulator::libretro::DetachedCoreLibrary>>,
        );
        impl Drop for CoreCleanupGuard<'_> {
            fn drop(&mut self) {
                if let Some(mut core) = self.0.take() {
                    let detached = unsafe { core.unload_and_detach_library() };
                    if let Ok(mut g) = self.1.lock() {
                        *g = Some(detached);
                    }
                }
            }
        }
        self.psv_rear_touch.store(false, Ordering::Release);
        *self.pack_settings.lock().unwrap() = None;
        self.pack_paths.lock().unwrap().clear();
        let last_progress_tick = Arc::new(Mutex::new(Instant::now() - Duration::from_secs(1)));
        let ui_prog = ui.clone();
        let en_prog = self.is_english.load(Ordering::Acquire);
        let tick_prog = Arc::clone(&last_progress_tick);
        set_startup_progress_hook(Some(Box::new(move |_step, pct, detail| {
            let mut last = tick_prog.lock().unwrap();
            if pct < 80 && last.elapsed() < Duration::from_millis(200) {
                return;
            }
            *last = Instant::now();
            let text = if detail.is_empty() {
                if en_prog {
                    format!("Preparing launch… {pct}%")
                } else {
                    format!("正在准备游戏… {pct}%")
                }
            } else if en_prog {
                format!("Extracting archive {pct}% ({detail})")
            } else {
                format!("正在解包游戏镜像 {pct}%（{detail}）")
            };
            let phase_txt = if en_prog {
                if detail.is_empty() {
                    "Preparing game assets…"
                } else {
                    "Extracting & syncing image"
                }
            } else if detail.is_empty() {
                "正在准备游戏数据…"
            } else {
                "正在解包同步镜像"
            }
            .to_owned();
            let detail_txt = detail.to_owned();
            let pct_i = pct.min(100) as i32;
            let _ = ui_prog.upgrade_in_event_loop(move |w| {
                w.set_status(text.into());
                if w.get_transition_mode() != "exiting" {
                    w.set_transition_mode("launching".into());
                    w.set_transition_step(1);
                    w.set_transition_progress(pct_i);
                    w.set_transition_phase(phase_txt.into());
                    w.set_transition_detail(detail_txt.into());
                }
            });
        })));
        let ui_warm = ui.clone();
        let tick_warm = Arc::clone(&last_progress_tick);
        set_warmup_progress_hook(Some(Box::new(move |stage, done, total| {
            let mut last = tick_warm.lock().unwrap();
            if done < total && last.elapsed() < Duration::from_millis(250) {
                return;
            }
            *last = Instant::now();
            let text = if total > 0 {
                if en_prog {
                    format!("Compiling Wii U shaders {done}/{total}…")
                } else {
                    format!("正在编译 Wii U 着色器 {done}/{total}…")
                }
            } else if en_prog {
                "Compiling Wii U shaders…".to_owned()
            } else {
                "正在编译 Wii U 着色器…".to_owned()
            };
            let pct_i = if total > 0 && done <= total {
                ((u64::from(done) * 100) / u64::from(total)) as i32
            } else {
                -1
            };
            let phase_txt = if stage >= 2 {
                if en_prog {
                    "Compiling graphics pipelines"
                } else {
                    "正在编译图形管线"
                }
            } else if en_prog {
                "Warming up shaders"
            } else {
                "正在预热着色器"
            }
            .to_owned();
            let detail_txt = if total > 0 {
                format!("{done} / {total}")
            } else {
                String::new()
            };
            let step_i = if stage >= 2 { 2 } else { 1 };
            let _ = ui_warm.upgrade_in_event_loop(move |w| {
                if w.get_waiting() {
                    w.set_status(text.into());
                }
                if w.get_transition_mode() != "exiting" {
                    w.set_transition_mode("warmup".into());
                    w.set_transition_step(step_i);
                    w.set_transition_progress(pct_i);
                    w.set_transition_phase(phase_txt.into());
                    w.set_transition_detail(detail_txt.into());
                }
            });
        })));
        let wiiu_pack_store = if platform == "wiiu" {
            match PackSettings::open(&self.root.join("core-saves").join("wiiu"), &launch_rom) {
                Ok(mut settings) => {
                    if let Err(err) = settings.seed_android_botw_defaults_if_missing(&launch_rom) {
                        eprintln!("[wiiu-packs] botw defaults seed failed: {err}");
                    }
                    Some(settings)
                }
                Err(err) => {
                    eprintln!("[wiiu-packs] open failed: {err}");
                    None
                }
            }
        } else {
            None
        };
        let _wiiu_mods_guard = if platform == "wiiu" {
            let key = crate::mods::mods_storage_key(&launch_rom, hash);
            match crate::mods::stage_and_arm_for_launch(
                &self.root,
                &launch_rom,
                &key,
                &self.root.join("cache"),
            ) {
                Ok((guard, active_ids)) => {
                    *self.active_wiiu_mods.lock().unwrap() = active_ids;
                    Some(guard)
                }
                Err(err) => {
                    eprintln!("[wiiu-mods] stage failed: {err}");
                    None
                }
            }
        } else {
            None
        };
        let mut core_guard = CoreCleanupGuard(
            Some(unsafe { LibretroCore::load(core_lib, profile)? }),
            pending_lib,
        );
        if let Some(settings) = &wiiu_pack_store {
            settings.seed();
        }
        *self.pack_settings.lock().unwrap() = wiiu_pack_store;
        let core = core_guard.0.as_mut().unwrap();
        *self.last_frame.lock().unwrap() = None;
        crate::gles_presenter::reset_session();
        let identity = core.identity.clone();
        println!("RetroBox A1 ABI {identity}");
        {
            let boot_en = self.is_english.load(Ordering::Acquire);
            let _ = ui.upgrade_in_event_loop(move |w| {
                if w.get_transition_mode() != "exiting" {
                    w.set_transition_mode("launching".into());
                    w.set_transition_step(2);
                    w.set_transition_progress(-1);
                    w.set_transition_phase(
                        if boot_en {
                            "Booting core & video pipeline…"
                        } else {
                            "正在启动核心与视频管线…"
                        }
                        .into(),
                    );
                    w.set_transition_detail("".into());
                }
            });
        }
        unsafe { core.load_rom_with_display(&launch_rom, cur_display)? };
        set_startup_progress_hook(None);
        if platform == "wiiu" {
            let paths = pack_paths(&self.root, &core_option_entries());
            *self.pack_paths.lock().unwrap() = paths;
        }
        let mut last_ps1_analog = if platform == "ps1" {
            let analog = self.analog_mode.load(Ordering::Acquire);
            let _ = core.set_controller_port_device(0, if analog { 261 } else { 1 });
            analog
        } else {
            false
        };
        for p in 1..MAX_CONTROLLER_PORTS {
            let _ = core.set_controller_port_device(p as u32, 1);
        }
        let core_supports_motion =
            retrobox_emulator::keymap::core_profile(platform).supports_motion;
        let mut motion_active = core_supports_motion && self.motion_enabled.load(Ordering::Acquire);
        if motion_active {
            let _ = env.call_method(
                &self.activity,
                "setMotionEnabled",
                "(Z)V",
                &[jni::objects::JValue::Bool(1)],
            );
            let _ = env.exception_clear();
        }
        let init_dual = self.nds_layout_idx.load(Ordering::Acquire);
        if platform == "nds" {
            let _ = set_core_option("melonds_screen_layout", NDS_LAYOUT_PRESETS[init_dual % NDS_LAYOUT_PRESETS.len()].0);
        } else if platform == "3ds" {
            let p = THREEDS_LAYOUT_PRESETS[init_dual % THREEDS_LAYOUT_PRESETS.len()];
            let _ = set_core_option("citra_layout_option", p.0);
            let _ = set_core_option("citra_swap_screen", p.1);
        }
        self.set_gameplay_immersive(true);
        let (mut progress, warning) =
            Progress::open(&self.root, platform, hash, &identity, core, slot)?;
        let can_savestate = progress.supports_savestate();
        let wiiu_mode = if platform == "wiiu" {
            let en = self.is_english.load(Ordering::Acquire);
            core_option_entries()
                .into_iter()
                .find(|e| e.key == "cemu_screen_layout1")
                .map(|e| wiiu_layout_label(&e.current_value, en))
        } else {
            None
        };
        if let Some(message) = warning {
            self.paused.store(true, Ordering::Release);
            let _ = ui.upgrade_in_event_loop(move |w| {
                crate::android::clear_transition(&w);
                w.set_menu(1);
                w.set_notice(message.into());
            });
        }
        let av = core.av_info().ok_or("核心未报告音画参数")?;
        println!(
            "RetroBox A1 loaded {}x{} fps={} rate={}",
            av.base_width, av.base_height, av.fps, av.sample_rate
        );
        let sim = SimThread::spawn_with_pause(
            Arc::new(Mutex::new(core_guard.0.take().unwrap())),
            4,
            true,
        );
        let retro_session_tid = unsafe { libc::gettid() } as i32;
        let sim_tid = sim.worker_tid().unwrap_or(0);
        let mut adpf = crate::adpf::AdpfSession::try_new(
            &[retro_session_tid, sim_tid],
            crate::adpf::target_work_ns_for_fps_speed(av.fps, 1),
        );
        println!(
            "RetroBox ADPF session active={} tids=[{retro_session_tid}, {sim_tid}]",
            adpf.is_some()
        );
        let mut thermal_gov = retrobox_video::enhance::ThermalGovernor::default();
        let mut current_tier = retrobox_video::enhance::EnhanceTier::Full;
        let mut effective_display = crate::graphics::apply_thermal_tier(cur_display, current_tier, platform);
        let mut last_thermal_poll = Instant::now();
        let mut thermal_status_cur = -1i32;
        let adpf_target_budget_s = (1.0 / av.fps.clamp(15.0, 120.0)) as f32;
        let mut last_work_budget_ratio = 0.0f32;
        let init_disc = sim.disc_status();
        let init_badge = badge.to_owned();
        let init_res = if av.base_width > 0 && av.base_height > 0 {
            format!("{}×{}", av.base_width, av.base_height)
        } else {
            String::new()
        };
        let init_nearest = !cur_display.linear;
        let _ = ui.upgrade_in_event_loop(move |w| {
            w.set_fast_forward(1);
            w.set_can_savestate(can_savestate);
            if let Some(m) = wiiu_mode {
                w.set_screen_mode(m.into());
            }
            crate::android::reset_perf_hud(&w, &init_badge, &init_res);
            w.set_running_nearest(init_nearest);
            w.set_frame_display_w(0.0);
            w.set_frame_display_h(0.0);
            if let Some((idx, total)) = init_disc {
                w.set_disc_index(idx as i32);
                w.set_disc_total(total as i32);
            } else {
                w.set_disc_index(0);
                w.set_disc_total(0);
            }
        });
        let mut last_speed = 1u32;
        let mut last_vol = self.audio_volume.load(Ordering::Acquire);
        let mut last_muted = self.audio_muted.load(Ordering::Acquire);
        let pending = Arc::new(AtomicBool::new(false));
        let delivered = Arc::new(AtomicU64::new(0));
        let emulated = Arc::new(AtomicU64::new(0));
        let mut last_frame = Instant::now();
        let mut first = true;
        let mut last_render_path = "";
        let mut telemetry = crate::telemetry::SystemTelemetry::new();
        let mut audio: Option<AudioOutput> = None;
        let mut focus = false;
        let mut paused = false;
        let mut start = Instant::now();
        let mut report = 0;
        let mut baseline = None;
        let mut next_focus = start;
        let mut health_check = start;
        let mut last_callbacks = 0;
        let mut recovered = false;
        let mut last_ports = [(0u16, 0i16, 0i16, 0i16, 0i16); MAX_CONTROLLER_PORTS];
        let mut last_kb_mask = 0u16;
        let mut last_held_vkeys: Vec<&'static str> = Vec::new();
        let mut frame_tick: u64 = 0;
        let mut last_idle_faded = false;
        let mut last_stylus = None;
        let mut last_rumble = [(0u16, 0u16); MAX_CONTROLLER_PORTS];
        let mut rumble_refresh = Instant::now();
        let mut motion_was_sent = false;
        let autosave_every = Duration::from_secs(crate::platforms::autosave_interval_secs(platform));
        let mut live_res = (av.base_width, av.base_height);
        let mut periodic = Instant::now() + autosave_every;
        let mut played = false;
        let mut forced_exit = false;
        let result = (|| -> Result<(), String> {
            while !self.stop.load(Ordering::Acquire) {
                {
                    let mut op_guard = self.operation.lock().unwrap();
                    if matches!(op_guard.as_ref(), Some(Command::ForceExit))
                        || (!played && matches!(op_guard.as_ref(), Some(Command::Exit)))
                    {
                        op_guard.take();
                        forced_exit = true;
                        break;
                    }
                }
                let foreground =
                    self.foreground.load(Ordering::Acquire) && !self.paused.load(Ordering::Acquire);
                if Instant::now() >= next_focus || !foreground {
                    next_focus = Instant::now() + Duration::from_millis(80);
                    if !foreground && focus {
                        env.call_method(&self.activity, "endGameAudio", "()V", &[])
                            .map_err(|e| e.to_string())?;
                        focus = false;
                    }
                    let active = if foreground {
                        let method = if focus {
                            "gameAudioActive"
                        } else {
                            "beginGameAudio"
                        };
                        focus = true;
                        env.call_method(&self.activity, method, "()Z", &[])
                            .and_then(|v| v.z())
                            .map_err(|e| e.to_string())?
                    } else {
                        false
                    };
                    if !active && !paused {
                        let was_active = self.ready.swap(false, Ordering::AcqRel);
                        if was_active {
                            self.paused.store(true, Ordering::Release);
                        }
                        sim.set_paused(true);
                        sim.clear_ports();
                        if platform == "flash" && last_kb_mask != 0 {
                            for (bit, key) in FLASH_PAD_KEYS {
                                if last_kb_mask & bit != 0 {
                                    sim.send_keyboard_event(false, key);
                                }
                            }
                            last_kb_mask = 0;
                        }
                        if !last_held_vkeys.is_empty() {
                            for k in last_held_vkeys.drain(..) {
                                sim.send_keyboard_event(false, k);
                            }
                        }
                        self.held_vkeys.lock().unwrap().clear();
                        last_ports = [(0, 0, 0, 0, 0); MAX_CONTROLLER_PORTS];
                        last_stylus = None;
                        if last_rumble.iter().any(|&(s, w)| s > 0 || w > 0) {
                            last_rumble = [(0, 0); MAX_CONTROLLER_PORTS];
                            let _ = env.call_method(
                                &self.activity,
                                "setRumble",
                                "(III)V",
                                &[
                                    jni::objects::JValue::Int(-1),
                                    jni::objects::JValue::Int(0),
                                    jni::objects::JValue::Int(0),
                                ],
                            );
                            let _ = env.exception_clear();
                        }
                        #[cfg(debug_assertions)]
                        TEST_MASK.store(0, Ordering::Release);
                        audio.take();
                        paused = true;
                        println!("RetroBox A1 paused");
                        let _ = ui.upgrade_in_event_loop(move |w| {
                            w.invoke_raw(8, 0, 0., 0.);
                            if !was_active {
                                crate::android::clear_transition(&w);
                            }
                            if w.get_menu() == 0 && was_active {
                                w.set_menu(1);
                            }
                            w.set_waiting(!was_active);
                        });
                        if was_active && played && progress.supports_savestate() {
                            let result = progress.save(&sim, AUTO_SLOT);
                            let _ = ui.upgrade_in_event_loop(move |w| {
                                w.set_notice(
                                    result
                                        .map(|_| "已自动保存".to_string())
                                        .unwrap_or_else(|e| e)
                                        .into(),
                                );
                            });
                        }
                    }
                    if active && audio.is_none() && !self.paused.load(Ordering::Acquire) {
                        let out = AudioOutput::new();
                        last_vol = self.audio_volume.load(Ordering::Acquire);
                        last_muted = self.audio_muted.load(Ordering::Acquire);
                        out.set_volume(last_vol);
                        out.set_muted(last_muted);
                        audio = Some(out);
                        while sim.try_frame().is_some() {}
                        periodic = Instant::now() + autosave_every;
                        self.ready.store(true, Ordering::Release);
                        sim.set_paused(false);
                        paused = false;
                        start = Instant::now();
                        last_callbacks = 0;
                        health_check = start + Duration::from_secs(2);
                        last_frame = start;
                        report = 0;
                        delivered.store(0, Ordering::Relaxed);
                        emulated.store(0, Ordering::Relaxed);
                        baseline = Some((start, 0));
                        let _ = ui.upgrade_in_event_loop(|w| w.set_waiting(false));
                        println!("RetroBox A1 active");
                    }
                }
                let want_speed = self.fast_forward.load(Ordering::Acquire).clamp(1, 4);
                if want_speed != last_speed {
                    sim.set_speed(want_speed);
                    if let Some(a) = adpf.as_mut() {
                        a.update_target_ns(crate::adpf::target_work_ns_for_fps_speed(
                            av.fps,
                            want_speed,
                        ));
                    }
                    if want_speed == 1 && last_speed > 1 {
                        if let Some(a) = &audio {
                            a.flush();
                        }
                    }
                    last_speed = want_speed;
                }
                if paused {
                    let command = self.operation.lock().unwrap().take();
                    if let Some(command) = command {
                        let exiting = matches!(command, Command::Exit | Command::ForceExit);
                        let saved = matches!(command, Command::Save(_));
                        let restarted = matches!(command, Command::Restart);
                        let cycled = matches!(command, Command::CycleDisc);
                        let effective = if matches!(command, Command::Exit) && !played {
                            Command::ForceExit
                        } else {
                            command
                        };
                        let is_force = matches!(effective, Command::ForceExit);
                        if exiting {
                            let exit_en = self.is_english.load(Ordering::Acquire);
                            let _ = ui.upgrade_in_event_loop(move |w| {
                                crate::android::begin_exit_transition(
                                    &w,
                                    1,
                                    55,
                                    if exit_en {
                                        "Flushing save data to storage…"
                                    } else {
                                        "正在写入存档并校验落盘…"
                                    },
                                    "",
                                );
                            });
                        }
                        let result = progress.execute(&sim, effective);
                        if exiting && result.is_ok() {
                            let exit_en = self.is_english.load(Ordering::Acquire);
                            let _ = ui.upgrade_in_event_loop(move |w| {
                                crate::android::begin_exit_transition(
                                    &w,
                                    2,
                                    85,
                                    if exit_en {
                                        "Releasing core & audio…"
                                    } else {
                                        "正在安全释放核心与音频…"
                                    },
                                    "",
                                );
                            });
                            forced_exit = is_force;
                            break;
                        }
                        if exiting && result.is_err() {
                            let _ = ui.upgrade_in_event_loop(move |w| {
                                crate::android::clear_transition(&w);
                            });
                        }
                        if restarted && result.is_ok() {
                            self.input.lock().unwrap().update_full(0, 0, 0, 0, 0, true);
                            if let Some(a) = &audio {
                                a.flush();
                            }
                        }
                        let updated_slots = (saved && result.is_ok())
                            .then(|| super::catalog::slot_flags(&self.root, platform, hash));
                        let updated_disc = (cycled && result.is_ok()).then(|| sim.disc_status()).flatten();
                        let _ = ui.upgrade_in_event_loop(move |w| {
                            w.set_saving(false);
                            if let Some(s) = updated_slots {
                                w.set_slots(std::rc::Rc::new(slint::VecModel::from(s)).into());
                            }
                            if let Some((idx, total)) = updated_disc {
                                w.set_disc_index(idx as i32);
                                w.set_disc_total(total as i32);
                            }
                            if restarted && result.is_ok() {
                                w.set_menu(0);
                            }
                            let msg = match result {
                                Ok(s) => s,
                                Err(e) if exiting => format!("{e}（可点击下方“强制退出”直接离开）"),
                                Err(e) => e,
                            };
                            w.set_notice(msg.into());
                            if exiting {
                                w.set_menu(2);
                            }
                        });
                    }
                }
                let Some(output) = &audio else {
                    thread::sleep(Duration::from_millis(12));
                    continue;
                };
                let want_vol = self.audio_volume.load(Ordering::Acquire).min(100);
                if want_vol != last_vol {
                    output.set_volume(want_vol);
                    last_vol = want_vol;
                }
                let want_muted = self.audio_muted.load(Ordering::Acquire);
                if want_muted != last_muted {
                    output.set_muted(want_muted);
                    last_muted = want_muted;
                }
                if platform == "ps1" {
                    let analog = self.analog_mode.load(Ordering::Acquire);
                    if analog != last_ps1_analog {
                        sim.set_controller_port(0, if analog { 261 } else { 1 });
                        last_ps1_analog = analog;
                    }
                }
                let want_motion =
                    core_supports_motion && self.motion_enabled.load(Ordering::Acquire);
                if want_motion != motion_active {
                    motion_active = want_motion;
                    let _ = env.call_method(
                        &self.activity,
                        "setMotionEnabled",
                        "(Z)V",
                        &[jni::objects::JValue::Bool(u8::from(motion_active))],
                    );
                    let _ = env.exception_clear();
                }
                frame_tick = frame_tick.wrapping_add(1);
                if frame_tick.is_multiple_of(15) {
                    let want_fade = self.idle_fade.load(Ordering::Acquire);
                    let faded = self.touch_engine.lock().unwrap().is_idle_faded(monotonic_ms(), want_fade);
                    if faded != last_idle_faded {
                        last_idle_faded = faded;
                        let _ = ui.upgrade_in_event_loop(move |w| w.set_pad_idle_faded(faded));
                    }
                }
                let (reset, mut ports_in, stylus) =
                    self.input.lock().unwrap().take_ports_with_pointer();
                if platform == "psv" && self.psv_rear_touch.load(Ordering::Acquire) {
                    ports_in[0].held |= 1u16 << retrobox_emulator::keymap::BIT_L2;
                }
                if self.turbo_armed.load(Ordering::Acquire) {
                    let tm = self.turbo_mask.load(Ordering::Acquire) as u16;
                    ports_in[0].held = crate::pad_engine::TouchPadEngine::apply_turbo_mask(
                        ports_in[0].held,
                        tm,
                        frame_tick,
                    );
                }
                if reset {
                    sim.clear_ports();
                    if platform == "flash" && last_kb_mask != 0 {
                        for (bit, key) in FLASH_PAD_KEYS {
                            if last_kb_mask & bit != 0 {
                                sim.send_keyboard_event(false, key);
                            }
                        }
                        last_kb_mask = 0;
                    }
                    if !last_held_vkeys.is_empty() {
                        for k in last_held_vkeys.drain(..) {
                            sim.send_keyboard_event(false, k);
                        }
                    }
                }
                if matches!(platform, "flash" | "java") {
                    let cur_vkeys = self.held_vkeys.lock().unwrap().clone();
                    if cur_vkeys != last_held_vkeys {
                        for &k in &last_held_vkeys {
                            if !cur_vkeys.contains(&k) {
                                sim.send_keyboard_event(false, k);
                            }
                        }
                        for &k in &cur_vkeys {
                            if !last_held_vkeys.contains(&k) {
                                sim.send_keyboard_event(true, k);
                            }
                        }
                        last_held_vkeys = cur_vkeys;
                    }
                    let queued_txt: Vec<(bool, String)> = {
                        let mut g = self.text_key_events.lock().unwrap();
                        if g.is_empty() { Vec::new() } else { std::mem::take(&mut *g) }
                    };
                    for (down, key) in queued_txt {
                        sim.send_keyboard_event(down, &key);
                    }
                }
                let stylus = stylus.filter(|_| self.stylus_allowed(platform));
                let pointer_input = stylus.map(|(x, y)| PointerInput { x, y, pressed: true });
                let mut pulse = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
                let mut has_pulse = false;
                let mut held_ports = [ControllerInput::default(); MAX_CONTROLLER_PORTS];
                let mut next_state = [(0u16, 0i16, 0i16, 0i16, 0i16); MAX_CONTROLLER_PORTS];
                for i in 0..MAX_CONTROLLER_PORTS {
                    let p = ports_in[i];
                    if p.pressed & !p.held != 0 {
                        has_pulse = true;
                        pulse[i] = ControllerInput {
                            buttons: p.pressed | p.held,
                            lx: p.lx,
                            ly: p.ly,
                            rx: p.rx,
                            ry: p.ry,
                        };
                    }
                    held_ports[i] = ControllerInput {
                        buttons: p.held,
                        lx: p.lx,
                        ly: p.ly,
                        rx: p.rx,
                        ry: p.ry,
                    };
                    next_state[i] = (p.held, p.lx, p.ly, p.rx, p.ry);
                }
                if platform == "flash" {
                    let cur_kb = held_ports[0].buttons | pulse[0].buttons;
                    if cur_kb != last_kb_mask {
                        for (bit, key) in FLASH_PAD_KEYS {
                            let prev = last_kb_mask & bit != 0;
                            let now = cur_kb & bit != 0;
                            if prev != now {
                                sim.send_keyboard_event(now, key);
                            }
                        }
                        last_kb_mask = cur_kb;
                    }
                }
                if has_pulse {
                    sim.send_inputs(pulse, pointer_input);
                }
                if reset || last_ports != next_state || last_stylus != stylus || has_pulse {
                    sim.send_inputs(held_ports, pointer_input);
                    last_ports = next_state;
                    last_stylus = stylus;
                    #[cfg(debug_assertions)]
                    TEST_MASK.store(ports_in[0].held, Ordering::Release);
                }
                if core_supports_motion {
                    let stick_m = self.stick_motion.load(Ordering::Acquire);
                    let raw6 = if motion_active {
                        let mut buf = [0.0f32, 9.81, 0.0, 0.0, 0.0, 0.0];
                        if let Ok(val) = env.call_method(&self.activity, "pollMotion", "()[F", &[]) {
                            if let Ok(obj) = val.l() {
                                if !obj.is_null() {
                                    let arr = jni::objects::JFloatArray::from(obj);
                                    let _ = env.get_float_array_region(&arr, 0, &mut buf);
                                }
                            }
                        }
                        let _ = env.exception_clear();
                        buf
                    } else {
                        [0.0, 9.81, 0.0, 0.0, 0.0, 0.0]
                    };
                    let cal = *self.motion_cal.lock().unwrap();
                    let s0 = crate::input::build_sensor_state(
                        motion_active,
                        raw6,
                        stick_m,
                        ports_in[0].rx,
                        ports_in[0].ry,
                        cal,
                    );
                    if motion_active || (stick_m && (ports_in[0].rx != 0 || ports_in[0].ry != 0)) {
                        sim.send_sensors([s0, NEUTRAL_SENSOR_STATE, NEUTRAL_SENSOR_STATE, NEUTRAL_SENSOR_STATE]);
                        motion_was_sent = true;
                    } else if motion_was_sent {
                        sim.send_sensors([NEUTRAL_SENSOR_STATE; MAX_CONTROLLER_PORTS]);
                        motion_was_sent = false;
                    }
                }
                let rumbles = port_rumble_states();
                let rumble_on = self.rumble_enabled.load(Ordering::Acquire);
                let active_rumbles = if rumble_on {
                    rumbles
                } else {
                    [(0, 0); MAX_CONTROLLER_PORTS]
                };
                if active_rumbles != last_rumble
                    || (rumble_on
                        && rumble_refresh.elapsed() >= Duration::from_millis(140)
                        && active_rumbles.iter().any(|&(s, w)| s > 0 || w > 0))
                {
                    rumble_refresh = Instant::now();
                    for port in 0..MAX_CONTROLLER_PORTS {
                        let (s, w) = active_rumbles[port];
                        if (s, w) != last_rumble[port] || s > 0 || w > 0 {
                            let dev_id = if port == 0 {
                                let d = self.controls.lock().unwrap().device_for_port(0);
                                d
                            } else {
                                let d = self.controls.lock().unwrap().device_for_port(port);
                                if d < 0 { continue; }
                                d
                            };
                            let _ = env.call_method(
                                &self.activity,
                                "setRumble",
                                "(III)V",
                                &[
                                    jni::objects::JValue::Int(dev_id),
                                    jni::objects::JValue::Int(i32::from(s)),
                                    jni::objects::JValue::Int(i32::from(w)),
                                ],
                            );
                            let _ = env.exception_clear();
                        }
                    }
                    last_rumble = active_rumbles;
                }
                if Instant::now() >= health_check {
                    health_check = Instant::now() + Duration::from_secs(2);
                    let callbacks = output.callback_frames();
                    if callbacks == last_callbacks {
                        if recovered {
                            return Err("音频设备不可用，请重新连接后重试".into());
                        }
                        // Oboe streams can disconnect when the output route changes.
                        recovered = true;
                        sim.set_paused(true);
                        audio.take();
                        println!("RetroBox A1 reopening audio");
                        continue;
                    }
                    recovered = false;
                    last_callbacks = callbacks;
                }
                let Some(frame) = sim.wait_frame(Duration::from_millis(16)) else {
                    let stall_limit = if !played
                        && matches!(platform, "gc" | "3ds" | "ps2" | "wiiu" | "psv" | "java")
                    {
                        Duration::from_secs(20)
                    } else {
                        Duration::from_secs(5)
                    };
                    if last_frame.elapsed() > stall_limit {
                        return Err("核心已停止输出，请重试".into());
                    }
                    continue;
                };
                played = true;
                if Instant::now() >= periodic {
                    periodic = Instant::now() + autosave_every;
                    if progress.supports_savestate() {
                        if let Err(e) = progress.save(&sim, AUTO_SLOT) {
                            let _ = ui.upgrade_in_event_loop(move |w| w.set_notice(e.into()));
                        }
                    }
                }
                last_frame = Instant::now();
                let frame_work_started = last_frame;
                if frame.width > 0 && frame.height > 0 {
                    live_res = (frame.width, frame.height);
                }
                output.push_for_platform(&frame.audio, frame.sample_rate, platform);
                sim.set_pacing_offset_ns(if last_speed > 1 {
                    0
                } else {
                    output.pacing_offset_ns()
                });
                let mut evaluate_thermal = false;
                if let Some((since, prev_emulated)) = baseline {
                    if !self.perf_enabled.load(Ordering::Relaxed) {
                        if since.elapsed() >= Duration::from_millis(500) {
                            baseline = Some((Instant::now(), emulated.load(Ordering::Relaxed)));
                        }
                        if last_thermal_poll.elapsed() >= Duration::from_secs(3) {
                            last_thermal_poll = Instant::now();
                            thermal_status_cur =
                                crate::telemetry::poll_jni_thermal_status(&self.vm, &self.activity);
                            evaluate_thermal = true;
                        }
                    } else if since.elapsed() >= Duration::from_millis(500) {
                        let now = Instant::now();
                        let emu_count = emulated.load(Ordering::Relaxed);
                        let fps = (emu_count - prev_emulated) as f64 / now.duration_since(since).as_secs_f64();
                        let tel = telemetry.sample_with(|| {
                            crate::telemetry::poll_jni_perf(&self.vm, &self.activity)
                        });
                        thermal_status_cur = telemetry.last_thermal_status();
                        last_thermal_poll = now;
                        evaluate_thermal = true;
                        println!(
                            "RetroBox A4 measured={fps:.2} target={:.2} {} {} {}",
                            av.fps, tel.cpu, tel.gpu, tel.power
                        );
                        let (tone, fps_text, res_text) = crate::platforms::format_perf_pill(
                            fps,
                            av.fps,
                            last_speed,
                            live_res.0,
                            live_res.1,
                        );
                        let _ = ui.upgrade_in_event_loop(move |w| {
                            crate::android::apply_perf_hud(&w, tone, &fps_text, &res_text, &tel);
                        });
                        baseline = Some((now, emu_count));
                    }
                }
                if evaluate_thermal {
                    let next_tier = thermal_gov.evaluate(
                        crate::telemetry::map_android_thermal_level(thermal_status_cur),
                        retrobox_video::enhance::PowerMode::BatteryBalanced,
                        retrobox_video::enhance::ThermalPolicy::AutoAdapt,
                        last_work_budget_ratio,
                        monotonic_ms(),
                    );
                    if next_tier != current_tier {
                        current_tier = next_tier;
                        effective_display =
                            crate::graphics::apply_thermal_tier(cur_display, current_tier, platform);
                        crate::graphics::apply_runtime_core_options(platform, effective_display);
                    }
                }
                let elapsed = start.elapsed().as_secs();
                if elapsed >= report {
                    let audible = output.audible_frames();
                    let ticks = sim.tick_count();
                    let frames = sim.produced_frames();
                    let shown = delivered.load(Ordering::Relaxed);
                    println!(
                        "RetroBox A1 t={elapsed} ticks={ticks} frames={frames} ui={shown} submitted={} callbacks={} audible={audible} underruns={} overruns={}",
                        output.submitted_frames(), output.callback_frames(), output.underruns(), output.overruns()
                    );
                    report = if elapsed < 2 {
                        elapsed + 1
                    } else {
                        (elapsed / 10 + 1) * 10
                    };
                }
                if frame.width == 0 || frame.height == 0 {
                    if frame.duped && live_res.0 > 0 {
                        emulated.fetch_add(1, Ordering::Relaxed);
                    }
                    continue;
                }
                let rev = self.display_rev.load(Ordering::Acquire);
                let display_changed = rev != last_display_rev;
                let ctx_gen = crate::gles_presenter::context_gen();
                let ctx_changed = ctx_gen != last_ctx_gen;
                if frame.duped && !first && !display_changed && !ctx_changed {
                    emulated.fetch_add(1, Ordering::Relaxed);
                    continue;
                }
                if pending.swap(true, Ordering::AcqRel) {
                    continue;
                }
                last_ctx_gen = ctx_gen;
                if display_changed {
                    last_display_rev = rev;
                    cur_display = self
                        .display_profiles
                        .lock()
                        .unwrap()
                        .effective(&game_scope, platform)
                        .normalize(platform == "nds");
                    effective_display =
                        crate::graphics::apply_thermal_tier(cur_display, current_tier, platform);
                    frame_processor.reset();
                }
                let clear_status = first;
                if first {
                    first = false;
                    if crate::library::mark_played(&self.root, platform, hash).is_ok() {
                        let stamp = std::time::SystemTime::now()
                            .duration_since(std::time::UNIX_EPOCH)
                            .unwrap_or_default()
                            .as_nanos();
                        let update = {
                            let mut home = self.home_index.lock().unwrap();
                            home.played(index, stamp);
                            home.flush()
                        };
                        let _ = ui.upgrade_in_event_loop(move |w| {
                            super::catalog::played(&w, index, stamp, update);
                        });
                    } else {
                        eprintln!("RetroBox A2 failed to persist recent game");
                    }
                }
                if let Some((sw, sh, snap)) = crate::gles_presenter::take_snapshot() {
                    *self.last_frame.lock().unwrap() = Some((sw, sh, snap));
                } else if !frame.rgba.is_empty() {
                    *self.last_frame.lock().unwrap() =
                        Some((frame.width, frame.height, Arc::clone(&frame.rgba)));
                }
                let (avail_w, avail_h, ui_scale) = *self.viewport_phys.lock().unwrap();
                let fill_mode = self.screen_fill_mode.load(Ordering::Acquire) as u8;
                let touch_locked = matches!(platform, "nds" | "3ds" | "wiiu");
                let step_us = last_present_ts.elapsed().as_micros().clamp(1, 1_000_000) as u64;
                last_present_ts = frame_work_started;
                let flag = pending.clone();
                let count = delivered.clone();
                let emu_count = emulated.clone();
                let count_direct = !frame.duped;
                let frame_aspect = if frame.aspect.is_finite() && frame.aspect > 0.0 {
                    frame.aspect
                } else {
                    av.aspect_ratio
                };

                let upgrade_res = if frame.ahb_ptr != 0
                    && frame.io_surface_lease.is_some()
                    && crate::gles_presenter::ahb_import_available()
                {
                    if last_render_path != "ahb-zero-copy" {
                        last_render_path = "ahb-zero-copy";
                        println!("RetroBox A1 render_path=ahb-zero-copy {}x{}", frame.width, frame.height);
                    }
                    let ahb_ptr = frame.ahb_ptr;
                    let Some(lease) = frame.io_surface_lease else {
                        pending.store(false, Ordering::Release);
                        continue;
                    };
                    let src_w = frame.width;
                    let src_h = frame.height;
                    let (extra_cut_y, [disp_w, disp_h]) = crate::graphics::mobile_viewport(
                        [src_w, src_h],
                        [avail_w, avail_h],
                        effective_display,
                        frame_aspect,
                        fill_mode,
                        touch_locked,
                    );
                    let dw_log = disp_w as f32 / ui_scale;
                    let dh_log = disp_h as f32 / ui_scale;
                    let work_elapsed = frame_work_started.elapsed();
                    last_work_budget_ratio =
                        (work_elapsed.as_secs_f32() / adpf_target_budget_s.max(0.001)).clamp(0.0, 2.0);
                    if let Some(a) = adpf.as_ref() {
                        a.report_work_ns(crate::adpf::clamp_actual_work_ns(work_elapsed.as_nanos()));
                    }
                    ui.upgrade_in_event_loop(move |w| {
                        let shown = crate::android::apply_game_frame_ahb_or_skip(
                            &w,
                            ahb_ptr,
                            lease,
                            [src_w, src_h],
                            [disp_w, disp_h],
                            effective_display,
                            last_speed,
                            extra_cut_y,
                            step_us,
                            dw_log,
                            dh_log,
                        );
                        if shown {
                            if clear_status {
                                w.set_status("".into());
                                crate::android::clear_transition(&w);
                            }
                            emu_count.fetch_add(1, Ordering::Relaxed);
                            if count_direct {
                                count.fetch_add(1, Ordering::Relaxed);
                            }
                        }
                        flag.store(false, Ordering::Release);
                    })
                } else if frame.rgba.is_empty() {
                    pending.store(false, Ordering::Release);
                    continue;
                } else if crate::gles_presenter::available() {
                    if last_render_path != "gles-gpu" {
                        last_render_path = "gles-gpu";
                        println!("RetroBox A1 render_path=gles-gpu {}x{}", frame.width, frame.height);
                    }
                    let (extra_cut_y, [disp_w, disp_h]) = crate::graphics::mobile_viewport(
                        [frame.width, frame.height],
                        [avail_w, avail_h],
                        effective_display,
                        frame_aspect,
                        fill_mode,
                        touch_locked,
                    );
                    let dw_log = disp_w as f32 / ui_scale;
                    let dh_log = disp_h as f32 / ui_scale;
                    let work_elapsed = frame_work_started.elapsed();
                    last_work_budget_ratio =
                        (work_elapsed.as_secs_f32() / adpf_target_budget_s.max(0.001)).clamp(0.0, 2.0);
                    if let Some(a) = adpf.as_ref() {
                        a.report_work_ns(crate::adpf::clamp_actual_work_ns(work_elapsed.as_nanos()));
                    }
                    let rgba_arc = Arc::clone(&frame.rgba);
                    let src_w = frame.width;
                    let src_h = frame.height;
                    ui.upgrade_in_event_loop(move |w| {
                        crate::android::apply_game_frame_gpu_or_fallback(
                            &w,
                            &rgba_arc,
                            [src_w, src_h],
                            [disp_w, disp_h],
                            effective_display,
                            last_speed,
                            extra_cut_y,
                            step_us,
                            dw_log,
                            dh_log,
                        );
                        if clear_status {
                            w.set_status("".into());
                            crate::android::clear_transition(&w);
                        }
                        emu_count.fetch_add(1, Ordering::Relaxed);
                        if count_direct {
                            count.fetch_add(1, Ordering::Relaxed);
                        }
                        flag.store(false, Ordering::Release);
                    })
                } else {
                    if last_render_path != "cpu-fallback" {
                        last_render_path = "cpu-fallback";
                        println!("RetroBox A1 render_path=cpu-fallback {}x{}", frame.width, frame.height);
                    }
                    let (out_rgba, tw, th, disp_w, disp_h, nearest, clip) =
                        frame_processor.process_for_mobile_clipped(
                            &frame.rgba,
                            frame.width,
                            frame.height,
                            [avail_w, avail_h],
                            frame_aspect,
                            effective_display,
                            last_speed,
                            false,
                            fill_mode,
                            touch_locked,
                        );
                    let work_elapsed = frame_work_started.elapsed();
                    last_work_budget_ratio =
                        (work_elapsed.as_secs_f32() / adpf_target_budget_s.max(0.001)).clamp(0.0, 2.0);
                    if let Some(a) = adpf.as_ref() {
                        a.report_work_ns(crate::adpf::clamp_actual_work_ns(work_elapsed.as_nanos()));
                    }
                    let pixels = SharedPixelBuffer::<Rgba8Pixel>::clone_from_slice(
                        out_rgba.as_slice(),
                        tw,
                        th,
                    );
                    let dw_log = disp_w as f32 / ui_scale;
                    let dh_log = disp_h as f32 / ui_scale;
                    ui.upgrade_in_event_loop(move |w| {
                        crate::android::apply_game_frame_cpu(
                            &w, pixels, clip, dw_log, dh_log, nearest,
                        );
                        if clear_status {
                            w.set_status("".into());
                            crate::android::clear_transition(&w);
                        }
                        emu_count.fetch_add(1, Ordering::Relaxed);
                        if count_direct {
                            count.fetch_add(1, Ordering::Relaxed);
                        }
                        flag.store(false, Ordering::Release);
                    })
                };
                if upgrade_res.is_err() {
                    break;
                }
            }
            Ok(())
        })();
        #[cfg(debug_assertions)]
        TEST_MASK.store(0, Ordering::Release);
        if motion_active {
            let _ = env.call_method(
                &self.activity,
                "setMotionEnabled",
                "(Z)V",
                &[jni::objects::JValue::Bool(0)],
            );
            let _ = env.exception_clear();
        }
        if last_rumble.iter().any(|&(s, w)| s > 0 || w > 0) {
            let _ = env.call_method(
                &self.activity,
                "setRumble",
                "(III)V",
                &[
                    jni::objects::JValue::Int(-1),
                    jni::objects::JValue::Int(0),
                    jni::objects::JValue::Int(0),
                ],
            );
            let _ = env.exception_clear();
        }
        drop(audio);
        if focus {
            let _ = env.call_method(&self.activity, "endGameAudio", "()V", &[]);
        }
        if self.destroyed.load(Ordering::Acquire)
            && played
            && !paused
            && !forced_exit
            && progress.supports_savestate()
        {
            sim.set_paused(true);
            let _ = progress.save(&sim, AUTO_SLOT);
        }
        let Some(detached) = sim.stop_and_unload_detaching(Duration::from_secs(2)) else {
            POISONED.store(true, Ordering::Release);
            return Err("核心关闭超时，请重启应用".into());
        };
        if let Ok(mut g) = pending_lib.lock() {
            *g = Some(detached);
        }
        *self.last_frame.lock().unwrap() = None;
        crate::gles_presenter::reset_session();
        result.map(|()| {
            if forced_exit {
                "已强制退出游戏"
            } else {
                "已退出游戏，进度已保存"
            }
        })
    }
}

// Probe only the packaged core, without running a frame or using personal save directories.
pub(super) fn probe_slot(
    root: &std::path::Path,
    platform: &str,
    hash: &str,
    battery: bool,
) -> Result<(String, usize), String> {
    if POISONED.load(Ordering::Acquire) || BUSY.swap(true, Ordering::AcqRel) {
        return Err("请先退出游戏".into());
    }
    let result = (|| {
        let (_core_name, core_lib) = resolve_core(root, platform, hash)?;
        let profile = crate::platforms::domain_profile(platform).ok_or("缺少平台档案")?;
        let scratch = tempfile::tempdir_in(root).map_err(|_| "无法创建临时目录")?;
        set_system_directory(root)?;
        set_save_directory(scratch.path())?;
        let (launch_rom, _launch_guard) =
            crate::library::launch_rom_path(root, platform, hash)?;
        unsafe {
            let mut core = LibretroCore::load(core_lib, profile)?;
            core.load_rom(&launch_rom)?;
            let size = if battery {
                core.sram_snapshot().ok_or("该游戏不支持原生存档")?.len()
            } else {
                core.serialize_state()?.len()
            };
            Ok((core.identity.clone(), size))
        }
    })();
    BUSY.store(false, Ordering::Release);
    result.map_err(|_: String| "核心不可用或该游戏不支持此类存档".into())
}

fn probe_meta_path(root: &Path, platform: &str, hash: &str) -> PathBuf {
    root.join("saves").join(platform).join(hash).join("probe.meta")
}

pub(super) fn write_probe_meta_partial(
    root: &Path,
    platform: &str,
    hash: &str,
    core: &str,
    battery: Option<usize>,
    state: Option<usize>,
) {
    let path = probe_meta_path(root, platform, hash);
    let mut prev_battery = None;
    let mut prev_state = None;
    if let Ok(raw) = fs::read_to_string(&path) {
        let mut lines = raw.lines();
        if lines.next() == Some(format!("core={core}").as_str()) {
            for line in lines {
                if let Some(v) = line.strip_prefix("battery=") {
                    prev_battery = v.parse::<usize>().ok();
                } else if let Some(v) = line.strip_prefix("state=") {
                    prev_state = v.parse::<usize>().ok();
                }
            }
        }
    }
    let final_battery = battery.or(prev_battery);
    let final_state = state.or(prev_state);
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let mut body = format!("core={core}\n");
    if let Some(b) = final_battery {
        body.push_str(&format!("battery={b}\n"));
    }
    if let Some(s) = final_state {
        body.push_str(&format!("state={s}\n"));
    }
    let _ = fs::write(&path, body);
}

pub(super) fn probe_slot_cached(
    root: &Path,
    platform: &str,
    hash: &str,
    battery: bool,
) -> Result<(String, usize), String> {
    let (_core_name, core_lib) = resolve_core(root, platform, hash)?;
    let profile = crate::platforms::domain_profile(platform).ok_or("缺少平台档案")?;
    if let Ok(identity) = LibretroCore::probe_abi(core_lib, profile) {
        if let Ok(raw) = fs::read_to_string(probe_meta_path(root, platform, hash)) {
            let mut lines = raw.lines();
            if lines.next() == Some(format!("core={identity}").as_str()) {
                let target_prefix = if battery { "battery=" } else { "state=" };
                for line in lines {
                    if let Some(v) = line.strip_prefix(target_prefix) {
                        if let Ok(size) = v.parse::<usize>() {
                            if size > 0 {
                                return Ok((identity, size));
                            }
                        }
                    }
                }
            }
        }
    }
    let (core, size) = probe_slot(root, platform, hash, battery)?;
    write_probe_meta_partial(
        root,
        platform,
        hash,
        &core,
        battery.then_some(size),
        (!battery).then_some(size),
    );
    Ok((core, size))
}
