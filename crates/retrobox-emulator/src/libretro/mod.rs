//! Libretro ABI 适配层：动态库加载、环境/音视频回调、核心选项、VFS v3 与硬件渲染桥接。

mod callbacks;
mod context;
mod core;
mod env;
mod ffi;
mod options;
mod options_zh;
mod psp_audio;
pub(crate) mod pgm_clock;
pub mod render_fit;
mod vfs;

pub use callbacks::capture_arcade_load;
pub(crate) use callbacks::clear_audio_samples;
pub fn set_pgm_clock_frame(frame: u64) {
    pgm_clock::set_frame(frame);
}
pub use callbacks::{
    apply_sensor_states, captured_controller_info, captured_input_descriptors, clear_hw_render,
    core_lost, core_shutdown_requested, disc_status, hw_render_callback, hw_render_is_gl,
    hw_render_is_metal, hw_render_negotiation, hw_render_requested, hw_shared_context_requested,
    port_rumble_states, reset_rumble, retrobox_note_core_log, rumble_state, save_directory,
    send_keyboard_event, sensor_active_mask, set_disc_index, set_save_directory,
    set_system_directory, set_warmup_progress_hook, take_core_message,
};
pub use core::{set_startup_progress_hook, DetachedCoreLibrary, LibretroCore};
pub(crate) use core::{extract_zip_disc, zip_needs_extraction, LocalFrame, WorkerFrame};
#[cfg(test)]
use core::{extract_zip_wiiu, extract_zip_wiiu_with_addons, resolve_wiiu_addon_paths};
pub use ffi::{
    AudioChunk, AvInfo, ControllerInput, CoreControllerType, CoreInputDescriptor, CoreMessage,
    HwFrame, PixelFormat, PointerInput, SensorState, VideoFrame, MAX_CONTROLLER_PORTS,
    NEUTRAL_SENSOR_STATE,
};
pub fn core_option_value(key: &str) -> Option<String> {
    options::options().lock().ok()?.get(key).map(|v| v.to_string_lossy().into_owned())
}

pub use options::{
    anisotropy_capability, core_language_is_english, core_option_entries, core_options_snapshot,
    internal_resolution_capability, internal_resolution_option, reset_core_options,
    set_anisotropic_filtering, set_core_language_english, set_core_option,
    set_internal_resolution, three_ds_vulkan_requested, AnisotropyCapability, CoreOptionEntry,
    InternalResolutionCapability, PSP_AF, PSP_MSAA, PSP_UPSCALE,
};

#[cfg(test)]
mod frontend_tests {
    use super::callbacks::{callbacks, save_directory_ptr, system_directory_ptr};
    use super::env::environment;
    use super::ffi::{
        LogCallback, LogPrintfFn, Variable, ENV_GET_CAN_DUPE, ENV_GET_HW_RENDER_INTERFACE,
        ENV_GET_LOG_INTERFACE, ENV_GET_PREFERRED_HW_RENDER, ENV_GET_VARIABLE,
        ENV_GET_VARIABLE_UPDATE, ENV_SET_HW_RENDER, ENV_SET_PIXEL_FORMAT, PIXEL_RGB565,
        PIXEL_XRGB8888, RETRO_HW_CONTEXT_OPENGL, RETRO_HW_CONTEXT_OPENGLES2,
        RETRO_HW_CONTEXT_OPENGLES3, RETRO_HW_CONTEXT_OPENGL_CORE,
    };
    use super::options::{
        apply_psp_options, seed_core_options, three_ds_vulkan_from_env,
    };
    use super::render_fit::HW_RENDER_ALLOWED;
    use super::*;
    use retrobox_domain::platform as platforms;
    use std::collections::HashMap;
    use std::ffi::{c_void, CStr};

    /// 这些测试共享 CORE_OPTIONS / HW_RENDER / CALLBACKS 等进程级全局状态，
    /// 并行跑会互相踩（seed_core_options 会清空整张 options 表）。串行化。
    static GLOBALS: std::sync::Mutex<()> = std::sync::Mutex::new(());

    /// 3DS 后端默认优先 Vulkan；可用 opengl/off 显式关闭（非 macOS 退回 OpenGL）。
    #[test]
    fn three_ds_backend_defaults_to_vulkan_and_can_opt_out() {
        assert!(three_ds_vulkan_from_env(None));
        assert!(three_ds_vulkan_from_env(Some("vulkan")));
        assert!(!three_ds_vulkan_from_env(Some("opengl")));
        assert!(!three_ds_vulkan_from_env(Some("off")));
        assert!(three_ds_vulkan_from_env(Some("  ")));
    }

    #[test]
    fn n64_backend_prioritizes_best_fit_per_os_and_supports_overrides() {
        use super::render_fit::{
            resolve_backend, BackendCapabilities, CoreRenderBackend, HostOs,
        };
        let desktop = BackendCapabilities::all_desktop();
        // 桌面端可用 Vulkan Compute -> ParaLLEl-RDP；缺失 Compute -> GLideN64 Core 3.3；全无 -> Angrylion
        assert_eq!(
            resolve_backend("n64", HostOs::Linux, &desktop, None, None).backend,
            CoreRenderBackend::VulkanParallelRdp
        );
        let no_compute = BackendCapabilities {
            vulkan_compute: false,
            ..desktop
        };
        assert_eq!(
            resolve_backend("n64", HostOs::Linux, &no_compute, None, None).backend,
            CoreRenderBackend::OpenGlCore {
                min_major: 3,
                min_minor: 3
            }
        );
        assert_eq!(
            resolve_backend("n64", HostOs::Windows, &BackendCapabilities::software_only(), None, None)
                .backend,
            CoreRenderBackend::Software
        );

        // 显式环境变量覆盖
        assert_eq!(
            resolve_backend("n64", HostOs::Linux, &desktop, Some("gliden64"), None).backend,
            CoreRenderBackend::OpenGlCore {
                min_major: 3,
                min_minor: 3
            }
        );
        assert_eq!(
            resolve_backend("n64", HostOs::Linux, &BackendCapabilities::software_only(), Some("parallel"), None)
                .backend,
            CoreRenderBackend::VulkanParallelRdp
        );
        assert_eq!(
            resolve_backend("n64", HostOs::Linux, &desktop, Some("angrylion"), None).backend,
            CoreRenderBackend::Software
        );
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
        GLOBALS
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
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
            environment(
                ENV_GET_LOG_INTERFACE,
                std::ptr::addr_of_mut!(buffer).cast(),
            )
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
            assert!(unsafe {
                environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast())
            });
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
            assert!(unsafe {
                environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast())
            });
            assert!(!var.value.is_null());
            unsafe { CStr::from_ptr(var.value) }
                .to_string_lossy()
                .into_owned()
        };
        std::env::remove_var("RETROBOX_PSP_BACKEND");
        seed_core_options(platforms::profile_for("psp").unwrap());
        let expected_auto = if retrobox_video::vulkan_frontend::vulkan_hardware_usable() {
            "vulkan"
        } else if retrobox_video::gl_frontend::gl_compat_supported()
            || retrobox_video::gl_frontend::modern_gl_core_supported()
        {
            "opengl"
        } else {
            "none"
        };
        assert_eq!(get(c"ppsspp_backend"), expected_auto);
        std::env::set_var("RETROBOX_PSP_BACKEND", "opengl");
        seed_core_options(platforms::profile_for("psp").unwrap());
        assert_eq!(get(c"ppsspp_backend"), "opengl");
        assert_eq!(get(c"ppsspp_software_rendering"), "disabled");
        assert_eq!(get(c"ppsspp_auto_frameskip"), "disabled");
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
                internal,
                anisotropy: 3,
                upscale: 1,
                msaa: 2,
                ..Default::default()
            };
            apply_psp_options(&mut map, o);
            let expected = format!("{}x{}", internal * 480, internal * 272);
            assert_eq!(
                map["ppsspp_internal_resolution"].to_bytes(),
                expected.as_bytes()
            );
        }
        assert_eq!(map["ppsspp_mulitsample_level"].as_c_str(), c"x4");
        assert_eq!(map["ppsspp_texture_scaling_level"].as_c_str(), c"2x");
        assert_eq!(
            map["ppsspp_texture_anisotropic_filtering"].as_c_str(),
            c"8x"
        );
    }

    #[test]
    fn psp_internal_resolution_is_seeded_and_updates_core_variable() {
        let _guard = globals_guard();
        std::env::set_var("RETROBOX_PSP_INTERNAL_RESOLUTION", "3x");
        seed_core_options(platforms::profile_for("psp").unwrap());
        let mut var = Variable {
            key: c"ppsspp_internal_resolution".as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe {
            environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast())
        });
        assert_eq!(unsafe { CStr::from_ptr(var.value) }, c"1440x816");
        assert!(set_internal_resolution("psp", 6).unwrap());
        assert!(poll_variable_update());
        let mut var = Variable {
            key: c"ppsspp_internal_resolution".as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe {
            environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast())
        });
        assert_eq!(unsafe { CStr::from_ptr(var.value) }, c"2880x1632");
        assert!(!set_internal_resolution("nes", 4).unwrap());
        std::env::remove_var("RETROBOX_PSP_INTERNAL_RESOLUTION");
    }

    #[test]
    fn internal_resolution_capabilities_use_real_core_values() {
        let _guard = globals_guard();
        assert_eq!(
            internal_resolution_option("ps1"),
            Some("pcsx_rearmed_scale_hires")
        );
        assert_eq!(internal_resolution_option("pce"), Some("pce_scaling"));
        assert_eq!(
            internal_resolution_option("arcade"),
            Some("mame2003-plus_vector_resolution")
        );
        assert_eq!(internal_resolution_option("nds"), None);
        seed_core_options(platforms::profile_for("ps1").unwrap());
        assert!(set_internal_resolution("ps1", 2).unwrap());
        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            snapshot.get("pcsx_rearmed_scale_hires"),
            Some(&"enabled".to_owned())
        );
        assert_eq!(
            internal_resolution_capability("pce").unwrap().values,
            &["auto", "lores", "hires"]
        );
        assert_eq!(
            internal_resolution_capability("arcade").unwrap().values[2],
            "1024x768"
        );
        assert!(poll_variable_update());
    }

    #[test]
    fn new_platform_internal_resolution_capabilities() {
        let _guard = globals_guard();
        assert_eq!(
            internal_resolution_option("n64"),
            Some("mupen64plus-43screensize")
        );
        let cap = internal_resolution_capability("n64").unwrap();
        assert_eq!(cap.values.len(), 8);
        assert_eq!(cap.values[0], "320x240");
        assert_eq!(cap.values[7], "2560x1920");
        seed_core_options(platforms::profile_for("n64").unwrap());
        assert!(set_internal_resolution("n64", 4).unwrap());
        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            snapshot.get("mupen64plus-43screensize"),
            Some(&"1280x960".to_owned())
        );
        assert_eq!(
            internal_resolution_option("dreamcast"),
            Some("reicast_internal_resolution")
        );
        let cap = internal_resolution_capability("dreamcast").unwrap();
        assert_eq!(cap.values, &["1x", "2x", "4x", "8x"]);
        seed_core_options(platforms::profile_for("dreamcast").unwrap());
        assert!(set_internal_resolution("dreamcast", 3).unwrap());
        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            snapshot.get("reicast_internal_resolution"),
            Some(&"4x".to_owned())
        );
        assert_eq!(
            internal_resolution_option("gc"),
            Some("dolphin_efb_scale")
        );
        let cap = internal_resolution_capability("gc").unwrap();
        assert_eq!(cap.values, &["1", "2", "3", "4", "5", "6", "7", "8"]);
        seed_core_options(platforms::profile_for("gc").unwrap());
        assert!(set_internal_resolution("gc", 3).unwrap());
        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(snapshot.get("dolphin_efb_scale"), Some(&"3".to_owned()));
        assert_eq!(
            internal_resolution_option("psv"),
            Some("vita3k_resolution_multiplier")
        );
        let cap = internal_resolution_capability("psv").unwrap();
        assert_eq!(cap.values, &["1", "2", "3", "4"]);
        seed_core_options(platforms::profile_for("psv").unwrap());
        assert!(set_internal_resolution("psv", 2).unwrap());
        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            snapshot.get("vita3k_resolution_multiplier"),
            Some(&"2".to_owned())
        );
        assert_eq!(
            internal_resolution_option("3ds"),
            Some("citra_resolution_factor")
        );
        let cap = internal_resolution_capability("3ds").unwrap();
        assert_eq!(cap.values.len(), 8);
        assert_eq!(cap.values[0], "1x (Native)");
        assert_eq!(cap.values[3], "4x");
        assert_eq!(cap.values[7], "8x");
        seed_core_options(platforms::profile_for("3ds").unwrap());
        assert!(set_internal_resolution("3ds", 4).unwrap());
        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            snapshot.get("citra_resolution_factor"),
            Some(&"4x".to_owned())
        );
        for platform in [
            "sms",
            "gg",
            "atari2600",
            "wonderswan",
            "ngp",
            "pcfx",
            "segacd",
            "32x",
            "saturn",
        ] {
            assert_eq!(internal_resolution_option(platform), None, "{platform}");
        }
        assert!(poll_variable_update());
    }

    fn poll_variable_update() -> bool {
        let mut changed = false;
        assert!(unsafe {
            environment(
                ENV_GET_VARIABLE_UPDATE,
                std::ptr::addr_of_mut!(changed).cast(),
            )
        });
        changed
    }

    #[test]
    fn env_set_input_descriptors_stops_on_unterminated_garbage_entry() {
        use super::context::session;
        use super::ffi::{RetroInputDescriptor, ENV_SET_INPUT_DESCRIPTORS};
        use std::ffi::{c_char, CString};

        let _guard = globals_guard();
        let label = CString::new("Confirm").unwrap();
        // 模拟 Ruffle / rust_libretro 缺少 NULL 哨兵：紧跟有效条目的越界字段携带非法指针，不应解引用崩溃
        let descriptors = [
            RetroInputDescriptor {
                port: 0,
                device: 1,
                index: 0,
                id: 8,
                description: label.as_ptr(),
            },
            RetroInputDescriptor {
                port: 0x100,
                device: 0x46,
                index: 0,
                id: 0,
                description: 0x0000_0046_0000_0100usize as *const c_char,
            },
        ];
        assert!(unsafe {
            environment(
                ENV_SET_INPUT_DESCRIPTORS,
                descriptors.as_ptr().cast_mut().cast(),
            )
        });
        let saved = session().input_descriptors.lock().unwrap().clone();
        assert_eq!(saved.len(), 1);
        assert_eq!(saved[0].description, "Confirm");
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
            environment(
                ENV_GET_VARIABLE_UPDATE,
                std::ptr::addr_of_mut!(changed).cast(),
            )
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
            let current = *super::context::session().pixel_format.lock().unwrap();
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
        seed_core_options(platforms::profile_for("nes").unwrap());
        HW_RENDER_ALLOWED.store(true, std::sync::atomic::Ordering::Relaxed);
        use retrobox_video::vulkan_context::{RetroHwRenderCallback, RETRO_HW_CONTEXT_VULKAN};
        let mut cb = RetroHwRenderCallback::default();
        cb.context_type = RETRO_HW_CONTEXT_VULKAN;
        assert!(unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(cb).cast()) });
        assert!(hw_render_requested());
        let mut gl = RetroHwRenderCallback::default();
        gl.context_type = 1;
        assert!(unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(gl).cast()) });
        assert!(hw_render_requested());
        let mut unknown = RetroHwRenderCallback::default();
        unknown.context_type = 99;
        assert!(!unsafe {
            environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(unknown).cast())
        });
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
            environment(
                ENV_GET_HW_RENDER_INTERFACE,
                std::ptr::addr_of_mut!(interface).cast(),
            )
        });
        assert!(interface.is_null() || interface == 0x1 as *const c_void);
    }

    #[test]
    fn preferred_hw_render_tracks_per_system_profile() {
        let _guard = globals_guard();
        // 2D/经典纯软渲染核心（如 NES / PS1）不得主动宣称 GPU preferred hw render
        seed_core_options(platforms::profile_for("nes").unwrap());
        let mut preferred = 99u32;
        assert!(!unsafe {
            environment(
                ENV_GET_PREFERRED_HW_RENDER,
                std::ptr::addr_of_mut!(preferred).cast(),
            )
        });
        assert_eq!(preferred, 0);

        // 强制 PSP 走 Vulkan 时应回答 RETRO_HW_CONTEXT_VULKAN
        std::env::set_var("RETROBOX_PSP_BACKEND", "vulkan");
        seed_core_options(platforms::profile_for("psp").unwrap());
        std::env::remove_var("RETROBOX_PSP_BACKEND");
        let answered = unsafe {
            environment(
                ENV_GET_PREFERRED_HW_RENDER,
                std::ptr::addr_of_mut!(preferred).cast(),
            )
        };
        assert!(answered);
        assert_eq!(
            preferred,
            retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN
        );

        // 强制 N64 走 GLideN64 (OpenGL) 时应回答 RETRO_HW_CONTEXT_OPENGL_CORE
        std::env::set_var("RETROBOX_N64_BACKEND", "gliden64");
        seed_core_options(platforms::profile_for("n64").unwrap());
        std::env::remove_var("RETROBOX_N64_BACKEND");
        assert!(unsafe {
            environment(
                ENV_GET_PREFERRED_HW_RENDER,
                std::ptr::addr_of_mut!(preferred).cast(),
            )
        });
        assert_eq!(preferred, RETRO_HW_CONTEXT_OPENGL_CORE);

        seed_core_options(platforms::profile_for("nes").unwrap());
    }

    #[test]
    fn psp_software_override_denies_hw_render_and_explicit_vulkan_allows() {
        let _guard = globals_guard();
        std::env::set_var("RETROBOX_PSP_BACKEND", "software");
        seed_core_options(platforms::profile_for("psp").unwrap());
        assert!(!HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed));
        let mut preferred = 0u32;
        let answered = unsafe {
            environment(
                ENV_GET_PREFERRED_HW_RENDER,
                std::ptr::addr_of_mut!(preferred).cast(),
            )
        };
        assert!(!answered, "PSP 软件模式不应声明 preferred hw render");
        assert_eq!(preferred, 0);
        let mut cb = retrobox_video::vulkan_context::RetroHwRenderCallback::default();
        cb.context_type = retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN;
        assert!(!unsafe { environment(ENV_SET_HW_RENDER, std::ptr::addr_of_mut!(cb).cast()) });

        std::env::set_var("RETROBOX_PSP_BACKEND", "vulkan");
        seed_core_options(platforms::profile_for("psp").unwrap());
        std::env::remove_var("RETROBOX_PSP_BACKEND");
        assert!(HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed));
        let answered = unsafe {
            environment(
                ENV_GET_PREFERRED_HW_RENDER,
                std::ptr::addr_of_mut!(preferred).cast(),
            )
        };
        assert_eq!(
            preferred,
            retrobox_video::vulkan_context::RETRO_HW_CONTEXT_VULKAN
        );
        assert!(answered || !retrobox_video::vulkan_frontend::vulkan_available());

        seed_core_options(platforms::profile_for("nes").unwrap());
        assert!(!HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed));
        seed_core_options(platforms::profile_for("ps1").unwrap());
        assert!(!HW_RENDER_ALLOWED.load(std::sync::atomic::Ordering::Relaxed));
    }

    #[test]
    fn software_dupe_keeps_pixels_and_layout_until_next_refresh() {
        let _guard = globals_guard();
        clear_hw_render();
        let pixels = [1u8, 2, 3, 4, 5, 6, 7, 8];
        unsafe { super::callbacks::video_refresh(pixels.as_ptr().cast(), 1, 2, 4) };
        let mut first = {
            let mut state = callbacks().lock().unwrap();
            state.sw_pending = None;
            state.software_frame().unwrap()
        };
        first.pixels.fill(0);
        unsafe { super::callbacks::video_refresh(std::ptr::null(), 0, 0, 0) };
        let mut state = callbacks().lock().unwrap();
        assert!(state.sw_duped);
        let dup = state.software_frame().unwrap();
        assert_eq!(dup.pixels, pixels);
        assert_eq!((dup.width, dup.height, dup.pitch), (1, 2, 4));
        assert_eq!((dup.format, dup.rotation), (first.format, first.rotation));
        state.last_sw_meta = None;
        state.sw_duped = false;
        assert!(state.software_frame().is_none());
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
        unsafe { super::callbacks::video_refresh(valid, 480, 272, 0) };
        let frame = callbacks()
            .lock()
            .unwrap()
            .hw_frame
            .take()
            .expect("hw frame recorded");
        assert_eq!((frame.width, frame.height), (480, 272));
        assert!(!frame.duped);
        unsafe { super::callbacks::video_refresh(std::ptr::null(), 0, 0, 0) };
        let frame = callbacks()
            .lock()
            .unwrap()
            .hw_frame
            .take()
            .expect("dupe frame recorded");
        assert!(frame.duped);
        clear_hw_render();
    }

    #[test]
    fn set_variables_v0_registers_defaults_and_preserves_3ds_seeds() {
        let _guard = globals_guard();
        let profile = platforms::profile_for("3ds").unwrap();
        seed_core_options(profile);

        let k_cache = std::ffi::CString::new("citra_use_hw_shader_cache").unwrap();
        let v_cache =
            std::ffi::CString::new("Save hardware shader cache to disk; enabled|disabled").unwrap();
        let k_layout = std::ffi::CString::new("citra_layout_option").unwrap();
        let v_layout = std::ffi::CString::new(
            "Screen layout positioning; Single Screen Only|Default Top-Bottom Screen|Side by Side",
        )
        .unwrap();
        let vars = [
            super::ffi::Variable {
                key: k_cache.as_ptr(),
                value: v_cache.as_ptr(),
            },
            super::ffi::Variable {
                key: k_layout.as_ptr(),
                value: v_layout.as_ptr(),
            },
            super::ffi::Variable {
                key: std::ptr::null(),
                value: std::ptr::null(),
            },
        ];
        assert!(unsafe {
            environment(super::ffi::ENV_SET_VARIABLES, vars.as_ptr().cast_mut().cast())
        });

        let snapshot = core_options_snapshot()
            .into_iter()
            .collect::<HashMap<_, _>>();
        assert_eq!(
            snapshot.get("citra_use_hw_shaders"),
            Some(&"enabled".to_owned())
        );
        assert_eq!(
            snapshot.get("citra_use_hw_shader_cache"),
            Some(&"disabled".to_owned())
        );
        assert_eq!(
            snapshot.get("citra_layout_option"),
            Some(&"Default Top-Bottom Screen".to_owned())
        );
        assert_eq!(snapshot.get("citra_swap_screen"), Some(&"Top".to_owned()));

        let mut query = super::ffi::Variable {
            key: k_cache.as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe {
            environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(query).cast())
        });
        assert_eq!(
            unsafe { std::ffi::CStr::from_ptr(query.value) }
                .to_str()
                .unwrap(),
            "disabled"
        );

        let entries = core_option_entries();
        let cache_entry = entries
            .iter()
            .find(|e| e.key == "citra_use_hw_shader_cache")
            .expect("v0 variable recorded in option defs");
        assert_eq!(cache_entry.current_value, "disabled");
        assert_eq!(cache_entry.values.len(), 2);
        seed_core_options(platforms::profile_for("nes").unwrap());
    }

    fn zeroed_v2_def() -> super::ffi::CoreOptionV2Definition {
        super::ffi::CoreOptionV2Definition {
            key: std::ptr::null(),
            desc: std::ptr::null(),
            desc_categorized: std::ptr::null(),
            info: std::ptr::null(),
            info_categorized: std::ptr::null(),
            category_key: std::ptr::null(),
            values: unsafe { std::mem::zeroed() },
            default_value: std::ptr::null(),
        }
    }

    fn zeroed_v1_def() -> super::ffi::CoreOptionDefinition {
        super::ffi::CoreOptionDefinition {
            key: std::ptr::null(),
            desc: std::ptr::null(),
            info: std::ptr::null(),
            values: unsafe { std::mem::zeroed() },
            default_value: std::ptr::null(),
        }
    }

    #[test]
    fn graphic_pack_v2_preserves_valid_selection_and_rejects_removed_presets() {
        let _guard = globals_guard();
        let key = c"cemu_zgp_0123456789abcdef";
        let raw = key.to_str().unwrap();
        for (saved, expected) in [("enabled", "enabled"), ("removed", "disabled")] {
            seed_core_options(platforms::profile_for("wiiu").unwrap());
            super::set_core_option(raw, saved).unwrap();
            let mut def = zeroed_v2_def();
            def.key = key.as_ptr();
            def.desc = c"Test Pack".as_ptr();
            def.category_key = c"cheats".as_ptr();
            def.values[0].value = c"disabled".as_ptr();
            def.values[1].value = c"enabled".as_ptr();
            def.default_value = c"disabled".as_ptr();
            let defs = [def, zeroed_v2_def()];
            unsafe { super::options::store_v2_option_defaults(defs.as_ptr()) };
            let row = super::core_option_entries().into_iter().find(|e| e.key == raw).unwrap();
            assert_eq!(row.current_value, expected);
            assert!(row.display_desc(false).contains("金手指"));
        }
    }

    #[test]
    fn get_language_and_v2_intl_merge_preserve_raw_values_and_localize_ui() {
        let _guard = globals_guard();
        set_core_language_english(false);
        let mut lang = 999u32;
        assert!(unsafe {
            environment(
                super::ffi::ENV_GET_LANGUAGE,
                std::ptr::addr_of_mut!(lang).cast(),
            )
        });
        assert_eq!(lang, super::ffi::RETRO_LANGUAGE_CHINESE_SIMPLIFIED);

        set_core_language_english(true);
        assert!(unsafe {
            environment(
                super::ffi::ENV_GET_LANGUAGE,
                std::ptr::addr_of_mut!(lang).cast(),
            )
        });
        assert_eq!(lang, super::ffi::RETRO_LANGUAGE_ENGLISH);
        set_core_language_english(false);

        seed_core_options(platforms::profile_for("gc").unwrap());

        let k_efb = std::ffi::CString::new("dolphin_efb_scale").unwrap();
        let d_efb_cat =
            std::ffi::CString::new("Graphics > Settings > Internal Resolution").unwrap();
        let i_efb_cat = std::ffi::CString::new("Internal render resolution scale.").unwrap();
        let v1 = std::ffi::CString::new("1").unwrap();
        let l1 = std::ffi::CString::new("1x Native (640x528)").unwrap();
        let v4 = std::ffi::CString::new("4").unwrap();
        let l4 = std::ffi::CString::new("4x Native (2560x2112) for 1440p").unwrap();

        let k_custom = std::ffi::CString::new("upstream_sample_opt").unwrap();
        let d_custom_en = std::ffi::CString::new("Custom Option").unwrap();
        let i_custom_en = std::ffi::CString::new("English description").unwrap();
        let d_custom_zh = std::ffi::CString::new("上游简体选项").unwrap();
        let i_custom_zh = std::ffi::CString::new("来自核心本地表的简体说明").unwrap();
        let val_on = std::ffi::CString::new("enabled").unwrap();
        let lbl_on_zh = std::ffi::CString::new("开启(上游)").unwrap();

        let mut def_a = zeroed_v2_def();
        def_a.key = k_efb.as_ptr();
        def_a.desc_categorized = d_efb_cat.as_ptr();
        def_a.info_categorized = i_efb_cat.as_ptr();
        def_a.values[0] = super::ffi::CoreOptionValue {
            value: v1.as_ptr(),
            label: l1.as_ptr(),
        };
        def_a.values[1] = super::ffi::CoreOptionValue {
            value: v4.as_ptr(),
            label: l4.as_ptr(),
        };
        def_a.default_value = v1.as_ptr();

        let mut def_b = zeroed_v2_def();
        def_b.key = k_custom.as_ptr();
        def_b.desc = d_custom_en.as_ptr();
        def_b.info = i_custom_en.as_ptr();
        def_b.values[0] = super::ffi::CoreOptionValue {
            value: val_on.as_ptr(),
            label: val_on.as_ptr(),
        };
        def_b.default_value = val_on.as_ptr();

        let us_defs = [def_a, def_b, zeroed_v2_def()];
        let us = super::ffi::CoreOptionsV2 {
            categories: std::ptr::null(),
            definitions: us_defs.as_ptr(),
        };

        let mut def_b_zh = zeroed_v2_def();
        def_b_zh.key = k_custom.as_ptr();
        def_b_zh.desc = d_custom_zh.as_ptr();
        def_b_zh.info = i_custom_zh.as_ptr();
        def_b_zh.values[0] = super::ffi::CoreOptionValue {
            value: val_on.as_ptr(),
            label: lbl_on_zh.as_ptr(),
        };
        def_b_zh.default_value = val_on.as_ptr();
        let local_defs = [def_b_zh, zeroed_v2_def()];
        let local = super::ffi::CoreOptionsV2 {
            categories: std::ptr::null(),
            definitions: local_defs.as_ptr(),
        };
        let intl = super::ffi::CoreOptionsV2Intl {
            us: std::ptr::addr_of!(us),
            local: std::ptr::addr_of!(local),
        };
        assert!(unsafe {
            environment(
                super::ffi::ENV_SET_CORE_OPTIONS_V2_INTL,
                std::ptr::addr_of!(intl).cast_mut().cast(),
            )
        });

        // V1 INTL 检查
        let k_v1 = std::ffi::CString::new("stella2014_palette").unwrap();
        let d_v1_en = std::ffi::CString::new("Color Palette").unwrap();
        let mut def_v1 = zeroed_v1_def();
        def_v1.key = k_v1.as_ptr();
        def_v1.desc = d_v1_en.as_ptr();
        def_v1.values[0] = super::ffi::CoreOptionValue {
            value: val_on.as_ptr(),
            label: val_on.as_ptr(),
        };
        def_v1.default_value = val_on.as_ptr();
        let v1_us = [def_v1, zeroed_v1_def()];
        let v1_intl = super::ffi::CoreOptionsV1Intl {
            us: v1_us.as_ptr(),
            local: std::ptr::null(),
        };
        assert!(unsafe {
            environment(
                super::ffi::ENV_SET_CORE_OPTIONS_INTL,
                std::ptr::addr_of!(v1_intl).cast_mut().cast(),
            )
        });

        let entries = core_option_entries();
        let efb = entries.iter().find(|e| e.key == "dolphin_efb_scale").unwrap();
        assert_eq!(
            efb.display_desc(true),
            "Graphics > Settings > Internal Resolution"
        );
        assert_eq!(efb.display_desc(false), "图形 > 设置 > 3D 内部分辨率");
        assert_eq!(
            efb.display_value_label("4", false),
            "4× 原生 (2560×2112 · 适合 1440p)"
        );
        assert_eq!(efb.values[1].0, "4");

        let up = entries.iter().find(|e| e.key == "upstream_sample_opt").unwrap();
        assert_eq!(up.display_desc(false), "上游简体选项");
        assert_eq!(up.display_info(false), "来自核心本地表的简体说明");
        assert_eq!(up.display_value_label("enabled", false), "开启(上游)");
        assert_eq!(up.display_desc(true), "Custom Option");
        assert_eq!(up.values[0].0, "enabled");

        let v1_entry = entries.iter().find(|e| e.key == "stella2014_palette").unwrap();
        assert_eq!(v1_entry.display_desc(false), "电视信号色彩方案");
        assert_eq!(v1_entry.display_value_label("enabled", false), "开启");

        seed_core_options(platforms::profile_for("nes").unwrap());
    }

    #[test]
    fn touch_platform_core_options_and_pointer_mouse_callbacks_work() {
        use super::callbacks::input_state;
        let _guard = globals_guard();
        let get = |key: &CStr| -> Option<String> {
            let mut var = Variable {
                key: key.as_ptr(),
                value: std::ptr::null(),
            };
            if unsafe { environment(ENV_GET_VARIABLE, std::ptr::addr_of_mut!(var).cast()) }
                && !var.value.is_null()
            {
                Some(
                    unsafe { CStr::from_ptr(var.value) }
                        .to_string_lossy()
                        .into_owned(),
                )
            } else {
                None
            }
        };

        seed_core_options(platforms::profile_for("3ds").unwrap());
        assert_eq!(
            get(c"citra_touch_touchscreen").as_deref(),
            Some("enabled")
        );
        assert_eq!(
            get(c"citra_mouse_touchscreen").as_deref(),
            Some("enabled")
        );

        seed_core_options(platforms::profile_for("java").unwrap());
        assert_eq!(get(c"freej2me_pointertype").as_deref(), Some("Touch"));

        // 测试回调层：DEVICE_POINTER 与 DEVICE_MOUSE 共享统一度量并正确输出相对位移、点击与旋转
        {
            let mut st = callbacks().lock().unwrap();
            st.pointer = None;
            st.frame_dims = (640, 480);
            st.mouse_pos = (0, 0);
            st.mouse_delta = (0, 0);
        }
        *super::context::session().rotation.lock().unwrap() = 0;

        // 1) 正中点悬停：指针返回微偏 X=1 避开 Citra (0,0) 忽略逻辑，MOUSE 触发到达中心并保持未点击
        super::callbacks::apply_pointer_state(Some(PointerInput {
            x: 0,
            y: 0,
            pressed: false,
        }));
        unsafe {
            assert_eq!(input_state(0, super::ffi::DEVICE_POINTER, 0, 0), 1);
            assert_eq!(input_state(0, super::ffi::DEVICE_POINTER, 0, 1), 0);
            assert_eq!(input_state(0, super::ffi::DEVICE_POINTER, 0, 2), 0);
            assert_eq!(input_state(0, super::ffi::DEVICE_MOUSE, 0, 0), 320);
            assert_eq!(input_state(0, super::ffi::DEVICE_MOUSE, 0, 1), 240);
            assert_eq!(input_state(0, super::ffi::DEVICE_MOUSE, 0, 2), 0);
        }
        callbacks().lock().unwrap().mouse_delta = (0, 0);

        // 2) 在中心按下左键后再移动到右下角（16384, 16384）
        super::callbacks::apply_pointer_state(Some(PointerInput {
            x: 0,
            y: 0,
            pressed: true,
        }));
        unsafe {
            assert_eq!(input_state(0, super::ffi::DEVICE_POINTER, 0, 2), 1);
            assert_eq!(input_state(0, super::ffi::DEVICE_MOUSE, 0, 0), 0);
            assert_eq!(input_state(0, super::ffi::DEVICE_MOUSE, 0, 1), 0);
            assert_eq!(input_state(0, super::ffi::DEVICE_MOUSE, 0, 2), 1);
        }
        callbacks().lock().unwrap().mouse_delta = (0, 0);

        super::callbacks::apply_pointer_state(Some(PointerInput {
            x: 32767,
            y: 32767,
            pressed: true,
        }));
        unsafe {
            assert_eq!(input_state(0, super::ffi::DEVICE_MOUSE, 0, 0), 639 - 320);
            assert_eq!(input_state(0, super::ffi::DEVICE_MOUSE, 0, 1), 479 - 240);
        }

        // 3) 90° 逆时针旋转（rot = 1）：显示左上 (-32767, -32767) 逆旋转回核心右上 (+32767, -32767)
        *super::context::session().rotation.lock().unwrap() = 1;
        super::callbacks::apply_pointer_state(Some(PointerInput {
            x: -32767,
            y: -32767,
            pressed: true,
        }));
        unsafe {
            assert_eq!(input_state(0, super::ffi::DEVICE_POINTER, 0, 0), 32767);
            assert_eq!(input_state(0, super::ffi::DEVICE_POINTER, 0, 1), -32767);
        }
        *super::context::session().rotation.lock().unwrap() = 0;
        seed_core_options(platforms::profile_for("nes").unwrap());
    }

    #[test]
    fn rumble_interface_tracks_strong_and_weak_motors_on_port_zero() {
        let _guard = GLOBALS.lock().unwrap();
        reset_rumble();
        assert_eq!(rumble_state(), (0, 0));

        let mut iface = super::ffi::RetroRumbleInterface {
            set_rumble_state: None,
        };
        let supported = unsafe {
            environment(
                super::ffi::ENV_GET_RUMBLE_INTERFACE,
                (&mut iface as *mut super::ffi::RetroRumbleInterface).cast(),
            )
        };
        assert!(supported);
        let setter = iface.set_rumble_state.expect("set_rumble_state callback");
        unsafe {
            assert!(setter(0, super::ffi::RETRO_RUMBLE_STRONG, 42_000));
            assert!(setter(0, super::ffi::RETRO_RUMBLE_WEAK, 15_000));
            assert!(setter(1, super::ffi::RETRO_RUMBLE_STRONG, 65_535));
            // Port >= MAX_CONTROLLER_PORTS is cleanly rejected without disturbing active ports.
            assert!(!setter(
                MAX_CONTROLLER_PORTS as u32,
                super::ffi::RETRO_RUMBLE_STRONG,
                65_535
            ));
        }
        assert_eq!(rumble_state(), (42_000, 15_000));
        assert_eq!(port_rumble_states()[1], (65_535, 0));

        reset_rumble();
        assert_eq!(rumble_state(), (0, 0));
    }

    #[test]
    fn save_directory_is_isolated_from_system_directory() {
        let _guard = globals_guard();
        let sys = std::env::temp_dir().join("retrobox-test-sys");
        let sav = std::env::temp_dir().join("retrobox-test-save");
        let prev_sys = {
            let s = super::context::session().system_directory.lock().unwrap();
            std::path::PathBuf::from(s.to_string_lossy().as_ref())
        };
        set_system_directory(&sys).unwrap();
        set_save_directory(&sav).unwrap();

        let mut sys_ptr: *const std::ffi::c_char = std::ptr::null();
        let mut assets_ptr: *const std::ffi::c_char = std::ptr::null();
        let mut sav_ptr: *const std::ffi::c_char = std::ptr::null();
        unsafe {
            assert!(environment(
                super::ffi::ENV_GET_SYSTEM_DIRECTORY,
                (&mut sys_ptr as *mut *const std::ffi::c_char).cast()
            ));
            assert!(environment(
                super::ffi::ENV_GET_CORE_ASSETS_DIRECTORY,
                (&mut assets_ptr as *mut *const std::ffi::c_char).cast()
            ));
            assert!(environment(
                super::ffi::ENV_GET_SAVE_DIRECTORY,
                (&mut sav_ptr as *mut *const std::ffi::c_char).cast()
            ));
            assert_eq!(
                CStr::from_ptr(sys_ptr).to_string_lossy(),
                sys.to_string_lossy()
            );
            assert_eq!(
                CStr::from_ptr(assets_ptr).to_string_lossy(),
                sys.to_string_lossy()
            );
            assert_eq!(
                CStr::from_ptr(sav_ptr).to_string_lossy(),
                sav.to_string_lossy()
            );
        }
        assert_ne!(sys_ptr, sav_ptr);
        assert_eq!(save_directory(), sav);
        super::context::session()
            .save_directory_set
            .store(false, std::sync::atomic::Ordering::Release);
        set_system_directory(prev_sys).unwrap();
    }

    #[test]
    fn geometry_av_info_message_shutdown_shared_context_and_sensor_abi_work() {
        let _guard = globals_guard();
        super::callbacks::clear_session_env_state();
        super::callbacks::seed_initial_av_info(AvInfo {
            base_width: 1280,
            base_height: 720,
            aspect_ratio: 16.0 / 9.0,
            fps: 59.94,
            sample_rate: 48_000.0,
        });

        let geom = super::ffi::GameGeometry {
            base_width: 1920,
            base_height: 1080,
            max_width: 1920,
            max_height: 1080,
            aspect_ratio: 0.0,
        };
        assert!(unsafe {
            environment(
                super::ffi::ENV_SET_GEOMETRY,
                (&geom as *const super::ffi::GameGeometry).cast_mut().cast(),
            )
        });
        let after_geom = super::callbacks::live_av_info().unwrap();
        assert_eq!((after_geom.base_width, after_geom.base_height), (1920, 1080));
        assert!((after_geom.aspect_ratio - (16.0 / 9.0)).abs() < 0.01);
        assert!((after_geom.fps - 59.94).abs() < 0.01);
        assert_eq!(callbacks().lock().unwrap().frame_dims, (1920, 1080));

        let new_av = super::ffi::SystemAvInfo {
            base_width: 854,
            base_height: 480,
            max_width: 1920,
            max_height: 1080,
            aspect_ratio: 1.78,
            fps: 60.0,
            sample_rate: 44_100.0,
        };
        assert!(unsafe {
            environment(
                super::ffi::ENV_SET_SYSTEM_AV_INFO,
                (&new_av as *const super::ffi::SystemAvInfo)
                    .cast_mut()
                    .cast(),
            )
        });
        let after_av = super::callbacks::live_av_info().unwrap();
        assert_eq!((after_av.base_width, after_av.base_height), (854, 480));
        assert!((after_av.sample_rate - 44_100.0).abs() < 0.1);

        let mut msg_ver: u32 = 0;
        assert!(unsafe {
            environment(
                super::ffi::ENV_GET_MESSAGE_INTERFACE_VERSION,
                (&mut msg_ver as *mut u32).cast(),
            )
        });
        assert_eq!(msg_ver, 1);

        let err_msg = std::ffi::CString::new("firmware.pup missing").unwrap();
        let ext = super::ffi::RetroMessageExt {
            msg: err_msg.as_ptr(),
            duration: 3000,
            priority: 1,
            level: super::ffi::RETRO_LOG_ERROR,
            target: 0,
            msg_type: 0,
            progress: -1,
        };
        assert!(unsafe {
            environment(
                super::ffi::ENV_SET_MESSAGE_EXT,
                (&ext as *const super::ffi::RetroMessageExt).cast_mut().cast(),
            )
        });
        let captured = take_core_message().expect("core message recorded");
        assert_eq!(captured.level, super::ffi::RETRO_LOG_ERROR);
        assert_eq!(captured.text, "firmware.pup missing");

        assert!(!core_shutdown_requested());
        assert!(unsafe { environment(super::ffi::ENV_SHUTDOWN, std::ptr::null_mut()) });
        assert!(core_shutdown_requested());

        assert!(!hw_shared_context_requested());
        assert!(unsafe {
            environment(super::ffi::ENV_SET_HW_SHARED_CONTEXT, std::ptr::null_mut())
        });
        assert!(hw_shared_context_requested());

        let mut sensor = super::ffi::RetroSensorInterface {
            set_sensor_state: None,
            get_sensor_input: None,
        };
        assert!(unsafe {
            environment(
                super::ffi::ENV_GET_SENSOR_INTERFACE,
                (&mut sensor as *mut super::ffi::RetroSensorInterface).cast(),
            )
        });
        unsafe {
            assert!((sensor.set_sensor_state.unwrap())(0, 0, 60));
            assert_eq!((sensor.get_sensor_input.unwrap())(0, 0), 0.0);
        }
        super::callbacks::clear_session_env_state();
    }

    #[test]
    fn wiiu_keyboard_movement_camera_and_dpad_reach_independent_core_inputs() {
        use super::callbacks::input_state;
        use super::ffi::{DEVICE_ANALOG, DEVICE_ID_JOYPAD_MASK, DEVICE_JOYPAD};
        let _guard = globals_guard();
        super::callbacks::clear_session_env_state();
        let mut rt = crate::runtime::Runtime::new_headless(|_| unreachable!());
        rt.platform = "wiiu".into();
        let max = i16::MAX;
        for (keys, axes, mask) in [
            ("w down", [0, -max, 0, max], 0),
            ("s up", [0, max, 0, -max], 0),
            ("a right", [-max, 0, max, 0], 0),
            ("d left", [max, 0, -max, 0], 0),
            ("w d up left j", [max, -max, -max, -max], 1 << 8),
            ("w s left right", [0; 4], 0),
            ("t", [0; 4], 1 << 4),
            ("g", [0; 4], 1 << 5),
            ("f", [0; 4], 1 << 6),
            ("h", [0; 4], 1 << 7),
            ("w right g", [0, -max, max, 0], 1 << 5),
        ] {
            for key in keys.split_whitespace() {
                rt.set_keyboard_key(key, true);
            }
            let ports = rt.input.poll_ports("wiiu");
            callbacks().lock().unwrap().set_ports("wiiu", &ports);
            unsafe {
                assert_eq!(
                    input_state(0, DEVICE_JOYPAD, 0, DEVICE_ID_JOYPAD_MASK),
                    mask,
                    "{keys}"
                );
                assert_eq!(
                    input_state(0, DEVICE_JOYPAD, 0, 5),
                    (mask >> 5) & 1,
                    "{keys}"
                );
                for (i, expected) in axes.into_iter().enumerate() {
                    assert_eq!(
                        input_state(0, DEVICE_ANALOG, i as u32 / 2, i as u32 % 2),
                        expected,
                        "{keys}"
                    );
                }
            }
            for key in keys.split_whitespace() {
                rt.set_keyboard_key(key, false);
            }
            assert_eq!(rt.input.poll_ports("wiiu")[0], ControllerInput::default());
        }
        super::callbacks::clear_session_env_state();
    }

    #[test]
    fn dual_analog_and_multiport_input_state_propagate_independently() {
        use super::callbacks::input_state;
        let _guard = globals_guard();
        super::callbacks::clear_session_env_state();

        {
            let mut st = callbacks().lock().unwrap();
            st.ports[0] = ControllerInput {
                buttons: 1 << 8,
                lx: 12_345,
                ly: -20_000,
                rx: -30_000,
                ry: 18_000,
            };
            st.ports[1] = ControllerInput {
                buttons: 1 << 3,
                lx: 500,
                ly: 600,
                rx: -700,
                ry: 800,
            };
            // Port 2: only D-Pad right held with centered analog -> falls back Left Stick X to MAX.
            st.ports[2] = ControllerInput {
                buttons: 1 << 7,
                lx: 0,
                ly: 0,
                rx: 0,
                ry: 0,
            };
        }
        unsafe {
            assert_eq!(input_state(0, super::ffi::DEVICE_JOYPAD, 0, 8), 1);
            assert_eq!(input_state(0, super::ffi::DEVICE_ANALOG, 0, 0), 12_345);
            assert_eq!(input_state(0, super::ffi::DEVICE_ANALOG, 0, 1), -20_000);
            assert_eq!(input_state(0, super::ffi::DEVICE_ANALOG, 1, 0), -30_000);
            assert_eq!(input_state(0, super::ffi::DEVICE_ANALOG, 1, 1), 18_000);

            assert_eq!(input_state(1, super::ffi::DEVICE_JOYPAD, 0, 3), 1);
            assert_eq!(input_state(1, super::ffi::DEVICE_ANALOG, 0, 0), 500);
            assert_eq!(input_state(1, super::ffi::DEVICE_ANALOG, 1, 1), 800);

            assert_eq!(input_state(2, super::ffi::DEVICE_ANALOG, 0, 0), i16::MAX);
            assert_eq!(input_state(4, super::ffi::DEVICE_JOYPAD, 0, 0), 0);
        }
        super::callbacks::clear_session_env_state();
    }

    #[test]
    fn pinned_cstrings_survive_reconfiguration_and_wiiu_defaults_native() {
        let _guard = globals_guard();
        set_system_directory("/tmp/retrobox_pin_sys_a").unwrap();
        let sys_ptr_a = system_directory_ptr();
        set_save_directory("/tmp/retrobox_pin_save_a").unwrap();
        let save_ptr_a = save_directory_ptr();

        set_system_directory("/tmp/retrobox_pin_sys_b").unwrap();
        set_save_directory("/tmp/retrobox_pin_save_b").unwrap();
        let sys_ptr_b = system_directory_ptr();
        let save_ptr_b = save_directory_ptr();
        unsafe {
            assert_eq!(
                CStr::from_ptr(sys_ptr_a).to_str(),
                Ok("/tmp/retrobox_pin_sys_a")
            );
            assert_eq!(
                CStr::from_ptr(sys_ptr_b).to_str(),
                Ok("/tmp/retrobox_pin_sys_b")
            );
            assert_eq!(
                CStr::from_ptr(save_ptr_a).to_str(),
                Ok("/tmp/retrobox_pin_save_a")
            );
            assert_eq!(
                CStr::from_ptr(save_ptr_b).to_str(),
                Ok("/tmp/retrobox_pin_save_b")
            );
        }

        let default_wiiu = retrobox_video::graphics::platform_default("wiiu");
        assert_eq!(default_wiiu.internal, 1);
        assert_eq!(retrobox_video::graphics::Options::default().internal, 1);
        assert!(set_internal_resolution("wiiu", default_wiiu.internal).unwrap());

        let key = std::ffi::CString::new("cemu_internal_resolution").unwrap();
        let mut var = Variable {
            key: key.as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe { environment(ENV_GET_VARIABLE, (&raw mut var).cast::<c_void>()) });
        let native_ptr = var.value;
        assert!(!native_ptr.is_null());

        assert!(set_internal_resolution("wiiu", 3).unwrap());
        var.value = std::ptr::null();
        assert!(unsafe { environment(ENV_GET_VARIABLE, (&raw mut var).cast::<c_void>()) });
        let two_x_ptr = var.value;

        // 超过 Wii U 档位数（如全局 6×）应钳位到最高档 3x，而不是回卷到 native 或 0.25x
        assert!(set_internal_resolution("wiiu", 6).unwrap());
        var.value = std::ptr::null();
        assert!(unsafe { environment(ENV_GET_VARIABLE, (&raw mut var).cast::<c_void>()) });
        let three_x_ptr = var.value;
        unsafe {
            assert_eq!(CStr::from_ptr(native_ptr).to_str(), Ok("native"));
            assert_eq!(CStr::from_ptr(two_x_ptr).to_str(), Ok("2x"));
            assert_eq!(CStr::from_ptr(three_x_ptr).to_str(), Ok("3x"));
        }

        // PS2 内部分辨率与 PSP / PS2 / PSV 各向异性过滤选项映射
        assert_eq!(
            internal_resolution_option("ps2"),
            Some("pcsx2_upscale_multiplier")
        );
        assert!(set_internal_resolution("ps2", 2).unwrap());
        let ps2_scale_key = std::ffi::CString::new("pcsx2_upscale_multiplier").unwrap();
        var = Variable {
            key: ps2_scale_key.as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe { environment(ENV_GET_VARIABLE, (&raw mut var).cast::<c_void>()) });
        assert_eq!(
            unsafe { CStr::from_ptr(var.value).to_str() },
            Ok("2x")
        );

        assert!(set_anisotropic_filtering("ps2", 3).unwrap());
        let ps2_af_key = std::ffi::CString::new("pcsx2_anisotropic_filtering").unwrap();
        var = Variable {
            key: ps2_af_key.as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe { environment(ENV_GET_VARIABLE, (&raw mut var).cast::<c_void>()) });
        assert_eq!(
            unsafe { CStr::from_ptr(var.value).to_str() },
            Ok("8x")
        );

        assert!(set_anisotropic_filtering("psv", 0).unwrap());
        let psv_af_key = std::ffi::CString::new("vita3k_anisotropic_filtering").unwrap();
        var = Variable {
            key: psv_af_key.as_ptr(),
            value: std::ptr::null(),
        };
        assert!(unsafe { environment(ENV_GET_VARIABLE, (&raw mut var).cast::<c_void>()) });
        assert_eq!(unsafe { CStr::from_ptr(var.value).to_str() }, Ok("1"));
        assert!(set_anisotropic_filtering("psv", 4).unwrap());
        var.value = std::ptr::null();
        assert!(unsafe { environment(ENV_GET_VARIABLE, (&raw mut var).cast::<c_void>()) });
        assert_eq!(unsafe { CStr::from_ptr(var.value).to_str() }, Ok("16"));

        assert!(
            (super::callbacks::normalize_profile_fps("gc", 119.88) - 59.94).abs() < 1e-6
        );
        assert!(
            (super::callbacks::normalize_profile_fps("wii", 120.0) - 60.0).abs() < 1e-6
        );
        assert!(
            (super::callbacks::normalize_profile_fps("gc", 59.94) - 59.94).abs() < 1e-6
        );
        assert!(
            (super::callbacks::normalize_profile_fps("ps2", 119.88) - 119.88).abs() < 1e-6
        );
        super::callbacks::clear_session_env_state();
    }

    #[test]
    fn pinned_cstrings_deduplicate_and_survive_hashset_rehash() {
        let mut pinned = Vec::new();
        for idx in 0..512 {
            let s = std::ffi::CString::new(format!("/tmp/retrobox-pin-{idx}")).unwrap();
            let ptr = super::context::session().pin_cstr(&s);
            assert_eq!(super::context::session().pin_cstr(&s), ptr);
            pinned.push((s, ptr));
        }
        for (expected, ptr) in &pinned {
            let observed = unsafe { CStr::from_ptr(*ptr) };
            assert_eq!(observed, expected.as_c_str());
        }
    }

    #[test]
    fn clear_session_env_state_resets_callbacks_and_video_globals() {
        let _guard = globals_guard();
        unsafe extern "C" fn dummy_kb(
            _down: bool,
            _keycode: u32,
            _character: u32,
            _modifiers: u16,
        ) {
        }
        unsafe extern "C" fn dummy_ft(_usec: i64) {}
        unsafe extern "C" fn dummy_set_eject(_ejected: bool) -> bool {
            false
        }
        unsafe extern "C" fn dummy_get_eject() -> bool {
            false
        }
        unsafe extern "C" fn dummy_get_idx() -> u32 {
            0
        }
        unsafe extern "C" fn dummy_set_idx(_idx: u32) -> bool {
            false
        }
        unsafe extern "C" fn dummy_get_num() -> u32 {
            2
        }

        let mut fmt = PIXEL_RGB565;
        assert!(unsafe {
            environment(ENV_SET_PIXEL_FORMAT, (&raw mut fmt).cast::<c_void>())
        });
        let mut rot = 1u32;
        assert!(unsafe { environment(9, (&raw mut rot).cast::<c_void>()) }); // ENV_SET_ROTATION
        *super::context::session().keyboard_callback.lock().unwrap() = Some(dummy_kb);
        *super::context::session().frame_time_callback.lock().unwrap() =
            Some(super::ffi::RetroFrameTimeCallback {
                callback: Some(dummy_ft),
                reference: 16_667,
            });
        *super::context::session().disk_control.lock().unwrap() =
            Some(super::ffi::RetroDiskControlCallback {
                set_eject_state: Some(dummy_set_eject),
                get_eject_state: Some(dummy_get_eject),
                get_image_index: Some(dummy_get_idx),
                set_image_index: Some(dummy_set_idx),
                get_num_images: Some(dummy_get_num),
                replace_image_index: None,
                add_image_index: None,
            });
        assert_eq!(disc_status(), Some((0, 2)));

        super::callbacks::clear_session_env_state();
        assert_eq!(
            *super::context::session().pixel_format.lock().unwrap(),
            PIXEL_XRGB8888
        );
        assert_eq!(*super::context::session().rotation.lock().unwrap(), 0);
        assert!(super::context::session()
            .keyboard_callback
            .lock()
            .unwrap()
            .is_none());
        assert!(super::context::session()
            .frame_time_callback
            .lock()
            .unwrap()
            .is_none());
        assert!(disc_status().is_none());
        assert!(hw_render_callback().is_none());
        assert_eq!(rumble_state(), (0, 0));
    }

    #[test]
    fn vita_and_arcade_keep_bin_archives_intact() {
        let zip = std::path::Path::new("game.ZIP");
        for id in ["psv", "arcade"] {
            assert!(!zip_needs_extraction(id, zip));
        }
        for id in ["ps1", "saturn", "wiiu", "dreamcast"] {
            assert!(zip_needs_extraction(id, zip));
        }
    }

    #[test]
    fn extract_zip_disc_synthesizes_cue_for_bin_only_saturn_zip() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!(
            "retrobox-saturn-extract-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let zip_path = dir.join("shining3.bin.zip");
        let mut bin_data = vec![0u8; 4096];
        bin_data[..16].copy_from_slice(&[
            0x00, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0x00, 0x00, 0x02,
            0x00, 0x01,
        ]);
        bin_data[16..31].copy_from_slice(b"SEGA SEGASATURN");
        {
            let f = std::fs::File::create(&zip_path).unwrap();
            let mut zw = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            zw.start_file("track.bin", opts).unwrap();
            zw.write_all(&bin_data).unwrap();
            zw.finish().unwrap();
        }

        let cue = extract_zip_disc(&zip_path).expect("synthesize cue for bin-only saturn zip");
        assert_eq!(cue.extension().and_then(|e| e.to_str()), Some("cue"));
        let cue_text = std::fs::read_to_string(&cue).unwrap();
        assert!(cue_text.contains("FILE \"track.bin\" BINARY"));
        assert!(cue_text.contains("TRACK 01 MODE1/2352"));
        assert!(cue.parent().unwrap().join("track.bin").is_file());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_zip_wiiu_supports_nus_loadiine_wua_and_rejects_traversal() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("retrobox-wiiu-zip-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        // 1. WUP/NUS zip (also includes unrelated .exe + path traversal attempt that must be ignored)
        let nus_zip = dir.join("WIIUCH050.zip");
        {
            let f = std::fs::File::create(&nus_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("WIIUCH050/Game [0005000010143400]/title.tmd", opts)
                .unwrap();
            z.write_all(b"TMD_DATA").unwrap();
            z.start_file("WIIUCH050/Game [0005000010143400]/title.tik", opts)
                .unwrap();
            z.write_all(b"TIK_DATA").unwrap();
            z.start_file("WIIUCH050/Game [0005000010143400]/00000000.app", opts)
                .unwrap();
            z.write_all(b"APP_DATA").unwrap();
            z.start_file("WIIUCH050/Game [0005000010143400]/00000000.h3", opts)
                .unwrap();
            z.write_all(b"H3_DATA").unwrap();
            z.start_file("WIIUCH050/patch/tool.exe", opts).unwrap();
            z.write_all(b"MZ").unwrap();
            z.start_file("../escape.app", opts).unwrap();
            z.write_all(b"BAD").unwrap();
            z.finish().unwrap();
        }
        let target = extract_zip_wiiu(&nus_zip).expect("extract NUS zip");
        assert_eq!(target.file_name().and_then(|s| s.to_str()), Some("title.tmd"));
        let cache_dir = target.parent().unwrap().to_path_buf();
        assert!(cache_dir.join("title.tik").is_file());
        assert!(cache_dir.join("00000000.app").is_file());
        assert!(cache_dir.join("00000000.h3").is_file());
        assert!(!cache_dir.join("tool.exe").exists());
        // Cache reuse hit (even after renaming the archive on disk)
        assert_eq!(extract_zip_wiiu(&nus_zip).unwrap(), target);
        let renamed_zip = dir.join("塞尔达传说.zip");
        std::fs::rename(&nus_zip, &renamed_zip).unwrap();
        assert_eq!(extract_zip_wiiu(&renamed_zip).unwrap(), target);
        let _ = std::fs::remove_dir_all(&cache_dir);

        // 2. Loadiine zip
        let loadiine_zip = dir.join("loadiine_pack.zip");
        {
            let f = std::fs::File::create(&loadiine_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("MyGame/code/game.rpx", opts).unwrap();
            z.write_all(b"RPX").unwrap();
            z.start_file("MyGame/content/data.bin", opts).unwrap();
            z.write_all(b"CONTENT").unwrap();
            z.start_file("MyGame/meta/meta.xml", opts).unwrap();
            z.write_all(b"<menu/>").unwrap();
            z.finish().unwrap();
        }
        let rpx_target = extract_zip_wiiu(&loadiine_zip).expect("extract Loadiine zip");
        assert!(rpx_target.ends_with("code/game.rpx"));
        let loadiine_root = rpx_target.parent().unwrap().parent().unwrap().to_path_buf();
        assert!(loadiine_root.join("content/data.bin").is_file());
        assert!(loadiine_root.join("meta/meta.xml").is_file());
        let _ = std::fs::remove_dir_all(&loadiine_root);

        // 3. Single-file .wua inside zip
        let wua_zip = dir.join("wrapped_wua.zip");
        {
            let f = std::fs::File::create(&wua_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            z.start_file("sub/MK8.wua", zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b"WUA_PAYLOAD").unwrap();
            z.finish().unwrap();
        }
        let wua_target = extract_zip_wiiu(&wua_zip).expect("extract WUA zip");
        assert_eq!(wua_target.file_name().and_then(|s| s.to_str()), Some("MK8.wua"));
        let _ = std::fs::remove_dir_all(wua_target.parent().unwrap());

        // 4. Non-Wii U zip returns descriptive error
        let bad_zip = dir.join("arcade.zip");
        {
            let f = std::fs::File::create(&bad_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            z.start_file("201-p1.p1", zip::write::SimpleFileOptions::default())
                .unwrap();
            z.write_all(b"ROM").unwrap();
            z.finish().unwrap();
        }
        assert!(extract_zip_wiiu(&bad_zip).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn extract_zip_wiiu_selects_base_over_update_and_resolves_deduplicated_addons() {
        use std::io::Write;
        let dir = std::env::temp_dir().join(format!("retrobox-wiiu-addons-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let mk_tmd = |tid: u64, ver: u16| -> Vec<u8> {
            let mut tmd = vec![0u8; 0x200];
            tmd[0..4].copy_from_slice(&0x0001_0004u32.to_be_bytes());
            tmd[0x18C..0x194].copy_from_slice(&tid.to_be_bytes());
            tmd[0x1DC..0x1DE].copy_from_slice(&ver.to_be_bytes());
            tmd
        };

        // 1. Multi-title zip where Update sorts alphabetically before Base, plus DLC
        let multi_zip = dir.join("botw_bundle.zip");
        {
            let f = std::fs::File::create(&multi_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            for (folder, tid, ver) in [
                ("000_Update_v208", 0x0005_000E_101C_9300u64, 208u16),
                ("001_DLC_v80", 0x0005_000C_101C_9300u64, 80u16),
                ("ZZZ_Base", 0x0005_0000_101C_9300u64, 0u16),
            ] {
                z.start_file(format!("{folder}/title.tmd"), opts).unwrap();
                z.write_all(&mk_tmd(tid, ver)).unwrap();
                z.start_file(format!("{folder}/title.tik"), opts).unwrap();
                z.write_all(b"TIK").unwrap();
                z.start_file(format!("{folder}/00000000.app"), opts).unwrap();
                z.write_all(b"APP").unwrap();
            }
            z.finish().unwrap();
        }
        let (target, embedded) = extract_zip_wiiu_with_addons(&multi_zip).expect("extract bundle");
        assert_eq!(
            retrobox_domain::save::parse_tmd_title_id(&std::fs::read(&target).unwrap()).as_deref(),
            Some("00050000101c9300")
        );
        assert_eq!(embedded.len(), 2);
        let cache_root = target.parent().unwrap().to_path_buf();

        // 2. Update-only zip refuses direct launch
        let upd_zip = dir.join("update_only.zip");
        {
            let f = std::fs::File::create(&upd_zip).unwrap();
            let mut z = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            z.start_file("Update/title.tmd", opts).unwrap();
            z.write_all(&mk_tmd(0x0005_000E_101C_9300, 208)).unwrap();
            z.start_file("Update/00000000.app", opts).unwrap();
            z.write_all(b"APP").unwrap();
            z.finish().unwrap();
        }
        assert!(extract_zip_wiiu_with_addons(&upd_zip).is_err());

        // 3. Sibling discovery + deduplication (keeps highest version complete Update + 1 DLC)
        let game_wrap = dir.join("BOTW_Folder");
        let base = game_wrap.join("Base [00050000101C9300]");
        let upd_old = game_wrap.join("Update v192");
        let upd_new = game_wrap.join("Update v208");
        let upd_incomplete = game_wrap.join("Update v208 broken");
        let dlc = game_wrap.join("DLC [0005000C101C9300]");
        for d in [&base, &upd_old, &upd_new, &upd_incomplete, &dlc] {
            std::fs::create_dir_all(d).unwrap();
            std::fs::write(d.join("00000000.app"), b"APP").unwrap();
        }
        for d in [&base, &upd_old, &upd_new, &dlc] {
            std::fs::write(d.join("title.tik"), b"TIK").unwrap();
        }
        std::fs::write(base.join("title.tmd"), mk_tmd(0x0005_0000_101C_9300, 0)).unwrap();
        std::fs::write(upd_old.join("title.tmd"), mk_tmd(0x0005_000E_101C_9300, 192)).unwrap();
        std::fs::write(upd_new.join("title.tmd"), mk_tmd(0x0005_000E_101C_9300, 208)).unwrap();
        // Incomplete update has no title.tik -> must lose to complete v208
        std::fs::write(
            upd_incomplete.join("title.tmd"),
            mk_tmd(0x0005_000E_101C_9300, 208),
        )
        .unwrap();
        std::fs::write(dlc.join("title.tmd"), mk_tmd(0x0005_000C_101C_9300, 80)).unwrap();

        let base_tmd = base.join("title.tmd");
        let resolved = resolve_wiiu_addon_paths(&base_tmd, &base_tmd, &[], &[]);
        assert_eq!(resolved.len(), 2, "resolved addons: {resolved:?}");
        assert_eq!(resolved[0], upd_new.join("title.tmd"));
        assert_eq!(resolved[1], dlc.join("title.tmd"));

        let _ = std::fs::remove_dir_all(&cache_root);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "needs compiled cemu_libretro via RETROBOX_WIIU_CORE (or platforms/macos/cemu_libretro.dylib)"]
    fn cemu_core_exposes_metal_gpu_api_and_passes_abi() {
        let _guard = globals_guard();
        let default_path = retrobox_domain::platform::dev_core_dir_for_workspace(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."),
            std::env::consts::OS,
            std::env::consts::ARCH,
        )
        .join("cemu_libretro.dylib");
        let path = std::env::var_os("RETROBOX_WIIU_CORE")
            .map(std::path::PathBuf::from)
            .unwrap_or(default_path);
        assert!(path.exists(), "missing cemu core at {}", path.display());
        let profile = platforms::profile_for("wiiu").expect("wiiu profile");
        let id = LibretroCore::probe_abi(&path, profile).expect("cemu probe_abi");
        assert!(!id.is_empty());

        let tmp = std::env::temp_dir().join("retrobox_cemu_abi_test");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp).expect("create temp dir");
        set_system_directory(&tmp).expect("set system dir");
        set_save_directory(&tmp).expect("set save dir");

        let core = unsafe { LibretroCore::load(&path, profile) }.expect("load cemu core");
        let opts = core_option_entries();
        let gpu_opt = opts
            .iter()
            .find(|o| o.key == "cemu_gpu_api")
            .expect("cemu_gpu_api option must be registered");
        assert!(
            gpu_opt.values.iter().any(|(v, _)| v == "Metal"),
            "cemu_gpu_api values missing Metal: {:?}",
            gpu_opt.values
        );
        #[cfg(target_os = "macos")]
        assert_eq!(gpu_opt.default_value, "Metal");
        drop(core);
        super::callbacks::clear_session_env_state();
        let _ = std::fs::remove_dir_all(&tmp);
    }
}
